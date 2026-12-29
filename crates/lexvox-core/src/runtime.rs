use crate::{
    dispatch::InjectionDispatcher,
    pipeline::{
        DictationCoordinator, PipelineConfig, PipelinePhase, PipelineSnapshot, PreviewDisplayMode,
        StepOutcome,
    },
    queue::{FinalizeReason, PendingCommitQueue},
};
use lexvox_asr::AsrModel;
use lexvox_audio::AudioSource;
use lexvox_hotkey::{
    HotkeyBackendStatus, HotkeyController, PipelineBusyState, SimulatedTrigger, TriggerAction,
    TriggerConfig, TriggerStateMachine,
};
use lexvox_inject::{InjectionConfig, TextInjector};
use lexvox_lexicon::{LEXICON_VERSION, PostProcessor};
use lexvox_models::ModelSlot;
use lexvox_store::AuditHistoryStore;
use std::{
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// 音频源工厂：每次开始聆听时创建一个新音频源（麦克风、WAV 文件或测试注入源）。
pub type AudioSourceFactory = Box<dyn FnMut() -> Box<dyn AudioSource> + Send + 'static>;

/// V3 可选运行时服务集合：法律纠错润色器、平台上屏器与审计四文本持久化存储。
#[derive(Default)]
pub struct RuntimeServices {
    pub post_processor: Option<Arc<PostProcessor>>,
    pub injector: Option<Arc<dyn TextInjector>>,
    pub injection_config: InjectionConfig,
    pub audit_store: Option<AuditHistoryStore>,
}

/// 外部发给管线运行时的控制指令。
pub enum PipelineCommand {
    /// 主动清空待上屏队列（如 UI 复位）。
    ClearPendingQueue,
    /// 重试待上屏队列中尚未成功上屏的定稿句（spec §11 / V3 失败重试语义）。
    RetryPendingInjection,
    /// 热更新上屏配置（如切换逐句键入 / 剪贴板粘贴模式）。
    UpdateInjectionConfig(InjectionConfig),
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

    pub fn retry_pending_injection(&self) {
        let _ = self.cmd_tx.send(PipelineCommand::RetryPendingInjection);
    }

    pub fn update_injection_config(&self, cfg: InjectionConfig) {
        let _ = self.cmd_tx.send(PipelineCommand::UpdateInjectionConfig(cfg));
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

/// 管线运行时：在独立后台线程衔接热键状态机、音频源、`ModelSlot`、法律纠错润色、串行上屏与 UI 回调。
pub struct PipelineRuntime;

impl PipelineRuntime {
    /// V2 兼容入口（不挂载自动上屏与后处理）。
    pub fn spawn(
        model_slot: Arc<ModelSlot<Arc<dyn AsrModel>>>,
        source_factory: AudioSourceFactory,
        hotkey: HotkeyController,
        trigger_cfg: TriggerConfig,
        pipeline_cfg: PipelineConfig,
        on_update: impl FnMut(PipelineSnapshot) + Send + 'static,
    ) -> Result<PipelineHandle, std::io::Error> {
        Self::spawn_with_services(
            model_slot,
            source_factory,
            hotkey,
            trigger_cfg,
            pipeline_cfg,
            RuntimeServices::default(),
            on_update,
        )
    }

    /// V3 全链路入口：接入 32 短语解码偏置、定稿同音/别名纠错润色、串行上屏与失败队列重试。
    pub fn spawn_with_services(
        model_slot: Arc<ModelSlot<Arc<dyn AsrModel>>>,
        mut source_factory: AudioSourceFactory,
        hotkey: HotkeyController,
        trigger_cfg: TriggerConfig,
        pipeline_cfg: PipelineConfig,
        services: RuntimeServices,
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

        let post_processor = services.post_processor;
        let lexicon_version = post_processor
            .as_ref()
            .map(|p| p.lexicon_version().to_owned())
            .unwrap_or_else(|| LEXICON_VERSION.to_owned());
        let mut dispatcher = services.injector.map(|inj| {
            let mut d = InjectionDispatcher::new(
                inj,
                services.injection_config,
                pipeline_cfg.lang.clone(),
                lexicon_version,
            );
            if let Some(store) = services.audit_store {
                d = d.with_audit_store(store);
            }
            d
        });

        let handle = thread::Builder::new()
            .name("lexvox-pipeline".into())
            .spawn(move || {
                let epoch = Instant::now();
                let mut sm = TriggerStateMachine::new(trigger_cfg);
                let mut pending_queue = PendingCommitQueue::new();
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
                                pending_queue.clear();
                                let mut snap =
                                    snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                snap.pending_queue_len = 0;
                                snap.latest_committed_text.clear();
                                snap.all_committed_text.clear();
                                snap.last_injection_error = None;
                                snap.error_message = None;
                                snap.display_mode = if !snap.last_injected_text.is_empty() {
                                    PreviewDisplayMode::InjectedDone
                                } else {
                                    PreviewDisplayMode::Empty
                                };
                                if matches!(snap.phase, PipelinePhase::Done | PipelinePhase::Error)
                                {
                                    snap.phase = PipelinePhase::Idle;
                                }
                                publish(snap);
                            }
                            PipelineCommand::RetryPendingInjection => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    let _ = disp.drain_queue(&mut pending_queue);
                                    let mut snap =
                                        snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                    apply_queue_and_dispatch_state(
                                        &mut snap,
                                        &pending_queue,
                                        Some(disp),
                                        false,
                                    );
                                    publish(snap);
                                }
                            }
                            PipelineCommand::UpdateInjectionConfig(cfg) => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.set_injection_config(cfg);
                                }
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
                    if let Some(proc_arc) = &post_processor {
                        coord = coord.with_post_processor(Arc::clone(proc_arc));
                    }
                    let start_ms = epoch.elapsed().as_millis() as u64;

                    if coord.start_listening(start_ms).is_err() {
                        sm.reset_to_idle(start_ms);
                        let mut snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            false,
                        );
                        publish(snap);
                        continue;
                    }

                    // 4. 启动音频采集源
                    let mut source = source_factory();
                    let mut stream = match source.start() {
                        Ok(s) => s,
                        Err(err) => {
                            coord.report_error(err.to_string());
                            sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                            let mut snap = coord.snapshot();
                            apply_queue_and_dispatch_state(
                                &mut snap,
                                &pending_queue,
                                dispatcher.as_ref(),
                                false,
                            );
                            publish(snap);
                            continue;
                        }
                    };

                    {
                        let mut snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            true,
                        );
                        publish(snap);
                    }

                    // 5. 实时音频 -> VAD -> ASR 流式循环（句末 Commit 实时送入上屏队列并消费）
                    let mut stop_reason: Option<FinalizeReason> = None;
                    let mut cancelled = false;
                    while coord.phase() == PipelinePhase::Listening {
                        while let Ok(cmd) = cmd_rx.try_recv() {
                            match cmd {
                                PipelineCommand::Shutdown => {
                                    shutdown = true;
                                    cancelled = true;
                                }
                                PipelineCommand::UpdateInjectionConfig(cfg) => {
                                    if let Some(disp) = dispatcher.as_mut() {
                                        disp.set_injection_config(cfg);
                                    }
                                }
                                PipelineCommand::ClearPendingQueue
                                | PipelineCommand::RetryPendingInjection => {}
                            }
                        }
                        if shutdown {
                            break;
                        }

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

                        match stream.recv_frame(Duration::from_millis(15)) {
                            Ok(Some(frame)) => {
                                let now_ms = epoch.elapsed().as_millis() as u64;
                                let outcome = coord.push_frame(&frame, now_ms);
                                transfer_commits_and_drain(
                                    coord.queue_mut(),
                                    &mut pending_queue,
                                    dispatcher.as_mut(),
                                );
                                let mut snap = coord.snapshot();
                                let still_active = outcome != StepOutcome::Stopped;
                                apply_queue_and_dispatch_state(
                                    &mut snap,
                                    &pending_queue,
                                    dispatcher.as_ref(),
                                    still_active,
                                );
                                publish(snap);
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
                                let mut snap = coord.snapshot();
                                apply_queue_and_dispatch_state(
                                    &mut snap,
                                    &pending_queue,
                                    dispatcher.as_ref(),
                                    false,
                                );
                                publish(snap);
                                break;
                            }
                        }
                    }

                    stream.stop();

                    if cancelled {
                        coord.cancel_listening();
                        sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                        let mut snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            false,
                        );
                        publish(snap);
                    } else if let Some(reason) = stop_reason {
                        let now_ms = epoch.elapsed().as_millis() as u64;
                        let mut proc_snap = coord.snapshot();
                        proc_snap.phase = PipelinePhase::Processing;
                        apply_queue_and_dispatch_state(
                            &mut proc_snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            true,
                        );
                        publish(proc_snap);

                        coord.stop_listening(reason, now_ms);
                        transfer_commits_and_drain(
                            coord.queue_mut(),
                            &mut pending_queue,
                            dispatcher.as_mut(),
                        );
                        sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                        let mut final_snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut final_snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            false,
                        );
                        drop(coord);
                        drop(active);
                        release_transient_heap();
                        publish(final_snap);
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

fn release_transient_heap() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

fn transfer_commits_and_drain(
    src: &mut PendingCommitQueue,
    dst: &mut PendingCommitQueue,
    dispatcher: Option<&mut InjectionDispatcher>,
) {
    while let Some(item) = src.pop_next() {
        dst.push_existing(item);
    }
    if let Some(disp) = dispatcher
        && !dst.is_empty()
    {
        let _ = disp.drain_queue(dst);
    }
}

fn apply_queue_and_dispatch_state(
    snap: &mut PipelineSnapshot,
    pending_queue: &PendingCommitQueue,
    dispatcher: Option<&InjectionDispatcher>,
    session_active: bool,
) {
    snap.pending_queue_len = pending_queue.len();
    snap.latest_committed_text = pending_queue
        .peek_latest()
        .map(|u| u.text.clone())
        .unwrap_or_default();
    snap.all_committed_text = pending_queue.combined_text();

    if let Some(disp) = dispatcher {
        snap.injected_count = disp.injected_count();
        snap.last_injected_text = disp.last_injected_text().to_owned();
        snap.last_injection_error = disp.last_error().map(str::to_owned);
        snap.latest_audit = disp.latest_audit().cloned();
    }

    if !snap.preview_text.is_empty() {
        snap.display_mode = PreviewDisplayMode::StreamingPreview;
    } else if !pending_queue.is_empty() {
        snap.display_mode = PreviewDisplayMode::FinalizedPending;
    } else if !snap.last_injected_text.is_empty() {
        snap.display_mode = PreviewDisplayMode::InjectedDone;
    } else {
        snap.display_mode = PreviewDisplayMode::Empty;
    }

    if !session_active {
        if let Some(inj_err) = &snap.last_injection_error
            && !pending_queue.is_empty()
        {
            snap.phase = PipelinePhase::Error;
            snap.error_message = Some(inj_err.clone());
        } else if snap.error_message.is_none() {
            if !pending_queue.is_empty() || snap.injected_count > 0 {
                snap.phase = PipelinePhase::Done;
            } else if snap.phase == PipelinePhase::Error {
                // 保持无模型/音频错误态不变
            } else {
                snap.phase = PipelinePhase::Idle;
            }
        }
    }
}
