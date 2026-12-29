use crate::{
    pipeline::{
        DictationCoordinator, PipelineConfig, PipelinePhase, PipelineSnapshot, StepOutcome,
    },
    queue::FinalizeReason,
};
use lexvox_asr::AsrModel;
use lexvox_audio::AudioSource;
use lexvox_hotkey::{
    HotkeyBackendStatus, HotkeyController, PipelineBusyState, SimulatedTrigger, TriggerAction,
    TriggerConfig, TriggerStateMachine,
};
use lexvox_models::ModelSlot;
use std::{
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// 音频源工厂：每次开始聆听时创建一个新音频源（麦克风、WAV 文件或测试注入源）。
pub type AudioSourceFactory = Box<dyn FnMut() -> Box<dyn AudioSource> + Send + 'static>;

/// 外部发给管线运行时的控制指令。
pub enum PipelineCommand {
    /// 主动清空待上屏队列（如 V3 消费或 UI 复位）。
    ClearPendingQueue,
    /// 关闭后台线程。
    Shutdown,
}

/// 面向 UI / 测试的管线句柄。
pub struct PipelineHandle {
    cmd_tx: mpsc::Sender<PipelineCommand>,
    sim: SimulatedTrigger,
    hotkey_status: HotkeyBackendStatus,
    snapshot: Arc<Mutex<PipelineSnapshot>>,
    thread: Option<JoinHandle<()>>,
}

impl PipelineHandle {
    pub fn snapshot(&self) -> PipelineSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn simulator(&self) -> SimulatedTrigger {
        self.sim.clone()
    }

    pub fn hotkey_status(&self) -> &HotkeyBackendStatus {
        &self.hotkey_status
    }

    pub fn clear_pending_queue(&self) {
        let _ = self.cmd_tx.send(PipelineCommand::ClearPendingQueue);
    }

    pub fn shutdown(mut self) {
        let _ = self.cmd_tx.send(PipelineCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PipelineHandle {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(PipelineCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// 管线运行时：在独立后台线程衔接热键状态机、音频源、`ModelSlot` 与 UI 回调。
pub struct PipelineRuntime;

impl PipelineRuntime {
    pub fn spawn(
        model_slot: Arc<ModelSlot<Arc<dyn AsrModel>>>,
        mut source_factory: AudioSourceFactory,
        hotkey: HotkeyController,
        trigger_cfg: TriggerConfig,
        pipeline_cfg: PipelineConfig,
        mut on_update: impl FnMut(PipelineSnapshot) + Send + 'static,
    ) -> Result<PipelineHandle, std::io::Error> {
        let sim = hotkey.simulator();
        let hotkey_status = hotkey.status().clone();
        let (cmd_tx, cmd_rx) = mpsc::channel::<PipelineCommand>();
        let initial_snap = PipelineSnapshot {
            soft_limit_ms: pipeline_cfg.soft_limit_ms,
            remaining_ms: pipeline_cfg.soft_limit_ms,
            ..PipelineSnapshot::default()
        };
        let shared_snap = Arc::new(Mutex::new(initial_snap));
        let snap_bg = Arc::clone(&shared_snap);

        let handle = thread::Builder::new()
            .name("lexvox-pipeline".into())
            .spawn(move || {
                let epoch = Instant::now();
                let mut sm = TriggerStateMachine::new(trigger_cfg);
                let mut last_snap = snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let mut publish = |snap: PipelineSnapshot| {
                    if snap != last_snap {
                        last_snap = snap.clone();
                        *snap_bg.lock().unwrap_or_else(|e| e.into_inner()) = snap.clone();
                        on_update(snap);
                    }
                };

                loop {
                    // 1. 响应外部命令
                    let mut shutdown = false;
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        match cmd {
                            PipelineCommand::ClearPendingQueue => {
                                let mut snap =
                                    snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                snap.pending_queue_len = 0;
                                snap.latest_committed_text.clear();
                                snap.all_committed_text.clear();
                                snap.display_mode = crate::PreviewDisplayMode::Empty;
                                if snap.phase == PipelinePhase::Done {
                                    snap.phase = PipelinePhase::Idle;
                                }
                                publish(snap);
                            }
                            PipelineCommand::Shutdown => shutdown = true,
                        }
                    }
                    if shutdown {
                        break;
                    }

                    // 2. 等待热键事件（短超时便于响应关闭与宽限期定时器）
                    let mut action = None;
                    if let Some(ev) = hotkey.recv_timeout(Duration::from_millis(20)) {
                        action = sm.on_event(ev, PipelineBusyState::Idle);
                    }
                    if action.is_none() {
                        let now_ms = epoch.elapsed().as_millis() as u64;
                        action = sm.poll(now_ms, PipelineBusyState::Idle);
                    }

                    if action != Some(TriggerAction::StartListening) {
                        continue;
                    }

                    // 3. 拿到当前活动模型句柄（录音期间持有 Arc，不阻断停录后的热切换）
                    let active = model_slot.current();
                    let model_ref: Option<&dyn AsrModel> =
                        active.as_ref().map(|a| a.model.as_ref());
                    let mut coord = DictationCoordinator::new(model_ref, pipeline_cfg.clone());
                    let start_ms = epoch.elapsed().as_millis() as u64;

                    if coord.start_listening(start_ms).is_err() {
                        sm.reset_to_idle(start_ms);
                        publish(coord.snapshot());
                        continue;
                    }

                    // 4. 启动音频采集源
                    let mut source = source_factory();
                    let mut stream = match source.start() {
                        Ok(s) => s,
                        Err(err) => {
                            coord.report_error(err.to_string());
                            sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                            publish(coord.snapshot());
                            continue;
                        }
                    };

                    publish(coord.snapshot());

                    // 5. 实时音频 -> VAD -> ASR 流式循环
                    let mut stop_reason: Option<FinalizeReason> = None;
                    let mut cancelled = false;
                    while coord.phase() == PipelinePhase::Listening {
                        // 检查关闭命令
                        while let Ok(cmd) = cmd_rx.try_recv() {
                            if matches!(cmd, PipelineCommand::Shutdown) {
                                shutdown = true;
                                cancelled = true;
                            }
                        }
                        if shutdown {
                            break;
                        }

                        // 检查热键停止/取消事件与宽限期
                        while let Some(ev) = hotkey.try_recv() {
                            match sm.on_event(ev, PipelineBusyState::Listening) {
                                Some(TriggerAction::StopListening) => {
                                    stop_reason = Some(FinalizeReason::ManualStop);
                                }
                                Some(TriggerAction::CancelListening) => {
                                    cancelled = true;
                                }
                                _ => {}
                            }
                        }
                        if stop_reason.is_none() && !cancelled {
                            let now_ms = epoch.elapsed().as_millis() as u64;
                            if sm.poll(now_ms, PipelineBusyState::Listening)
                                == Some(TriggerAction::StopListening)
                            {
                                stop_reason = Some(FinalizeReason::ManualStop);
                            }
                        }

                        if cancelled || stop_reason.is_some() {
                            break;
                        }

                        // 读取下一帧音频（15ms 超时以兼顾热键响应与 CPU 空闲）
                        match stream.recv_frame(Duration::from_millis(15)) {
                            Ok(Some(frame)) => {
                                let now_ms = epoch.elapsed().as_millis() as u64;
                                let outcome = coord.push_frame(&frame, now_ms);
                                publish(coord.snapshot());
                                if outcome == StepOutcome::Stopped {
                                    sm.reset_to_idle(now_ms);
                                    break;
                                }
                            }
                            Ok(None) => {
                                if stream.is_eof() {
                                    stop_reason = Some(FinalizeReason::AudioEof);
                                    break;
                                }
                            }
                            Err(err) => {
                                coord.report_error(err.to_string());
                                sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                                publish(coord.snapshot());
                                break;
                            }
                        }
                    }

                    stream.stop();

                    if cancelled {
                        coord.cancel_listening();
                        sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                        publish(coord.snapshot());
                    } else if let Some(reason) = stop_reason {
                        let now_ms = epoch.elapsed().as_millis() as u64;
                        // 先广播进入「识别中（Processing）」态，方便 UI 呈现尾句定稿过程。
                        let mut proc_snap = coord.snapshot();
                        proc_snap.phase = PipelinePhase::Processing;
                        publish(proc_snap);

                        coord.stop_listening(reason, now_ms);
                        sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                        publish(coord.snapshot());
                    }

                    if shutdown {
                        break;
                    }
                }
            })?;

        Ok(PipelineHandle {
            cmd_tx,
            sim,
            hotkey_status,
            snapshot: shared_snap,
            thread: Some(handle),
        })
    }
}
