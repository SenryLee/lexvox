use crate::{
    queue::{FinalizeReason, PendingCommitQueue},
    vad::{EndpointDetector, EndpointSignal, VadConfig},
};
use lexvox_asr::{AsrEvent, AsrModel, AsrSession, SessionOptions, Word, join_words};
use lexvox_audio::{AudioFrame, AudioRingBuffer, TARGET_SAMPLE_RATE};
use lexvox_hotkey::{HotkeyDiagnostics, ProbeVerdict, SyntheticFnTestReport};
use lexvox_lexicon::{BiasSelection, PostProcessor};
use lexvox_store::AuditRecord;
use std::{error::Error, fmt, sync::Arc};

/// 0.1.4 精度优化后的默认二遍定稿解码 beam 宽度（对照实测：较 beam=4 再降 0.40% CER，RTF 仅 0.082 << 0.30）。
pub const DEFAULT_PIPELINE_BEAM: usize = 8;

/// 单次录音软上限默认 120 秒（spec §0.1 / §8.1，V4 接入设置页 10–600 秒可调）。
pub const SOFT_DURATION_LIMIT_SECS: u64 = 120;

/// 软上限到期前 5 秒悬浮窗倒计时提醒（spec §0.1 / §8.1）。
pub const SOFT_LIMIT_WARNING_SECS: u64 = 5;

/// 单次录音硬顶默认 3600 秒（spec §0.1 / §8.1，防忘关失控）。
pub const HARD_DURATION_LIMIT_SECS: u64 = 3600;

/// 管线五态（与 `assets/design/voice-icon/SPEC.md` 严格一一对应）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PipelinePhase {
    #[default]
    Idle,
    Listening,
    Processing,
    Done,
    Error,
}

/// 悬浮窗文本区语义状态：显式区分「预览中」「已定稿待上屏」「已上屏完成」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewDisplayMode {
    #[default]
    Empty,
    /// 流式增量预览（partial），仅展示于悬浮窗、绝不上屏。
    StreamingPreview,
    /// 段末已定稿并留在应用内待上屏队列（等待上屏消费或上屏失败待重试）。
    FinalizedPending,
    /// 已完成纠错润色并成功上屏至目标应用（已上屏不回改，D4）。
    InjectedDone,
}

/// 听写管线配置（V2 以内置常量为主，V4 接入设置页）。
#[derive(Clone, Debug, PartialEq)]
pub struct PipelineConfig {
    pub lang: String,
    pub beam: usize,
    /// 默认 `true`：V1 实测 `low_cpu=true` 使中文长句流式 RTF 降至 0.119（优于 §13 Tier 1 ≤0.30）。
    pub low_cpu: bool,
    pub soft_limit_ms: u64,
    pub warning_window_ms: u64,
    pub hard_limit_ms: u64,
    pub auto_continue_on_soft_limit: bool,
    pub vad: VadConfig,
    /// 是否对开录初期静音做预卷门控（默认 `false` 保最低首字延迟；开启时先缓冲预卷，起音后连同预卷整段喂入）。
    pub gate_initial_silence: bool,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            lang: "zh-Hans".to_owned(),
            beam: DEFAULT_PIPELINE_BEAM,
            low_cpu: true,
            soft_limit_ms: SOFT_DURATION_LIMIT_SECS * 1000,
            warning_window_ms: SOFT_LIMIT_WARNING_SECS * 1000,
            hard_limit_ms: HARD_DURATION_LIMIT_SECS * 1000,
            auto_continue_on_soft_limit: true,
            vad: VadConfig::default(),
            gate_initial_silence: false,
        }
    }
}

/// 管线错误类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PipelineError {
    NoActiveModel,
    SessionCreateFailed(String),
    AudioFailed(String),
}

impl fmt::Display for PipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoActiveModel => {
                write!(
                    f,
                    "尚未加载可用识别模型，请先在「识别与模型」页放置模型包。"
                )
            }
            Self::SessionCreateFailed(msg) => write!(f, "创建识别会话失败：{msg}"),
            Self::AudioFailed(msg) => write!(f, "{msg}"),
        }
    }
}

impl Error for PipelineError {}

/// 单帧步进结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    Running,
    RolledOver { new_segment_index: u32 },
    Stopped,
}

/// 面向 UI 与诊断的不可变状态快照。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PipelineSnapshot {
    pub phase: PipelinePhase,
    pub display_mode: PreviewDisplayMode,
    /// 句内实时流式预览（partial，不上屏）。
    pub preview_text: String,
    /// 最近一条已定稿文本（留在待上屏队列中）。
    pub latest_committed_text: String,
    /// 当前待上屏队列全部已定稿文本拼接。
    pub all_committed_text: String,
    pub pending_queue_len: usize,
    pub audio_level: f32,
    pub segment_elapsed_ms: u64,
    pub total_elapsed_ms: u64,
    pub soft_limit_ms: u64,
    pub remaining_ms: u64,
    pub countdown_warning: bool,
    pub segment_index: u32,
    pub rollover_flash: bool,
    pub partial_updates: u64,
    pub first_partial_wall_ms: Option<f64>,
    pub first_partial_audio_ms: Option<f64>,
    pub error_message: Option<String>,
    /// 最近成功上屏的定稿文本（纠错润色后）。
    pub last_injected_text: String,
    /// 累计成功上屏句数。
    pub injected_count: usize,
    /// 最近一次上屏失败原因（非空时悬浮窗呈错误态并提供重试）。
    pub last_injection_error: Option<String>,
    /// 最近一条审计四文本记录（原始定稿、纠错后、润色后、实际送入上屏）。
    pub latest_audit: Option<AuditRecord>,
    /// 当前会话实际送入 TinyASR 的解码偏置短语数（严格 ≤32）。
    pub active_bias_phrase_count: usize,
    /// 当前热键监听状态摘要（改键热重载后自动刷新）。
    pub hotkey_status: String,
    /// 热键底层 Tap / RunLoop / 禁用重试 / 原始按键事件诊断快照（不含录音与转写）。
    pub hotkey_diagnostics: HotkeyDiagnostics,
    /// 最近一次触发状态机迁移及原因（供诊断面板与日志自查）。
    pub last_sm_transition: String,
    /// 最近一次应用内合成 Fn 链路自测结果。
    pub last_self_test: Option<SyntheticFnTestReport>,
    /// 是否正在执行首次启动/手动键盘事件探测。
    pub probe_active: bool,
    /// 键盘探测剩余毫秒数。
    pub probe_remaining_ms: u64,
    /// 最近一次键盘事件探测结论。
    pub probe_verdict: Option<ProbeVerdict>,
    /// 录音缓存写入代数（每次落盘后自增，供 UI 刷新占用统计）。
    pub cache_generation: u64,
    /// 审计历史变更代数（每次新增/删除/清空后自增，供 UI 刷新列表）。
    pub audit_generation: u64,
    /// 最近一次录音缓存落盘错误（若非空供缓存页提示）。
    pub last_cache_error: Option<String>,
    /// 开始聆听时捕获的目标进程与聚焦编辑区摘要（供设置页诊断留痕）。
    pub captured_target_summary: String,
    /// 当前会话已流式写入目标框的在途区间文本。
    pub streaming_inserted_text: String,
    /// 本次会话已执行的区间内差量修订次数。
    pub streaming_revision_count: u64,
    /// 本次会话因流式修订被退格并重打的字符总数（P5 指标，长句应远小于句长）。
    pub streaming_retyped_chars: usize,
    /// 最近一次从按键事件到达至进入聆听态（音频流+会话就绪）的耗时（ms，P5 速度指标）。
    pub hotkey_to_listening_ms: Option<f64>,
    /// 中途切窗 / 移动光标 / 手动编辑导致安全停手时的提示。
    pub stream_guard_notice: Option<String>,
}

/// 纯同步确定性听写协调器：可直接用真实 `TinyAsrModel` 或测试 Mock 模型驱动，无需线程或真等 120 秒。
pub struct DictationCoordinator<'m> {
    cfg: PipelineConfig,
    model: Option<&'m dyn AsrModel>,
    post_processor: Option<Arc<PostProcessor>>,
    cached_bias: Option<BiasSelection>,
    session: Option<Box<dyn AsrSession + 'm>>,
    vad: EndpointDetector,
    ring: AudioRingBuffer,
    queue: PendingCommitQueue,
    phase: PipelinePhase,
    preview_text: String,
    has_open_partial: bool,
    segment_index: u32,
    segment_samples: u64,
    total_samples: u64,
    started_at_ms: u64,
    partial_updates: u64,
    first_partial_wall_ms: Option<f64>,
    first_partial_audio_ms: Option<f64>,
    rollover_flash_frames: u32,
    gated_waiting_onset: bool,
    active_bias_phrase_count: usize,
    error_message: Option<String>,
}

impl<'m> DictationCoordinator<'m> {
    pub fn new(model: Option<&'m dyn AsrModel>, cfg: PipelineConfig) -> Self {
        let vad = EndpointDetector::new(cfg.vad);
        Self {
            cfg,
            model,
            post_processor: None,
            cached_bias: None,
            session: None,
            vad,
            ring: AudioRingBuffer::default_10s(),
            queue: PendingCommitQueue::new(),
            phase: PipelinePhase::Idle,
            preview_text: String::new(),
            has_open_partial: false,
            segment_index: 0,
            segment_samples: 0,
            total_samples: 0,
            started_at_ms: 0,
            partial_updates: 0,
            first_partial_wall_ms: None,
            first_partial_audio_ms: None,
            rollover_flash_frames: 0,
            gated_waiting_onset: false,
            active_bias_phrase_count: 0,
            error_message: None,
        }
    }

    /// 挂载 V3 法律词表偏置与后处理引擎（预先缓存 ≤32 偏置短语，避免每次按键重扫词表）。
    pub fn with_post_processor(mut self, processor: Arc<PostProcessor>) -> Self {
        self.cached_bias = Some(processor.select_bias_phrases());
        self.post_processor = Some(processor);
        self
    }

    /// 挂载已预热的后处理器与预选 32 偏置短语缓存（零按键热路径开销，P5）。
    pub fn with_prewarmed_post_processor(
        mut self,
        processor: Arc<PostProcessor>,
        cached_bias: BiasSelection,
    ) -> Self {
        self.cached_bias = Some(cached_bias);
        self.post_processor = Some(processor);
        self
    }

    pub fn config(&self) -> &PipelineConfig {
        &self.cfg
    }

    pub fn phase(&self) -> PipelinePhase {
        self.phase
    }

    pub fn queue(&self) -> &PendingCommitQueue {
        &self.queue
    }

    pub fn queue_mut(&mut self) -> &mut PendingCommitQueue {
        &mut self.queue
    }

    pub fn ring_buffer(&self) -> &AudioRingBuffer {
        &self.ring
    }

    pub fn snapshot(&self) -> PipelineSnapshot {
        let segment_elapsed_ms = samples_to_ms(self.segment_samples);
        let total_elapsed_ms = samples_to_ms(self.total_samples);
        let remaining_ms = self.cfg.soft_limit_ms.saturating_sub(segment_elapsed_ms);
        let countdown_warning = self.phase == PipelinePhase::Listening
            && remaining_ms <= self.cfg.warning_window_ms
            && self.cfg.soft_limit_ms > 0;

        let display_mode = if !self.preview_text.is_empty() {
            PreviewDisplayMode::StreamingPreview
        } else if !self.queue.is_empty() {
            PreviewDisplayMode::FinalizedPending
        } else {
            PreviewDisplayMode::Empty
        };

        PipelineSnapshot {
            phase: self.phase,
            display_mode,
            preview_text: self.preview_text.clone(),
            latest_committed_text: self
                .queue
                .peek_latest()
                .map(|u| u.text.clone())
                .unwrap_or_default(),
            all_committed_text: self.queue.combined_text(),
            pending_queue_len: self.queue.len(),
            audio_level: if self.phase == PipelinePhase::Listening {
                self.vad.smoothed_level()
            } else {
                0.0
            },
            segment_elapsed_ms,
            total_elapsed_ms,
            soft_limit_ms: self.cfg.soft_limit_ms,
            remaining_ms,
            countdown_warning,
            segment_index: self.segment_index,
            rollover_flash: self.rollover_flash_frames > 0,
            partial_updates: self.partial_updates,
            first_partial_wall_ms: self.first_partial_wall_ms,
            first_partial_audio_ms: self.first_partial_audio_ms,
            error_message: self.error_message.clone(),
            last_injected_text: String::new(),
            injected_count: 0,
            last_injection_error: None,
            latest_audit: None,
            active_bias_phrase_count: self.active_bias_phrase_count,
            hotkey_status: String::new(),
            hotkey_diagnostics: HotkeyDiagnostics::default(),
            last_sm_transition: String::new(),
            last_self_test: None,
            probe_active: false,
            probe_remaining_ms: 0,
            probe_verdict: None,
            cache_generation: 0,
            audit_generation: 0,
            last_cache_error: None,
            captured_target_summary: String::new(),
            streaming_inserted_text: String::new(),
            streaming_revision_count: 0,
            streaming_retyped_chars: 0,
            hotkey_to_listening_ms: None,
            stream_guard_notice: None,
        }
    }

    /// 开始一次新的听写会话。若无可用模型，明确进入 `Error` 状态并返回可读错误。
    pub fn start_listening(&mut self, now_ms: u64) -> Result<(), PipelineError> {
        self.error_message = None;
        self.preview_text.clear();
        self.has_open_partial = false;
        self.vad.reset();
        self.segment_samples = 0;
        self.total_samples = 0;
        self.segment_index = 1;
        self.started_at_ms = now_ms;
        self.partial_updates = 0;
        self.first_partial_wall_ms = None;
        self.first_partial_audio_ms = None;
        self.rollover_flash_frames = 0;
        self.gated_waiting_onset = self.cfg.gate_initial_silence;

        match self.open_session() {
            Ok(session) => {
                self.session = Some(session);
                self.phase = PipelinePhase::Listening;
                Ok(())
            }
            Err(err) => {
                self.session = None;
                self.phase = PipelinePhase::Error;
                self.error_message = Some(err.to_string());
                Err(err)
            }
        }
    }

    /// 喂入一帧音频（16 kHz mono f32），驱动 VAD、流式 partial、双通道端点与 120 秒软上限续段。
    pub fn push_frame(&mut self, frame: &AudioFrame, now_ms: u64) -> StepOutcome {
        if self.phase != PipelinePhase::Listening {
            return StepOutcome::Stopped;
        }
        if self.rollover_flash_frames > 0 {
            self.rollover_flash_frames -= 1;
        }

        self.ring.push_slice(&frame.samples);
        let vad_step = self.vad.push_frame(frame);

        let frame_len = frame.samples.len() as u64;
        self.segment_samples += frame_len;
        self.total_samples += frame_len;

        // 决定送入 ASR 的样本：若启用起音预卷门控，静音期暂不解码，起音瞬间连同预卷整段送入，防止吞首音。
        let mut to_push: Option<Vec<f32>> = None;
        if self.gated_waiting_onset {
            if vad_step.speech_onset_just_triggered {
                self.gated_waiting_onset = false;
                let pre = self.vad.snapshot_pre_roll();
                to_push = Some(if pre.is_empty() {
                    frame.samples.clone()
                } else {
                    pre
                });
            }
        } else {
            to_push = Some(frame.samples.clone());
        }

        if let Some(samples) = to_push {
            let events = if let Some(sess) = self.session.as_mut() {
                sess.push(&samples)
            } else {
                Vec::new()
            };
            self.handle_asr_events(events, FinalizeReason::EngineCommit, now_ms);
        }

        // 1. 双通道端点判定（模型 EOU 通道 / 静音兜底通道）
        match vad_step.signal {
            EndpointSignal::Continue => {}
            EndpointSignal::FinalizeUtterance(reason) => {
                if self.has_open_partial {
                    // 句末有尚未定稿的预览词 -> 触发全上下文重解码并定稿，随即无缝续开会话保持聆听。
                    if let Err(err) = self.finalize_and_reopen(reason, now_ms, false) {
                        self.report_error(err.to_string());
                        return StepOutcome::Stopped;
                    }
                } else {
                    // 引擎已在内部完成句末 Commit，仅复位 VAD 静音计数防重复触发。
                    self.vad.on_utterance_committed();
                }
            }
            EndpointSignal::AutoStopSilence { .. } => {
                self.stop_listening(FinalizeReason::AutoStopSilence, now_ms);
                return StepOutcome::Stopped;
            }
        }

        // 2. 时长守卫：硬顶 3600 秒强停；软上限 120 秒自动续段（spec §0.1 / §8.1）。
        let total_ms = samples_to_ms(self.total_samples);
        if self.cfg.hard_limit_ms > 0 && total_ms >= self.cfg.hard_limit_ms {
            self.stop_listening(FinalizeReason::HardDurationLimit, now_ms);
            return StepOutcome::Stopped;
        }

        let seg_ms = samples_to_ms(self.segment_samples);
        if self.cfg.soft_limit_ms > 0 && seg_ms >= self.cfg.soft_limit_ms {
            let rollover_reason = FinalizeReason::SoftDurationRollover {
                segment_index: self.segment_index,
            };
            if self.cfg.auto_continue_on_soft_limit {
                if let Err(err) = self.finalize_and_reopen(rollover_reason, now_ms, true) {
                    self.report_error(err.to_string());
                    return StepOutcome::Stopped;
                }
                return StepOutcome::RolledOver {
                    new_segment_index: self.segment_index,
                };
            } else {
                self.stop_listening(rollover_reason, now_ms);
                return StepOutcome::Stopped;
            }
        }

        StepOutcome::Running
    }

    /// 停止录音并触发尾句全上下文重解码（`session.finish()`）与定稿入队。
    pub fn stop_listening(&mut self, reason: FinalizeReason, now_ms: u64) {
        if self.phase != PipelinePhase::Listening && self.phase != PipelinePhase::Processing {
            return;
        }
        self.phase = PipelinePhase::Processing;
        if let Some(mut sess) = self.session.take() {
            let events = sess.finish();
            self.handle_asr_events(events, reason, now_ms);
        }
        self.preview_text.clear();
        self.has_open_partial = false;
        self.vad.on_utterance_committed();
        self.phase = if self.queue.is_empty() {
            PipelinePhase::Idle
        } else {
            PipelinePhase::Done
        };
    }

    /// 取消当前未定稿句（Esc），保留已定稿进入待上屏队列的历史句（spec §2.3）。
    pub fn cancel_listening(&mut self) {
        self.session.take();
        self.preview_text.clear();
        self.has_open_partial = false;
        self.vad.reset();
        self.phase = PipelinePhase::Idle;
    }

    /// 外部错误（如麦克风权限被拒、无设备、设备中途拔出）安全收尾，不丢已定稿队列、不崩溃。
    pub fn report_error(&mut self, message: impl Into<String>) {
        self.session.take();
        self.preview_text.clear();
        self.has_open_partial = false;
        self.phase = PipelinePhase::Error;
        self.error_message = Some(message.into());
    }

    fn finalize_and_reopen(
        &mut self,
        reason: FinalizeReason,
        now_ms: u64,
        is_duration_rollover: bool,
    ) -> Result<(), PipelineError> {
        if let Some(mut old_sess) = self.session.take() {
            let events = old_sess.finish();
            self.handle_asr_events(events, reason, now_ms);
        }
        self.preview_text.clear();
        self.has_open_partial = false;
        self.vad.on_utterance_committed();

        if is_duration_rollover {
            self.segment_index += 1;
            self.segment_samples = 0;
            self.rollover_flash_frames = 120; // 约 1.5s 闪示「已续段」
        }

        let new_session = self.open_session()?;
        self.session = Some(new_session);
        self.phase = PipelinePhase::Listening;
        Ok(())
    }

    fn open_session(&mut self) -> Result<Box<dyn AsrSession + 'm>, PipelineError> {
        let model = self.model.ok_or(PipelineError::NoActiveModel)?;
        let langs = model.languages();
        let chosen_lang = if langs.iter().any(|l| l == &self.cfg.lang) {
            self.cfg.lang.as_str()
        } else if let Some(first) = langs.first() {
            first.as_str()
        } else {
            self.cfg.lang.as_str()
        };
        let opts = SessionOptions {
            beam: self.cfg.beam,
            low_cpu: self.cfg.low_cpu,
            ..SessionOptions::default()
        };
        let mut session = model
            .create_session(chosen_lang, opts)
            .map_err(|e| PipelineError::SessionCreateFailed(e.to_string()))?;

        // spec §6.4 + P5：使用预缓存的 ≤32 偏置短语直接注入会话，消除按键热路径词表排序开销。
        if let Some(bias) = self.cached_bias.as_ref() {
            if !bias.phrases.is_empty() && bias.score > 0.0 {
                let refs = bias.as_str_refs();
                session.set_context_phrases(&refs, bias.score);
                self.active_bias_phrase_count = refs.len();
            } else {
                self.active_bias_phrase_count = 0;
            }
        } else if let Some(processor) = &self.post_processor {
            let bias = processor.select_bias_phrases();
            if !bias.phrases.is_empty() && bias.score > 0.0 {
                let refs = bias.as_str_refs();
                session.set_context_phrases(&refs, bias.score);
                self.active_bias_phrase_count = refs.len();
            } else {
                self.active_bias_phrase_count = 0;
            }
        } else {
            self.active_bias_phrase_count = 0;
        }
        Ok(session)
    }

    fn handle_asr_events(
        &mut self,
        events: Vec<AsrEvent>,
        commit_reason: FinalizeReason,
        now_ms: u64,
    ) {
        for ev in events {
            match ev {
                AsrEvent::Partial { open, tail } => {
                    let combined: Vec<Word> = open.into_iter().chain(tail).collect();
                    let text = join_words(&combined);
                    if !text.trim().is_empty() {
                        self.record_first_word_if_needed(now_ms);
                        self.partial_updates += 1;
                        self.preview_text = text;
                        self.has_open_partial = true;
                    } else {
                        self.preview_text.clear();
                        self.has_open_partial = false;
                    }
                }
                AsrEvent::Commit(words) => {
                    let raw_text = join_words(&words);
                    if !raw_text.trim().is_empty() {
                        self.record_first_word_if_needed(now_ms);
                        if let Some(processor) = &self.post_processor {
                            let processed = processor.process(&raw_text);
                            self.queue.enqueue_processed(
                                self.segment_index.max(1),
                                processed.raw_commit,
                                processed.after_correction,
                                processed.after_polish,
                                processed.edits,
                                words,
                                commit_reason,
                                now_ms,
                            );
                        } else {
                            self.queue.enqueue(
                                self.segment_index.max(1),
                                raw_text,
                                words,
                                commit_reason,
                                now_ms,
                            );
                        }
                        self.vad.on_utterance_committed();
                    }
                    self.preview_text.clear();
                    self.has_open_partial = false;
                }
                AsrEvent::Eou { at, p } => {
                    self.vad.on_model_eou(at, p);
                }
                AsrEvent::Replace(_) => {
                    // spec §7.2：首版不回改已提交队列，截获 tinypar 整段重排事件防止重复入队。
                }
            }
        }
    }

    fn record_first_word_if_needed(&mut self, now_ms: u64) {
        if self.first_partial_wall_ms.is_none() {
            self.first_partial_wall_ms = Some(now_ms.saturating_sub(self.started_at_ms) as f64);
            self.first_partial_audio_ms = Some(samples_to_ms(self.total_samples) as f64);
        }
    }
}

fn samples_to_ms(samples: u64) -> u64 {
    samples * 1000 / u64::from(TARGET_SAMPLE_RATE)
}
