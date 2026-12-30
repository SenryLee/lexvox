use crate::{
    dispatch::InjectionDispatcher,
    pipeline::{
        DictationCoordinator, PipelineConfig, PipelinePhase, PipelineSnapshot, PreviewDisplayMode,
        StepOutcome,
    },
    queue::{FinalizeReason, PendingCommitQueue},
};
use lexvox_asr::AsrModel;
use lexvox_audio::{AudioSource, TARGET_SAMPLE_RATE};
use lexvox_hotkey::{
    HotkeyBackendStatus, HotkeyController, HotkeyDiagnostics, KeyboardProbe, PipelineBusyState,
    ProbeVerdict, RawKeyEvent, SimulatedTrigger, SyntheticFnTestReport, TriggerAction,
    TriggerConfig, TriggerKey, TriggerStateMachine, append_event_log_lines,
};
use lexvox_inject::{InjectionConfig, TextInjector};
use lexvox_lexicon::{BiasSelection, LEXICON_VERSION, PostProcessor};
use lexvox_models::ModelSlot;
use lexvox_store::{AudioCacheStore, AuditHistoryStore, CacheConfig, StoreDirs};
use std::{
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

/// 音频源工厂：每次开始聆听时创建一个新音频源（麦克风、WAV 文件或测试注入源）。
pub type AudioSourceFactory = Box<dyn FnMut() -> Box<dyn AudioSource> + Send + 'static>;

/// 运行时服务集合：法律纠错润色器、平台上屏器、审计四文本历史、录音缓存与本地脚本配置。
pub struct RuntimeServices {
    pub post_processor: Option<Arc<PostProcessor>>,
    pub injector: Option<Arc<dyn TextInjector>>,
    pub injection_config: InjectionConfig,
    pub audit_store: Option<AuditHistoryStore>,
    pub history_enabled: bool,
    pub store_dirs: Option<StoreDirs>,
    pub cache_config: CacheConfig,
    pub hook_enabled: bool,
    pub hook_path: String,
}

impl Default for RuntimeServices {
    fn default() -> Self {
        Self {
            post_processor: None,
            injector: None,
            injection_config: InjectionConfig::default(),
            audit_store: None,
            history_enabled: true,
            store_dirs: None,
            cache_config: CacheConfig::default(),
            hook_enabled: false,
            hook_path: String::new(),
        }
    }
}

/// 外部发给管线运行时的控制指令（覆盖设置全页热更新与探测控制）。
pub enum PipelineCommand {
    /// 主动清空待上屏队列（如 UI 复位）。
    ClearPendingQueue,
    /// 重试待上屏队列中尚未成功上屏的定稿句（spec §11 / V3 失败重试语义）。
    RetryPendingInjection,
    /// 热更新上屏配置（逐句键入 / 剪贴板粘贴模式、恢复剪贴板与无权限降级开关）。
    UpdateInjectionConfig(InjectionConfig),
    /// 热更新热键状态机配置（按住 / 点按 / 混合模式与长按判定时间，立即生效）。
    UpdateTriggerConfig(TriggerConfig),
    /// 热重新绑定平台主键与备用键（立即重启平台监听）。
    UpdateTriggerKeys {
        primary: TriggerKey,
        fallback: TriggerKey,
    },
    /// 启动首次启动或手动键盘事件探测（拦截按键流直至通过/疑锁定/超时，不触发录音）。
    StartKeyboardProbe {
        target: TriggerKey,
        fallback: TriggerKey,
        timeout_ms: u64,
    },
    /// 取消进行中的键盘事件探测。
    CancelKeyboardProbe,
    /// 执行应用内合成 Fn `FlagsChanged` 链路自测（可选注入真实通道验证状态机与录音启动）。
    RunSyntheticFnSelfTest { dispatch_to_pipeline: bool },
    /// 热更新管线配置（语种、低功耗模式、软上限时长、到时行为、无声自动停等，下次会话生效）。
    UpdatePipelineConfig(PipelineConfig),
    /// 热替换法律纠错润色与 32 偏置处理器（下一句/下次会话立即生效）。
    UpdatePostProcessor(Arc<PostProcessor>),
    /// 热更新录音缓存策略（默认关；开启后每次定稿/续段落盘 WAV 并执行五维清理）。
    UpdateCacheConfig(CacheConfig),
    /// 热更新文字历史开关与保留条数上限。
    UpdateHistoryConfig { enabled: bool, max_entries: usize },
    /// 热更新本地转写脚本配置（transcription hook）。
    UpdateTranscriptionHook { enabled: bool, path: String },
    /// 清空审计历史存储。
    ClearAuditHistory,
    /// 删除单条审计历史。
    DeleteAuditRecord(u64),
    /// 同步模型扫描/加载进度与真实失败原因（消除冷启动瞬时误报「请放置模型包」，加载成功后自动清错）。
    SetModelLoadingStatus {
        loading: bool,
        failure_detail: Option<String>,
    },
    /// 关闭浮窗出错/完成提示并回到待机（不丢弃审计历史与诊断留痕）。
    DismissError,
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

    pub fn update_trigger_config(&self, cfg: TriggerConfig) {
        let _ = self.cmd_tx.send(PipelineCommand::UpdateTriggerConfig(cfg));
    }

    pub fn update_trigger_keys(&self, primary: TriggerKey, fallback: TriggerKey) {
        let _ = self
            .cmd_tx
            .send(PipelineCommand::UpdateTriggerKeys { primary, fallback });
    }

    pub fn start_keyboard_probe(
        &self,
        target: TriggerKey,
        fallback: TriggerKey,
        timeout_ms: u64,
    ) {
        let _ = self.cmd_tx.send(PipelineCommand::StartKeyboardProbe {
            target,
            fallback,
            timeout_ms,
        });
    }

    pub fn cancel_keyboard_probe(&self) {
        let _ = self.cmd_tx.send(PipelineCommand::CancelKeyboardProbe);
    }

    pub fn run_synthetic_fn_self_test(&self, dispatch_to_pipeline: bool) {
        let _ = self.cmd_tx.send(PipelineCommand::RunSyntheticFnSelfTest {
            dispatch_to_pipeline,
        });
    }

    pub fn update_pipeline_config(&self, cfg: PipelineConfig) {
        let _ = self.cmd_tx.send(PipelineCommand::UpdatePipelineConfig(cfg));
    }

    pub fn update_post_processor(&self, processor: Arc<PostProcessor>) {
        let _ = self
            .cmd_tx
            .send(PipelineCommand::UpdatePostProcessor(processor));
    }

    pub fn update_cache_config(&self, cfg: CacheConfig) {
        let _ = self.cmd_tx.send(PipelineCommand::UpdateCacheConfig(cfg));
    }

    pub fn update_history_config(&self, enabled: bool, max_entries: usize) {
        let _ = self.cmd_tx.send(PipelineCommand::UpdateHistoryConfig {
            enabled,
            max_entries,
        });
    }

    pub fn update_transcription_hook(&self, enabled: bool, path: String) {
        let _ = self
            .cmd_tx
            .send(PipelineCommand::UpdateTranscriptionHook { enabled, path });
    }

    pub fn clear_audit_history(&self) {
        let _ = self.cmd_tx.send(PipelineCommand::ClearAuditHistory);
    }

    pub fn delete_audit_record(&self, id: u64) {
        let _ = self.cmd_tx.send(PipelineCommand::DeleteAuditRecord(id));
    }

    pub fn set_model_loading_status(&self, loading: bool, failure_detail: Option<String>) {
        let _ = self.cmd_tx.send(PipelineCommand::SetModelLoadingStatus {
            loading,
            failure_detail,
        });
    }

    pub fn dismiss_error(&self) {
        let _ = self.cmd_tx.send(PipelineCommand::DismissError);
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

/// 管线运行时：在独立后台线程衔接热键状态机、音频源、`ModelSlot`、法律纠错润色、串行上屏、录音缓存与 UI 回调。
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

    /// V3/V4 全链路入口：接入 32 短语解码偏置、定稿同音/别名纠错润色、串行上屏、录音缓存与热更新。
    pub fn spawn_with_services(
        model_slot: Arc<ModelSlot<Arc<dyn AsrModel>>>,
        mut source_factory: AudioSourceFactory,
        mut hotkey: HotkeyController,
        trigger_cfg: TriggerConfig,
        mut pipeline_cfg: PipelineConfig,
        services: RuntimeServices,
        mut on_update: impl FnMut(PipelineSnapshot) + Send + 'static,
    ) -> Result<PipelineHandle, std::io::Error> {
        let sim = hotkey.simulator();
        let hotkey_status = hotkey.live_status();
        let initial_diag = hotkey.diagnostics();
        let (cmd_tx, cmd_rx) = mpsc::channel::<PipelineCommand>();
        let initial_snap = PipelineSnapshot {
            soft_limit_ms: pipeline_cfg.soft_limit_ms,
            remaining_ms: pipeline_cfg.soft_limit_ms,
            hotkey_status: hotkey_status.summary(),
            hotkey_diagnostics: initial_diag.clone(),
            ..PipelineSnapshot::default()
        };
        let shared_snap = Arc::new(Mutex::new(initial_snap));
        let snap_bg = Arc::clone(&shared_snap);

        let mut post_processor = services.post_processor;
        let mut cached_bias: Option<BiasSelection> = post_processor
            .as_ref()
            .map(|p| p.select_bias_phrases());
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
            d.set_history_config(services.history_enabled, lexvox_store::DEFAULT_HISTORY_LIMIT);
            d.set_transcription_hook(services.hook_enabled, services.hook_path);
            d
        });

        let store_dirs = services.store_dirs;
        let mut cache_cfg = services.cache_config;

        let handle = thread::Builder::new()
            .name("lexvox-pipeline".into())
            .spawn(move || {
                // 与 HotkeyController 共享唯一单调时钟起点，消除热键时间戳与状态机宽限期时钟偏移。
                let epoch = hotkey.started_at();
                let mut sm = TriggerStateMachine::new(trigger_cfg);
                let mut pending_queue = PendingCommitQueue::new();
                let mut last_snap = snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let mut last_diag_sync = Instant::now();
                let mut idle_ticks: u64 = 0;
                let mut meta = RuntimeMeta {
                    hotkey_status_text: hotkey.live_status().summary(),
                    hotkey_diagnostics: initial_diag,
                    last_sm_transition: "Idle（尚未发生状态机迁移）".to_owned(),
                    last_self_test: None,
                    active_probe: None,
                    probe_verdict: None,
                    cache_generation: 0,
                    audit_generation: 0,
                    last_cache_error: None,
                    model_loading: false,
                    model_failure_detail: None,
                    hotkey_to_listening_ms: None,
                };
                let sm_log_path = hotkey.event_log_path().map(std::path::Path::to_path_buf);

                let record_sm = |meta: &mut RuntimeMeta, transition: String| {
                    if let Some(path) = &sm_log_path {
                        let unix_ms = SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        append_event_log_lines(
                            path,
                            &[format!("[{unix_ms}][SM_TRANSITION] {transition}\n")],
                        );
                    }
                    meta.last_sm_transition = transition;
                };

                let mut publish = |meta: &RuntimeMeta, mut snap: PipelineSnapshot| {
                    snap.hotkey_status = meta.hotkey_status_text.clone();
                    snap.hotkey_diagnostics = meta.hotkey_diagnostics.clone();
                    snap.last_sm_transition = meta.last_sm_transition.clone();
                    snap.last_self_test = meta.last_self_test.clone();
                    snap.probe_active = meta.active_probe.is_some();
                    snap.probe_verdict = meta.probe_verdict.clone();
                    snap.cache_generation = meta.cache_generation;
                    snap.audit_generation = meta.audit_generation;
                    snap.last_cache_error = meta.last_cache_error.clone();
                    snap.hotkey_to_listening_ms = meta.hotkey_to_listening_ms;
                    if snap != last_snap {
                        last_snap = snap.clone();
                        *snap_bg.lock().unwrap_or_else(|e| e.into_inner()) = snap.clone();
                        on_update(snap);
                    }
                };

                loop {
                    // 1. 响应外部命令
                    let mut shutdown = false;
                    let mut need_publish_idle = false;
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
                                publish(&meta, snap);
                            }
                            PipelineCommand::RetryPendingInjection => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    let summary = disp.drain_queue(&mut pending_queue);
                                    if summary.injected > 0 || summary.failed_error.is_some() {
                                        meta.audit_generation = meta.audit_generation.wrapping_add(1);
                                    }
                                    let mut snap =
                                        snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                    apply_queue_and_dispatch_state(
                                        &mut snap,
                                        &pending_queue,
                                        Some(disp),
                                        false,
                                    );
                                    publish(&meta, snap);
                                }
                            }
                            PipelineCommand::UpdateInjectionConfig(cfg) => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.set_injection_config(cfg);
                                }
                            }
                            PipelineCommand::UpdateTriggerConfig(cfg) => {
                                sm.set_config(cfg);
                            }
                            PipelineCommand::UpdateTriggerKeys { primary, fallback } => {
                                let status = hotkey.rebind(primary, fallback);
                                meta.hotkey_status_text = status.summary();
                                meta.hotkey_diagnostics = hotkey.diagnostics();
                                need_publish_idle = true;
                            }
                            PipelineCommand::StartKeyboardProbe {
                                target,
                                fallback,
                                timeout_ms,
                            } => {
                                let now_ms = epoch.elapsed().as_millis() as u64;
                                let timeout = timeout_ms.max(1000);
                                meta.active_probe = Some((
                                    KeyboardProbe::new(target, fallback, now_ms, timeout),
                                    now_ms,
                                    timeout,
                                ));
                                meta.probe_verdict = Some(ProbeVerdict::Pending);
                                need_publish_idle = true;
                            }
                            PipelineCommand::CancelKeyboardProbe => {
                                meta.active_probe = None;
                                meta.probe_verdict = None;
                                need_publish_idle = true;
                            }
                            PipelineCommand::RunSyntheticFnSelfTest {
                                dispatch_to_pipeline,
                            } => {
                                let report =
                                    hotkey.run_synthetic_fn_self_test(dispatch_to_pipeline);
                                meta.last_self_test = Some(report);
                                meta.hotkey_diagnostics = hotkey.diagnostics();
                                meta.hotkey_status_text = hotkey.live_status().summary();
                                need_publish_idle = true;
                            }
                            PipelineCommand::UpdatePipelineConfig(cfg) => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.set_lang(cfg.lang.clone());
                                }
                                pipeline_cfg = cfg;
                                need_publish_idle = true;
                            }
                            PipelineCommand::UpdatePostProcessor(proc_arc) => {
                                cached_bias = Some(proc_arc.select_bias_phrases());
                                post_processor = Some(proc_arc);
                            }
                            PipelineCommand::UpdateCacheConfig(cfg) => {
                                cache_cfg = cfg;
                                meta.last_cache_error = None;
                                need_publish_idle = true;
                            }
                            PipelineCommand::UpdateHistoryConfig {
                                enabled,
                                max_entries,
                            } => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.set_history_config(enabled, max_entries);
                                }
                                meta.audit_generation = meta.audit_generation.wrapping_add(1);
                                need_publish_idle = true;
                            }
                            PipelineCommand::UpdateTranscriptionHook { enabled, path } => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.set_transcription_hook(enabled, path);
                                }
                            }
                            PipelineCommand::ClearAuditHistory => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.clear_audit_history();
                                }
                                meta.audit_generation = meta.audit_generation.wrapping_add(1);
                                need_publish_idle = true;
                            }
                            PipelineCommand::DeleteAuditRecord(id) => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.delete_audit_record(id);
                                }
                                meta.audit_generation = meta.audit_generation.wrapping_add(1);
                                need_publish_idle = true;
                            }
                            PipelineCommand::SetModelLoadingStatus {
                                loading,
                                failure_detail,
                            } => {
                                meta.model_loading = loading;
                                meta.model_failure_detail = failure_detail;
                                // 模型加载成功后自动清除冷启动残留的无模型错误态，绝不卡死在错误浮窗
                                if !loading && model_slot.current().is_some() {
                                    let mut snap =
                                        snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                    if snap.phase == PipelinePhase::Error
                                        && snap
                                            .error_message
                                            .as_deref()
                                            .is_some_and(|m| m.contains("模型"))
                                    {
                                        snap.phase = PipelinePhase::Idle;
                                        snap.error_message = None;
                                        publish(&meta, snap);
                                    }
                                }
                            }
                            PipelineCommand::DismissError => {
                                if let Some(disp) = dispatcher.as_mut() {
                                    disp.clear_last_error();
                                }
                                let mut snap =
                                    snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                if matches!(snap.phase, PipelinePhase::Error | PipelinePhase::Done)
                                {
                                    snap.phase = PipelinePhase::Idle;
                                }
                                snap.error_message = None;
                                snap.last_injection_error = None;
                                snap.stream_guard_notice = None;
                                snap.display_mode = PreviewDisplayMode::Empty;
                                publish(&meta, snap);
                            }
                            PipelineCommand::Shutdown => shutdown = true,
                        }
                    }
                    if shutdown {
                        break;
                    }

                    if last_diag_sync.elapsed() >= Duration::from_millis(250) {
                        last_diag_sync = Instant::now();
                        let latest_diag = hotkey.diagnostics();
                        let latest_status = hotkey.live_status().summary();
                        if latest_diag != meta.hotkey_diagnostics
                            || latest_status != meta.hotkey_status_text
                        {
                            meta.hotkey_diagnostics = latest_diag;
                            meta.hotkey_status_text = latest_status;
                            need_publish_idle = true;
                        }
                    }

                    if need_publish_idle {
                        let mut snap = snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        snap.soft_limit_ms = pipeline_cfg.soft_limit_ms;
                        if snap.phase == PipelinePhase::Idle {
                            snap.remaining_ms = pipeline_cfg.soft_limit_ms;
                        }
                        if let Some((_, started, timeout)) = &meta.active_probe {
                            let elapsed = epoch.elapsed().as_millis() as u64;
                            snap.probe_remaining_ms =
                                timeout.saturating_sub(elapsed.saturating_sub(*started));
                        } else {
                            snap.probe_remaining_ms = 0;
                        }
                        publish(&meta, snap);
                    }

                    // 2. 等待热键事件（闲置自适应退避：活跃/探测期 20ms，深度静置退避至 1000ms，
                    //    物理热键到达仍通过 blocking channel <0.1ms 即刻唤醒，消除 50Hz 空转）
                    let mut action = None;
                    let mut trigger_event_desc: Option<String> = None;
                    let mut trigger_arrived_at: Option<Instant> = None;
                    if need_publish_idle {
                        idle_ticks = 0;
                    }
                    let wait_ms = compute_idle_wait_ms(meta.active_probe.is_some(), idle_ticks);
                    if let Some(ev) = hotkey.recv_timeout(Duration::from_millis(wait_ms)) {
                        idle_ticks = 0;
                        trigger_arrived_at = Some(Instant::now());
                        if let Some((probe, _, _)) = meta.active_probe.as_mut() {
                            probe.feed(&ev);
                            record_sm(
                                &mut meta,
                                format!("Idle -> Idle（键盘探测拦截：{}）", describe_raw_event(ev)),
                            );
                        } else {
                            let ev_desc = describe_raw_event(ev);
                            action = sm.on_event(ev, PipelineBusyState::Idle);
                            match action {
                                Some(TriggerAction::StartListening) => {
                                    trigger_event_desc = Some(ev_desc.clone());
                                    record_sm(
                                        &mut meta,
                                        format!("Idle -> RequestStartListening（事件：{ev_desc}）"),
                                    );
                                }
                                Some(other) => {
                                    record_sm(
                                        &mut meta,
                                        format!("Idle -> {other:?}（事件：{ev_desc}）"),
                                    );
                                }
                                None => {
                                    record_sm(
                                        &mut meta,
                                        format!("Idle -> Idle（忽略/防抖/冷却或非触发松开：{ev_desc}）"),
                                    );
                                }
                            }
                        }
                    }

                    // 若处于键盘探测模式，优先评估探测结果并推给 UI
                    if let Some((probe, started, timeout)) = meta.active_probe.as_ref() {
                        let now_ms = epoch.elapsed().as_millis() as u64;
                        let verdict = probe.evaluate(now_ms);
                        let remaining = timeout.saturating_sub(now_ms.saturating_sub(*started));
                        let finished = verdict != ProbeVerdict::Pending;
                        meta.probe_verdict = Some(verdict);
                        if finished {
                            meta.active_probe = None;
                        }
                        let mut snap = snap_bg.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        snap.probe_remaining_ms = if finished { 0 } else { remaining };
                        publish(&meta, snap);
                        continue;
                    }

                    if action.is_none() {
                        let now_ms = epoch.elapsed().as_millis() as u64;
                        action = sm.poll(now_ms, PipelineBusyState::Idle);
                    }

                    if action != Some(TriggerAction::StartListening) {
                        idle_ticks = idle_ticks.saturating_add(1);
                        continue;
                    }
                    idle_ticks = 0;
                    let start_wall = trigger_arrived_at.unwrap_or_else(Instant::now);

                    // 3. 拿到当前活动模型句柄（若冷启动模型仍在后台加载，短暂等待至多 4 秒无缝衔接，杜绝瞬时误报无模型）
                    let mut active = model_slot.current();
                    if active.is_none() && meta.model_loading {
                        record_sm(
                            &mut meta,
                            "Idle -> WaitingModelLoad（内置/活动模型正在后台加载，等待就绪后自动开录）"
                                .to_owned(),
                        );
                        let wait_deadline = Instant::now() + Duration::from_secs(4);
                        while active.is_none()
                            && meta.model_loading
                            && Instant::now() < wait_deadline
                        {
                            while let Ok(cmd) = cmd_rx.try_recv() {
                                match cmd {
                                    PipelineCommand::SetModelLoadingStatus {
                                        loading,
                                        failure_detail,
                                    } => {
                                        meta.model_loading = loading;
                                        meta.model_failure_detail = failure_detail;
                                    }
                                    PipelineCommand::Shutdown => {
                                        shutdown = true;
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                            if shutdown {
                                break;
                            }
                            active = model_slot.current();
                            if active.is_none() {
                                thread::sleep(Duration::from_millis(25));
                            }
                        }
                        if shutdown {
                            break;
                        }
                    }

                    let model_ref: Option<&dyn AsrModel> =
                        active.as_ref().map(|a| a.model.as_ref());
                    let mut coord = DictationCoordinator::new(model_ref, pipeline_cfg.clone());
                    if let Some(proc_arc) = &post_processor {
                        if let Some(bias) = cached_bias.clone() {
                            coord =
                                coord.with_prewarmed_post_processor(Arc::clone(proc_arc), bias);
                        } else {
                            let bias = proc_arc.select_bias_phrases();
                            cached_bias = Some(bias.clone());
                            coord =
                                coord.with_prewarmed_post_processor(Arc::clone(proc_arc), bias);
                        }
                    }
                    let start_ms = epoch.elapsed().as_millis() as u64;

                    if let Err(err) = coord.start_listening(start_ms) {
                        let detailed_err = if err == crate::PipelineError::NoActiveModel {
                            if meta.model_loading {
                                "识别模型仍在后台加载/校验中，请稍候 1 秒再按触发键。".to_owned()
                            } else if let Some(real_cause) = &meta.model_failure_detail {
                                format!("识别模型未能加载：{real_cause}")
                            } else {
                                err.to_string()
                            }
                        } else {
                            err.to_string()
                        };
                        coord.report_error(detailed_err.clone());
                        record_sm(
                            &mut meta,
                            format!("Idle -> Error（启动会话失败：{detailed_err}）"),
                        );
                        sm.reset_to_idle(start_ms);
                        let mut snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            false,
                        );
                        publish(&meta, snap);
                        continue;
                    }

                    // 3.5 开始聆听瞬间捕获目标应用与编辑区焦点（2026-12-30 流式直入规范）；
                    //     遇密码框或终端立即给出明确提示而不盲录。
                    if let Some(disp) = dispatcher.as_mut() {
                        match disp.begin_streaming_session() {
                            Ok(target_opt) => {
                                if let Some(t) = target_opt {
                                    record_sm(
                                        &mut meta,
                                        format!("CaptureTarget {}", t.short_summary()),
                                    );
                                }
                            }
                            Err(target_err) => {
                                record_sm(
                                    &mut meta,
                                    format!("Idle -> Error（目标窗口拒绝注入：{target_err}）"),
                                );
                                coord.report_error(target_err);
                                sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                                let mut snap = coord.snapshot();
                                apply_queue_and_dispatch_state(
                                    &mut snap,
                                    &pending_queue,
                                    dispatcher.as_ref(),
                                    false,
                                );
                                publish(&meta, snap);
                                continue;
                            }
                        }
                    }

                    // 4. 启动音频采集源
                    let mut source = source_factory();
                    let mut stream = match source.start() {
                        Ok(s) => s,
                        Err(err) => {
                            record_sm(
                                &mut meta,
                                format!("Idle -> Error（音频源启动失败：{err}）"),
                            );
                            coord.report_error(err.to_string());
                            sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                            let mut snap = coord.snapshot();
                            apply_queue_and_dispatch_state(
                                &mut snap,
                                &pending_queue,
                                dispatcher.as_ref(),
                                false,
                            );
                            publish(&meta, snap);
                            continue;
                        }
                    };

                    let hk_ms = start_wall.elapsed().as_secs_f64() * 1000.0;
                    meta.hotkey_to_listening_ms = Some(hk_ms);
                    record_sm(
                        &mut meta,
                        format!(
                            "Idle -> Listening（已开录，触发：{}，音频源：{}，首响应 {:.1}ms）",
                            trigger_event_desc.as_deref().unwrap_or("Trigger"),
                            source.device_name(),
                            hk_ms
                        ),
                    );

                    {
                        let mut snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            true,
                        );
                        publish(&meta, snap);
                    }

                    // 5. 实时音频 -> VAD -> ASR 流式循环（句末 Commit 实时送入上屏队列并消费）
                    let mut stop_reason: Option<FinalizeReason> = None;
                    let mut cancelled = false;
                    let mut cached_samples: Vec<f32> = Vec::new();
                    let mut last_audio_wall = Instant::now();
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
                                PipelineCommand::UpdateTriggerConfig(cfg) => {
                                    sm.set_config(cfg);
                                }
                                PipelineCommand::UpdatePipelineConfig(cfg) => {
                                    if let Some(disp) = dispatcher.as_mut() {
                                        disp.set_lang(cfg.lang.clone());
                                    }
                                    pipeline_cfg = cfg;
                                }
                                PipelineCommand::UpdatePostProcessor(proc_arc) => {
                                    cached_bias = Some(proc_arc.select_bias_phrases());
                                    post_processor = Some(proc_arc);
                                }
                                PipelineCommand::UpdateCacheConfig(cfg) => {
                                    cache_cfg = cfg;
                                    if !cache_cfg.enabled {
                                        cached_samples.clear();
                                    }
                                }
                                PipelineCommand::UpdateHistoryConfig {
                                    enabled,
                                    max_entries,
                                } => {
                                    if let Some(disp) = dispatcher.as_mut() {
                                        disp.set_history_config(enabled, max_entries);
                                    }
                                }
                                PipelineCommand::UpdateTranscriptionHook { enabled, path } => {
                                    if let Some(disp) = dispatcher.as_mut() {
                                        disp.set_transcription_hook(enabled, path);
                                    }
                                }
                                PipelineCommand::ClearAuditHistory => {
                                    if let Some(disp) = dispatcher.as_mut() {
                                        disp.clear_audit_history();
                                    }
                                    meta.audit_generation = meta.audit_generation.wrapping_add(1);
                                }
                                PipelineCommand::DeleteAuditRecord(id) => {
                                    if let Some(disp) = dispatcher.as_mut() {
                                        disp.delete_audit_record(id);
                                    }
                                    meta.audit_generation = meta.audit_generation.wrapping_add(1);
                                }
                                PipelineCommand::ClearPendingQueue
                                | PipelineCommand::RetryPendingInjection
                                | PipelineCommand::UpdateTriggerKeys { .. }
                                | PipelineCommand::StartKeyboardProbe { .. }
                                | PipelineCommand::CancelKeyboardProbe
                                | PipelineCommand::RunSyntheticFnSelfTest { .. }
                                | PipelineCommand::SetModelLoadingStatus { .. }
                                | PipelineCommand::DismissError => {}
                            }
                        }
                        if shutdown {
                            break;
                        }

                        while let Some(ev) = hotkey.try_recv() {
                            let ev_desc = describe_raw_event(ev);
                            match sm.on_event(ev, PipelineBusyState::Listening) {
                                Some(TriggerAction::StopListening) => {
                                    stop_reason = Some(FinalizeReason::ManualStop);
                                    record_sm(
                                        &mut meta,
                                        format!("Listening -> Processing（手动停录：{ev_desc}）"),
                                    );
                                }
                                Some(TriggerAction::CancelListening) => {
                                    cancelled = true;
                                    record_sm(
                                        &mut meta,
                                        format!("Listening -> Idle（Esc 取消：{ev_desc}）"),
                                    );
                                }
                                _ => {
                                    if sm.is_toggle_locked()
                                        && matches!(ev, RawKeyEvent::TriggerUp { .. })
                                    {
                                        record_sm(
                                            &mut meta,
                                            format!(
                                                "Listening(Locked)（短按进入锁定录音，再按一次停止：{ev_desc}）"
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                        if stop_reason.is_none() && !cancelled {
                            let now_ms = epoch.elapsed().as_millis() as u64;
                            if sm.poll(now_ms, PipelineBusyState::Listening)
                                == Some(TriggerAction::StopListening)
                            {
                                stop_reason = Some(FinalizeReason::ManualStop);
                                record_sm(
                                    &mut meta,
                                    "Listening -> Processing（长按松手宽限期 50ms 到期停录）"
                                        .to_owned(),
                                );
                            }
                        }

                        if cancelled || stop_reason.is_some() {
                            break;
                        }

                        match stream.recv_frame(Duration::from_millis(15)) {
                            Ok(Some(frame)) => {
                                // 系统睡眠/锁屏唤醒防护：若两帧音频之间实际间隔超过 30 秒，安全收尾避免残留挂起会话
                                if last_audio_wall.elapsed() > Duration::from_secs(30) {
                                    record_sm(
                                        &mut meta,
                                        "Listening -> Processing（检测到系统休眠/锁屏恢复，自动安全收尾）"
                                            .to_owned(),
                                    );
                                    stop_reason = Some(FinalizeReason::ManualStop);
                                    break;
                                }
                                last_audio_wall = Instant::now();
                                if cache_cfg.enabled {
                                    cached_samples.extend_from_slice(&frame.samples);
                                }
                                let now_ms = epoch.elapsed().as_millis() as u64;
                                let outcome = coord.push_frame(&frame, now_ms);
                                let drained = transfer_commits_and_finalize(
                                    coord.queue_mut(),
                                    &mut pending_queue,
                                    dispatcher.as_mut(),
                                );
                                if drained {
                                    meta.audit_generation = meta.audit_generation.wrapping_add(1);
                                }
                                let mut snap = coord.snapshot();
                                // P5 流式节流合批 + 不稳定尾部暂缓 + 防整段刷新守卫直入光标处
                                if !snap.preview_text.is_empty()
                                    && let Some(disp) = dispatcher.as_mut()
                                    && let Err(stream_err) =
                                        disp.sync_streaming_partial_throttled(&snap.preview_text)
                                {
                                    record_sm(
                                        &mut meta,
                                        format!("Listening -> Error（流式注入失败：{stream_err}）"),
                                    );
                                    coord.report_error(stream_err);
                                    snap = coord.snapshot();
                                }
                                if matches!(outcome, StepOutcome::RolledOver { .. })
                                    && cache_cfg.enabled
                                    && !cached_samples.is_empty()
                                {
                                    flush_audio_cache(
                                        &store_dirs,
                                        &cache_cfg,
                                        &mut cached_samples,
                                        &mut meta.cache_generation,
                                        &mut meta.last_cache_error,
                                    );
                                }
                                let still_active =
                                    outcome != StepOutcome::Stopped && coord.phase() == PipelinePhase::Listening;
                                apply_queue_and_dispatch_state(
                                    &mut snap,
                                    &pending_queue,
                                    dispatcher.as_ref(),
                                    still_active,
                                );
                                publish(&meta, snap);
                                if !still_active {
                                    if let Some(disp) = dispatcher.as_mut() {
                                        disp.end_streaming_session();
                                    }
                                    sm.reset_to_idle(now_ms);
                                    if cache_cfg.enabled && !cached_samples.is_empty() {
                                        flush_audio_cache(
                                            &store_dirs,
                                            &cache_cfg,
                                            &mut cached_samples,
                                            &mut meta.cache_generation,
                                            &mut meta.last_cache_error,
                                        );
                                    }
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
                                publish(&meta, snap);
                                break;
                            }
                        }
                    }

                    stream.stop();

                    if cancelled {
                        cached_samples.clear();
                        if let Some(disp) = dispatcher.as_mut() {
                            disp.cancel_streaming_open_span();
                        }
                        coord.cancel_listening();
                        sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                        let mut snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            false,
                        );
                        publish(&meta, snap);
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
                        publish(&meta, proc_snap);

                        coord.stop_listening(reason, now_ms);
                        let drained = transfer_commits_and_finalize(
                            coord.queue_mut(),
                            &mut pending_queue,
                            dispatcher.as_mut(),
                        );
                        if drained {
                            meta.audit_generation = meta.audit_generation.wrapping_add(1);
                        }
                        if cache_cfg.enabled && !cached_samples.is_empty() {
                            flush_audio_cache(
                                &store_dirs,
                                &cache_cfg,
                                &mut cached_samples,
                                &mut meta.cache_generation,
                                &mut meta.last_cache_error,
                            );
                        }
                        sm.reset_to_idle(epoch.elapsed().as_millis() as u64);
                        let mut final_snap = coord.snapshot();
                        apply_queue_and_dispatch_state(
                            &mut final_snap,
                            &pending_queue,
                            dispatcher.as_ref(),
                            false,
                        );
                        if let Some(disp) = dispatcher.as_mut() {
                            disp.end_streaming_session();
                        }
                        drop(coord);
                        drop(active);
                        release_transient_heap();
                        publish(&meta, final_snap);
                    } else if let Some(disp) = dispatcher.as_mut() {
                        disp.end_streaming_session();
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

struct RuntimeMeta {
    hotkey_status_text: String,
    hotkey_diagnostics: HotkeyDiagnostics,
    last_sm_transition: String,
    last_self_test: Option<SyntheticFnTestReport>,
    active_probe: Option<(KeyboardProbe, u64, u64)>,
    probe_verdict: Option<ProbeVerdict>,
    cache_generation: u64,
    audit_generation: u64,
    last_cache_error: Option<String>,
    model_loading: bool,
    model_failure_detail: Option<String>,
    hotkey_to_listening_ms: Option<f64>,
}

/// 闲置态管线线程自适应退避等待时长（ms，纯函数便于单测）：
/// - 键盘探测期或刚结束活动的前 20 轮保持 20ms 高响应；
/// - 连续无事件时逐级退避至 100ms → 300ms → 1000ms（闲置唤醒由 3000 次/分压降至 ~60 次/分，
///   物理热键仍由阻塞 channel <0.1ms 即刻唤醒）。
pub fn compute_idle_wait_ms(probe_active: bool, idle_ticks: u64) -> u64 {
    if probe_active || idle_ticks < 20 {
        20
    } else if idle_ticks < 40 {
        100
    } else if idle_ticks < 60 {
        300
    } else {
        1_000
    }
}

fn describe_raw_event(ev: RawKeyEvent) -> String {
    match ev {
        RawKeyEvent::TriggerDown { key, at_ms } => format!("TriggerDown({}) @{at_ms}ms", key.label()),
        RawKeyEvent::TriggerUp { key, at_ms } => format!("TriggerUp({}) @{at_ms}ms", key.label()),
        RawKeyEvent::CancelDown { at_ms } => format!("CancelDown(Esc) @{at_ms}ms"),
        RawKeyEvent::FunctionKeyObserved { f_num, at_ms } => {
            format!("FunctionKeyObserved(F{f_num}) @{at_ms}ms")
        }
    }
}

fn flush_audio_cache(
    store_dirs: &Option<StoreDirs>,
    cache_cfg: &CacheConfig,
    samples: &mut Vec<f32>,
    cache_generation: &mut u64,
    last_cache_error: &mut Option<String>,
) {
    let Some(dirs) = store_dirs.as_ref() else {
        samples.clear();
        return;
    };
    let store = AudioCacheStore::from_config(dirs, cache_cfg);
    match store.write_recording_pcm16(samples, TARGET_SAMPLE_RATE) {
        Ok(_) => {
            let _ = store.enforce_retention(cache_cfg, SystemTime::now());
            *cache_generation = cache_generation.wrapping_add(1);
            *last_cache_error = None;
        }
        Err(err) => {
            *last_cache_error = Some(err.to_string());
        }
    }
    samples.clear();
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

fn transfer_commits_and_finalize(
    src: &mut PendingCommitQueue,
    dst: &mut PendingCommitQueue,
    dispatcher: Option<&mut InjectionDispatcher>,
) -> bool {
    let mut moved = false;
    while let Some(item) = src.pop_next() {
        dst.push_existing(item);
        moved = true;
    }
    if let Some(disp) = dispatcher
        && !dst.is_empty()
    {
        let summary = disp.finalize_streaming_commits(dst);
        return moved || summary.injected > 0 || summary.failed_error.is_some();
    }
    moved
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
        snap.captured_target_summary = disp.captured_target_summary();
        snap.streaming_inserted_text = disp.streaming_inserted_text().to_owned();
        snap.streaming_revision_count = disp.streaming_revision_count();
        snap.streaming_retyped_chars = disp.streaming_retyped_chars();
        snap.stream_guard_notice = disp.last_guard_notice().map(str::to_owned);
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
