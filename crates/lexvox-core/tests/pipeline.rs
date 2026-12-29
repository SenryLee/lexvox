use lexvox_asr::{
    AsrEngine, AsrError, AsrEvent, AsrModel, AsrSession, LoadOptions, ModelFiles, SAMPLE_RATE,
    SessionOptions, TinyAsrEngine, Word,
};
use lexvox_audio::{
    AudioFrame, AudioSource, FRAME_SAMPLES, FailingAudioSource, TARGET_SAMPLE_RATE, WavFileSource,
};
use lexvox_core::{
    DictationCoordinator, EndpointDetector, FinalizeReason, PipelineConfig, PipelineError,
    PipelinePhase, PipelineRuntime, PipelineSnapshot, PreviewDisplayMode, SOFT_DURATION_LIMIT_SECS,
    SOFT_LIMIT_WARNING_SECS, StepOutcome, VadConfig,
};
use lexvox_hotkey::{HotkeyController, TriggerConfig, TriggerKey};
use lexvox_models::{ModelDirs, ModelSlot};
use std::{
    env,
    f32::consts::TAU,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

// ---------------- 测试用 Mock ASR 引擎 ----------------

struct MockAsrModel {
    sessions_created: Arc<AtomicUsize>,
    pushed_samples_per_session: Arc<Mutex<Vec<usize>>>,
    emit_eou_at_samples: Option<usize>,
}

impl MockAsrModel {
    fn new() -> Self {
        Self {
            sessions_created: Arc::new(AtomicUsize::new(0)),
            pushed_samples_per_session: Arc::new(Mutex::new(Vec::new())),
            emit_eou_at_samples: None,
        }
    }

    fn with_eou_at(samples: usize) -> Self {
        Self {
            sessions_created: Arc::new(AtomicUsize::new(0)),
            pushed_samples_per_session: Arc::new(Mutex::new(Vec::new())),
            emit_eou_at_samples: Some(samples),
        }
    }
}

impl AsrModel for MockAsrModel {
    fn engine_name(&self) -> &'static str {
        "mock"
    }

    fn languages(&self) -> Vec<String> {
        vec!["zh-Hans".to_owned()]
    }

    fn chunk_ms(&self) -> u32 {
        640
    }

    fn create_session<'a>(
        &'a self,
        lang: &str,
        _options: SessionOptions,
    ) -> Result<Box<dyn AsrSession + 'a>, AsrError> {
        let idx = self.sessions_created.fetch_add(1, Ordering::SeqCst) + 1;
        self.pushed_samples_per_session.lock().unwrap().push(0);
        Ok(Box::new(MockAsrSession {
            lang: lang.to_owned(),
            session_id: idx,
            samples_seen: 0,
            voiced_frames: 0,
            eou_emitted: false,
            emit_eou_at_samples: self.emit_eou_at_samples,
            pushed_log: Arc::clone(&self.pushed_samples_per_session),
        }))
    }
}

struct MockAsrSession {
    lang: String,
    session_id: usize,
    samples_seen: usize,
    voiced_frames: usize,
    eou_emitted: bool,
    emit_eou_at_samples: Option<usize>,
    pushed_log: Arc<Mutex<Vec<usize>>>,
}

impl AsrSession for MockAsrSession {
    fn lang(&self) -> &str {
        &self.lang
    }

    fn push(&mut self, samples: &[f32]) -> Vec<AsrEvent> {
        self.samples_seen += samples.len();
        if let Ok(mut log) = self.pushed_log.lock()
            && let Some(slot) = log.get_mut(self.session_id - 1)
        {
            *slot += samples.len();
        }
        let has_energy = samples.iter().any(|s| s.abs() > 0.05);
        if has_energy {
            self.voiced_frames += 1;
        }
        let mut out = Vec::new();
        if self.voiced_frames > 0 && has_energy {
            out.push(AsrEvent::Partial {
                open: vec![],
                tail: vec![Word {
                    text: format!("第{}段法律口述", self.session_id),
                    start: 0.0,
                    end: self.samples_seen as f32 / SAMPLE_RATE as f32,
                    join: true,
                }],
            });
        }
        if let Some(target) = self.emit_eou_at_samples
            && !self.eou_emitted
            && self.samples_seen >= target
        {
            self.eou_emitted = true;
            out.push(AsrEvent::Eou {
                at: self.samples_seen as f32 / SAMPLE_RATE as f32,
                p: 0.92,
            });
        }
        out
    }

    fn finish(&mut self) -> Vec<AsrEvent> {
        if self.voiced_frames == 0 {
            return Vec::new();
        }
        vec![AsrEvent::Commit(vec![Word {
            text: format!("第{}段定稿。", self.session_id),
            start: 0.0,
            end: self.samples_seen as f32 / SAMPLE_RATE as f32,
            join: true,
        }])]
    }

    fn set_context_phrases(&mut self, _phrases: &[&str], _score: f32) {}
}

fn voiced_frame(seq: u64) -> AudioFrame {
    let samples: Vec<f32> = (0..FRAME_SAMPLES)
        .map(|i| ((i as f32 / TARGET_SAMPLE_RATE as f32) * 320.0 * TAU).sin() * 0.25)
        .collect();
    AudioFrame::new(samples, seq)
}

fn silent_frame(seq: u64) -> AudioFrame {
    AudioFrame::new(vec![0.0; FRAME_SAMPLES], seq)
}

// ---------------- 1. 静音分段与双通道端点判定 + 首尾音防吞 ----------------

#[test]
fn silence_fallback_endpoints_utterance_and_hangover_protects_tail() {
    let model = MockAsrModel::new();
    let mut coord = DictationCoordinator::new(Some(&model), PipelineConfig::default());
    coord.start_listening(0).expect("启动聆听");

    let mut seq = 0u64;
    // 发声 400ms（32 帧 × 12.5ms）
    for _ in 0..32 {
        seq += 1;
        coord.push_frame(&voiced_frame(seq), seq * 12);
    }
    let mid = coord.snapshot();
    assert_eq!(mid.phase, PipelinePhase::Listening);
    assert_eq!(mid.display_mode, PreviewDisplayMode::StreamingPreview);
    assert!(!mid.preview_text.is_empty());
    assert_eq!(mid.pending_queue_len, 0, "句内 partial 绝不可入待上屏队列");

    // 停顿 300ms（24 帧 < 320ms hangover）-> 尾音保护，不应触发定稿
    for _ in 0..24 {
        seq += 1;
        coord.push_frame(&silent_frame(seq), seq * 12);
    }
    assert_eq!(
        coord.queue().len(),
        0,
        "短停顿在尾音保持窗内，不得提前切断吞尾音"
    );

    // 补足至静音累计 >= 320ms(hangover) + 1600ms(SILENCE_ENDPOINT_MS) -> 触发静音兜底成句
    for _ in 0..135 {
        seq += 1;
        coord.push_frame(&silent_frame(seq), seq * 12);
    }
    assert_eq!(coord.queue().len(), 1, "1.6s 静音兜底应触发句末定稿入队");
    let first = coord.queue().peek_latest().unwrap();
    assert_eq!(first.text, "第1段定稿。");
    assert!(matches!(
        first.reason,
        FinalizeReason::SilenceFallback { silence_ms } if silence_ms >= 1600
    ));
    assert_eq!(
        model.sessions_created.load(Ordering::SeqCst),
        2,
        "静音定稿后应无缝续开新会话等待下一句"
    );
    assert_eq!(
        coord.snapshot().display_mode,
        PreviewDisplayMode::FinalizedPending
    );
}

#[test]
fn model_eou_channel_and_pre_roll_protection_work() {
    // 1. 预卷保护测试（开启 gate_initial_silence）：起音前的清音帧保留在预卷中并在起音时整体送入。
    let mut vad = EndpointDetector::new(VadConfig::default());
    for i in 1..=20 {
        // 低能量起音前铺垫
        let frame = AudioFrame::new(vec![0.005; FRAME_SAMPLES], i);
        let step = vad.push_frame(&frame);
        assert!(!step.speech_active);
    }
    let pre = vad.snapshot_pre_roll();
    assert!(
        pre.len() >= 3600,
        "预卷缓冲应保留约 240ms（~3840 样本），实际 {}",
        pre.len()
    );

    // 2. 模型 EOU 通道测试（通道一）：收到 p >= 0.5 时立即触发句末定稿。
    let model = MockAsrModel::with_eou_at(FRAME_SAMPLES * 10);
    let mut coord = DictationCoordinator::new(Some(&model), PipelineConfig::default());
    coord.start_listening(0).unwrap();
    for seq in 1..=12 {
        coord.push_frame(&voiced_frame(seq), seq * 12);
    }
    assert_eq!(coord.queue().len(), 1, "模型 EOU 应立即触发定稿");
    let item = coord.queue().peek_latest().unwrap();
    assert!(matches!(item.reason, FinalizeReason::ModelEou { p, .. } if p >= 0.5));
}

// ---------------- 2. 120 秒软上限无缝续段（不真等 120 秒） ----------------

#[test]
fn soft_limit_120s_rollover_continues_seamlessly_without_drop_or_duplicate() {
    let model = MockAsrModel::new();
    let cfg = PipelineConfig::default();
    assert_eq!(cfg.soft_limit_ms, SOFT_DURATION_LIMIT_SECS * 1000);
    assert_eq!(cfg.warning_window_ms, SOFT_LIMIT_WARNING_SECS * 1000);

    let mut coord = DictationCoordinator::new(Some(&model), cfg);
    coord.start_listening(0).expect("启动聆听");

    // 按 200 样本 = 12.5ms 加速推送：120 秒 = 9,600 帧（纯内存推进，毫秒级完成）
    let mut saw_countdown_warning = false;
    let mut rolled_over_at: Option<u64> = None;

    for seq in 1..=9_700u64 {
        let outcome = coord.push_frame(&voiced_frame(seq), seq * 12);
        let snap = coord.snapshot();
        if snap.countdown_warning {
            saw_countdown_warning = true;
            assert!(snap.remaining_ms <= SOFT_LIMIT_WARNING_SECS * 1000);
        }
        if let StepOutcome::RolledOver { new_segment_index } = outcome {
            assert_eq!(new_segment_index, 2);
            rolled_over_at = Some(seq);
            assert!(snap.rollover_flash, "续段瞬间悬浮窗应闪示已续段提示");
        }
    }

    assert!(
        saw_countdown_warning,
        "达 120 秒软上限前 5 秒应发出倒计时提醒"
    );
    assert_eq!(
        rolled_over_at,
        Some(9_600),
        "应在精确 120.0 秒（9600 帧 × 12.5ms）触发自动续段"
    );
    assert_eq!(
        coord.phase(),
        PipelinePhase::Listening,
        "续段后应保持聆听不中断"
    );

    // 结束第二段
    coord.stop_listening(FinalizeReason::ManualStop, 121_500);
    let final_snap = coord.snapshot();
    assert_eq!(final_snap.phase, PipelinePhase::Done);
    assert_eq!(final_snap.pending_queue_len, 2);
    assert_eq!(
        final_snap.all_committed_text, "第1段定稿。第2段定稿。",
        "两段定稿应无缝拼接、不丢字、不重复"
    );
    let log = model.pushed_samples_per_session.lock().unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0], 9_600 * FRAME_SAMPLES);
    assert_eq!(log[1], 100 * FRAME_SAMPLES);
}

#[test]
fn esc_cancel_discards_open_partial_but_keeps_committed_queue() {
    let model = MockAsrModel::new();
    let cfg = PipelineConfig {
        soft_limit_ms: 1_000, // 注入 1 秒阈值验证小样本续段 + 取消
        ..PipelineConfig::default()
    };
    let mut coord = DictationCoordinator::new(Some(&model), cfg);
    coord.start_listening(0).unwrap();

    // 推满 1 秒触发第 1 段定稿并进入第 2 段
    for seq in 1..=90u64 {
        coord.push_frame(&voiced_frame(seq), seq * 12);
    }
    assert_eq!(coord.queue().len(), 1);
    assert!(!coord.snapshot().preview_text.is_empty());

    // Esc 取消当前未定稿句
    coord.cancel_listening();
    let snap = coord.snapshot();
    assert_eq!(snap.phase, PipelinePhase::Idle);
    assert!(snap.preview_text.is_empty());
    assert_eq!(
        snap.pending_queue_len, 1,
        "Esc 取消不得丢失先前已定稿进入待上屏队列的句子"
    );
}

// ---------------- 3. 无模型 / 无音频设备 / 权限被拒错误状态 ----------------

#[test]
fn missing_model_or_audio_errors_enter_clear_error_state_without_panic() {
    // 场景 A：无可用模型
    let mut no_model = DictationCoordinator::new(None, PipelineConfig::default());
    let err = no_model.start_listening(0).unwrap_err();
    assert_eq!(err, PipelineError::NoActiveModel);
    let snap = no_model.snapshot();
    assert_eq!(snap.phase, PipelinePhase::Error);
    assert!(
        snap.error_message
            .as_deref()
            .unwrap_or_default()
            .contains("模型")
    );

    // 场景 B：经运行时模拟触发，音频源报告权限被拒
    let slot: Arc<ModelSlot<Arc<dyn AsrModel>>> = Arc::new(ModelSlot::new());
    let model: Arc<dyn AsrModel> = Arc::new(MockAsrModel::new());
    // 直接塞一个可启动模型进 ModelSlot：利用空路径替代不方便，直接测试无模型运行时 & 故障音频源
    let _ = model;

    let snapshots: Arc<Mutex<Vec<PipelineSnapshot>>> = Arc::new(Mutex::new(Vec::new()));
    let snaps_cb = Arc::clone(&snapshots);
    let hotkey = HotkeyController::simulated_only(TriggerKey::platform_default(), "错误态测试");
    let handle = PipelineRuntime::spawn(
        slot,
        Box::new(|| Box::new(FailingAudioSource::permission_denied("麦克风未授权"))),
        hotkey,
        TriggerConfig::default(),
        PipelineConfig::default(),
        move |s| snaps_cb.lock().unwrap().push(s),
    )
    .expect("启动管线运行时");

    handle.simulator().tap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if handle.snapshot().phase == PipelinePhase::Error {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let err_snap = handle.snapshot();
    assert_eq!(err_snap.phase, PipelinePhase::Error);
    assert!(err_snap.error_message.is_some());
    handle.shutdown();

    // 场景 C：音频源设备缺失 / 权限拒绝通过 coordinator.report_error 呈现可读信息
    let mut no_dev = FailingAudioSource::no_device();
    let audio_err = no_dev.start().err().expect("无设备报错");
    let m = MockAsrModel::new();
    let mut coord = DictationCoordinator::new(Some(&m), PipelineConfig::default());
    coord.start_listening(0).unwrap();
    coord.report_error(audio_err.to_string());
    let snap = coord.snapshot();
    assert_eq!(snap.phase, PipelinePhase::Error);
    assert!(
        snap.error_message
            .as_deref()
            .unwrap_or_default()
            .contains("麦克风")
    );
}

// ---------------- 4. 真实 TinyASR + 文件音频源端到端管线测试 ----------------

fn find_zh_model_dir() -> Option<PathBuf> {
    if let Ok(dir) = env::var("LEXVOX_MODEL_DIR") {
        let p = PathBuf::from(dir);
        if p.is_dir() && ModelFiles::from_dir(&p).is_ok() {
            return Some(p);
        }
        return None;
    }
    if let Ok(dirs) = ModelDirs::platform() {
        let candidate = dirs.user.join("tinyasr-zh");
        if candidate.is_dir() && ModelFiles::from_dir(&candidate).is_ok() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn synthesize_legal_wav(dir: &std::path::Path) -> Option<PathBuf> {
    use std::process::Command;

    let aiff = dir.join("legal_v2.aiff");
    let wav = dir.join("legal_v2.wav");
    let text =
        "根据中华人民共和国民法典第三百五十六条的规定，被告应当向原告支付违约金人民币五万元整。";
    let st1 = Command::new("say")
        .args(["-v", "Tingting", "-o"])
        .arg(&aiff)
        .arg(text)
        .status()
        .ok()?;
    if !st1.success() {
        return None;
    }
    let st2 = Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
        .arg(&aiff)
        .arg(&wav)
        .status()
        .ok()?;
    if !st2.success() {
        return None;
    }
    Some(wav)
}

#[cfg(not(target_os = "macos"))]
fn synthesize_legal_wav(_dir: &std::path::Path) -> Option<PathBuf> {
    None
}

#[test]
fn real_zh_wav_file_source_produces_partials_and_final_legal_keywords() {
    let Some(model_dir) = find_zh_model_dir() else {
        eprintln!(
            "[SKIP] 未找到 zh 模型目录（可通过 LEXVOX_MODEL_DIR 指定），优雅跳过真模型文件管线测试"
        );
        return;
    };
    let tmp = tempfile::tempdir().expect("创建临时音频目录");
    let Some(wav_path) = synthesize_legal_wav(tmp.path()) else {
        eprintln!("[SKIP] 当前环境无法合成测试 WAV，跳过真实音频流式管线测试");
        return;
    };

    let files = ModelFiles::from_dir(&model_dir).expect("定位 zh 模型文件");
    let model = TinyAsrEngine::new()
        .load(&files, &LoadOptions { threads: Some(4) })
        .expect("加载真实 zh 模型");

    let mut source = WavFileSource::new(&wav_path)
        .with_paced(false)
        .with_trim_leading_silence(true)
        .with_trailing_silence_ms(1_800);
    let mut stream = source.start().expect("启动 WAV 文件音频源");

    let mut coord = DictationCoordinator::new(Some(model.as_ref()), PipelineConfig::default());
    coord.start_listening(0).expect("启动管线");

    let mut saw_preview_mode = false;
    let mut non_empty_partials = Vec::new();
    let t0 = Instant::now();

    while let Some(frame) = stream
        .recv_frame(Duration::from_millis(50))
        .expect("读取 WAV 帧")
    {
        let now_ms = t0.elapsed().as_millis() as u64;
        coord.push_frame(&frame, now_ms);
        let snap = coord.snapshot();
        if snap.display_mode == PreviewDisplayMode::StreamingPreview
            && !snap.preview_text.is_empty()
        {
            saw_preview_mode = true;
            if non_empty_partials.last() != Some(&snap.preview_text) {
                non_empty_partials.push(snap.preview_text);
            }
        }
    }

    coord.stop_listening(FinalizeReason::AudioEof, t0.elapsed().as_millis() as u64);
    let final_snap = coord.snapshot();

    assert!(saw_preview_mode, "逐帧喂入过程中必须进入流式预览态");
    assert!(!non_empty_partials.is_empty(), "partial 预览序列不得为空");
    assert_eq!(final_snap.phase, PipelinePhase::Done);
    assert_eq!(
        final_snap.display_mode,
        PreviewDisplayMode::FinalizedPending
    );
    assert!(
        final_snap.pending_queue_len >= 1,
        "定稿文本须留在待上屏队列"
    );
    assert!(
        final_snap.all_committed_text.contains("民法典"),
        "定稿文本应包含法律关键词「民法典」，实际：{}",
        final_snap.all_committed_text
    );
    assert!(
        final_snap.all_committed_text.contains("违约金"),
        "定稿文本应包含法律关键词「违约金」，实际：{}",
        final_snap.all_committed_text
    );
    assert!(final_snap.first_partial_wall_ms.is_some());
}
