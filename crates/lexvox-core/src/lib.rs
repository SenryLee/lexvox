//! LexVox 实时听写核心管线（spec §3、§6、§7、§8、§11）。
//!
//! 职责边界：
//! - [`vad`]：语音活动能量判定、预卷缓冲（防吞首音）、尾音保持（防吞尾音）与双通道端点检测（模型 EOU + 1.6s 静音兜底）。
//! - [`queue`]：段末定稿待上屏队列（[`PendingCommitQueue`]），句内 partial 绝不入队，支持失败保留与 FIFO 重试。
//! - [`dispatch`]：串行上屏调度器（[`InjectionDispatcher`]），消费待上屏队列、产出审计四文本并守住已上屏不回改（D4）。
//! - [`pipeline`]：纯同步确定性协调器（[`DictationCoordinator`]），含 32 短语解码偏置接入、定稿纠错润色、120 秒软上限自动续段与错误态管理。
//! - [`runtime`]：多线程管线运行时（[`PipelineRuntime`]），衔接热键状态机、音频源、`ModelSlot`、后处理、上屏调度与 egui 悬浮窗快照。

pub mod dispatch;
pub mod pipeline;
pub mod queue;
pub mod runtime;
pub mod vad;

pub use dispatch::{
    DrainSummary, InjectionDispatcher, compute_stable_partial_prefix, run_transcription_hook,
};
pub use pipeline::{
    DictationCoordinator, HARD_DURATION_LIMIT_SECS, PipelineConfig, PipelineError, PipelinePhase,
    PipelineSnapshot, PreviewDisplayMode, SOFT_DURATION_LIMIT_SECS, SOFT_LIMIT_WARNING_SECS,
    StepOutcome,
};
pub use queue::{FinalizeReason, PendingCommitQueue, PendingUtterance};
pub use runtime::{
    AudioSourceFactory, PipelineCommand, PipelineHandle, PipelineRuntime, RuntimeServices,
    compute_idle_wait_ms,
};
pub use vad::{
    AUTO_STOP_SILENCE_MS, EOU_CONFIDENCE_THRESHOLD, EndpointDetector, EndpointSignal, PRE_ROLL_MS,
    SILENCE_ENDPOINT_MS, SPEECH_ONSET_MS, SPEECH_RMS_THRESHOLD, TAIL_HANGOVER_MS, VadConfig,
    VadStep,
};
