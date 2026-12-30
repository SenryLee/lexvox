use crate::queue::FinalizeReason;
use lexvox_audio::{AudioFrame, TARGET_SAMPLE_RATE};
use std::collections::VecDeque;

/// 语音活动 RMS 能量阈值（约 -38.4 dBFS）。
/// 取值依据：高于常规笔记本内置麦克风静室底噪（约 -50 dBFS / RMS ~0.003），低于轻声口述（约 -30 dBFS / RMS ~0.03）；
/// V2 作为内置常量，V4 接入设置页高级微调。
pub const SPEECH_RMS_THRESHOLD: f32 = 0.012;

/// 连续发声确认时长（ms）：100 ms（8 帧 × 12.5 ms）。
/// 取值依据：过滤键盘敲击、鼠标点击等瞬态脉冲，避免无声期误触发发声状态。
pub const SPEECH_ONSET_MS: u64 = 100;

/// 预卷缓冲时长（ms）：240 ms（约 19 帧 × 12.5 ms = 3,840 样本）。
/// 取值依据：汉语清塞音/摩擦音（p/t/k/f/s/x）起音能量常低于能量阈值 100–200 ms，预卷 240 ms 可完整保住首音。
pub const PRE_ROLL_MS: u64 = 240;

/// 尾音保持（hangover）时长（ms）：320 ms。
/// 取值依据：对齐 TinyASR 内部停顿判定窗口 `PAUSE = 8 × 40 ms = 320 ms`，防止字间短停顿或轻声尾音被提前切入静音计时。
pub const TAIL_HANGOVER_MS: u64 = 320;

/// 模型 EOU（End-Of-Utterance）通道判定阈值。
/// 取值依据：对齐 TinyASR `session.rs` 中 `p > 0.5` 的句末置信度判定口径。
pub const EOU_CONFIDENCE_THRESHOLD: f32 = 0.5;

/// 静音兜底成句时长（ms）：1600 ms（1.6 秒）。
/// 取值依据：对齐 `docs/spec.md` §3.2 与 TinyASR 无 `eou_head` 时的 `40 × 40 ms = 1.6 s` 兜底窗口；
/// V1 基准实证 `zh.tzf` 不含 `eou_head.*`，故本通道为中文包句末定稿的主力触发器（V4 接设置页可调）。
pub const SILENCE_ENDPOINT_MS: u64 = 1600;

/// 可选无声自动停录时长（ms）：10,000 ms（10 秒，spec §0.1 / §8.4 默认关闭）。
pub const AUTO_STOP_SILENCE_MS: u64 = 10_000;

/// VAD 与双通道端点判定配置（默认全部取上述文档化常量，测试可注入小阈值加速验证）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VadConfig {
    pub speech_rms_threshold: f32,
    pub speech_onset_ms: u64,
    pub pre_roll_ms: u64,
    pub tail_hangover_ms: u64,
    pub eou_confidence_threshold: f32,
    pub silence_endpoint_ms: u64,
    pub auto_stop_on_silence: bool,
    pub auto_stop_silence_ms: u64,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            speech_rms_threshold: SPEECH_RMS_THRESHOLD,
            speech_onset_ms: SPEECH_ONSET_MS,
            pre_roll_ms: PRE_ROLL_MS,
            tail_hangover_ms: TAIL_HANGOVER_MS,
            eou_confidence_threshold: EOU_CONFIDENCE_THRESHOLD,
            silence_endpoint_ms: SILENCE_ENDPOINT_MS,
            auto_stop_on_silence: false,
            auto_stop_silence_ms: AUTO_STOP_SILENCE_MS,
        }
    }
}

/// 端点检测输出信号。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EndpointSignal {
    Continue,
    /// 句末到达（模型 EOU 通道或静音兜底通道触发），应执行全上下文重解码并定稿当前句。
    FinalizeUtterance(FinalizeReason),
    /// 启用「无声自动停」时连续静音达阈值，自动结束录音。
    AutoStopSilence {
        silence_ms: u64,
    },
}

/// 单帧 VAD 步进结果。
#[derive(Clone, Debug, PartialEq)]
pub struct VadStep {
    pub speech_active: bool,
    pub speech_onset_just_triggered: bool,
    pub consecutive_silence_ms: u64,
    /// 平滑电平（0.0..=1.0），用于调制悬浮窗声波柱高（静音收敛为 0）。
    pub smoothed_level: f32,
    pub signal: EndpointSignal,
}

/// 双通道端点检测器（模型 EOU + 能量 VAD 静音兜底）与预卷/尾音保护。
#[derive(Clone, Debug)]
pub struct EndpointDetector {
    cfg: VadConfig,
    pre_roll_samples: VecDeque<f32>,
    pre_roll_cap: usize,
    speech_active: bool,
    has_spoken: bool,
    onset_accum_ms: f64,
    hangover_remaining_ms: f64,
    consecutive_silence_ms: f64,
    total_silence_since_start_ms: f64,
    smoothed_level: f32,
    pending_eou: Option<(f32, f32)>,
}

impl EndpointDetector {
    pub fn new(cfg: VadConfig) -> Self {
        let pre_roll_cap = (TARGET_SAMPLE_RATE as u64 * cfg.pre_roll_ms / 1000) as usize;
        Self {
            cfg,
            pre_roll_samples: VecDeque::with_capacity(pre_roll_cap.max(1)),
            pre_roll_cap: pre_roll_cap.max(1),
            speech_active: false,
            has_spoken: false,
            onset_accum_ms: 0.0,
            hangover_remaining_ms: 0.0,
            consecutive_silence_ms: 0.0,
            total_silence_since_start_ms: 0.0,
            smoothed_level: 0.0,
            pending_eou: None,
        }
    }

    pub fn config(&self) -> VadConfig {
        self.cfg
    }

    pub fn reset(&mut self) {
        self.pre_roll_samples.clear();
        self.speech_active = false;
        self.has_spoken = false;
        self.onset_accum_ms = 0.0;
        self.hangover_remaining_ms = 0.0;
        self.consecutive_silence_ms = 0.0;
        self.total_silence_since_start_ms = 0.0;
        self.smoothed_level = 0.0;
        self.pending_eou = None;
    }

    /// 通道一：接收模型输出的 `AsrEvent::Eou { at, p }`（适用于含 `eou_head` 的语种包）。
    pub fn on_model_eou(&mut self, at: f32, p: f32) {
        if p >= self.cfg.eou_confidence_threshold {
            self.pending_eou = Some((at, p));
        }
    }

    /// 当前句已由引擎或管线定稿提交，复位句内发声/静音状态，防止重复触发同一段静音。
    pub fn on_utterance_committed(&mut self) {
        self.has_spoken = false;
        self.consecutive_silence_ms = 0.0;
        self.pending_eou = None;
    }

    pub fn has_spoken(&self) -> bool {
        self.has_spoken
    }

    pub fn smoothed_level(&self) -> f32 {
        self.smoothed_level
    }

    /// 取出当前预卷缓冲内容（按时间顺序），用于在门控起音或续段重开时补回首音。
    pub fn snapshot_pre_roll(&self) -> Vec<f32> {
        self.pre_roll_samples.iter().copied().collect()
    }

    /// 喂入一帧标准化 16 kHz 单声道音频，更新预卷、能量 VAD、尾音保持与双通道端点信号。
    pub fn push_frame(&mut self, frame: &AudioFrame) -> VadStep {
        let frame_ms = frame.duration_ms();

        // 更新预卷环形缓冲
        for &s in &frame.samples {
            if self.pre_roll_samples.len() >= self.pre_roll_cap {
                self.pre_roll_samples.pop_front();
            }
            self.pre_roll_samples.push_back(s);
        }

        // 平滑电平（供悬浮窗声波动画调制：上升快、回落平滑，静音收敛到 0）
        let norm = ((frame.rms - 0.004) / 0.14).clamp(0.0, 1.0);
        let alpha = if norm > self.smoothed_level {
            0.45
        } else {
            0.22
        };
        self.smoothed_level = self.smoothed_level + alpha * (norm - self.smoothed_level);
        if self.smoothed_level < 0.01 {
            self.smoothed_level = 0.0;
        }

        let mut onset_triggered = false;
        let is_voiced = frame.rms >= self.cfg.speech_rms_threshold;

        if is_voiced {
            self.consecutive_silence_ms = 0.0;
            self.total_silence_since_start_ms = 0.0;
            self.hangover_remaining_ms = self.cfg.tail_hangover_ms as f64;
            if !self.speech_active {
                self.onset_accum_ms += frame_ms;
                if self.onset_accum_ms >= self.cfg.speech_onset_ms as f64 {
                    self.speech_active = true;
                    self.has_spoken = true;
                    onset_triggered = true;
                }
            } else {
                self.has_spoken = true;
            }
        } else {
            self.onset_accum_ms = 0.0;
            if self.hangover_remaining_ms > 0.0 {
                // 尾音保持窗内维持 speech_active，避免把字间短停顿误判成静音、吞掉尾音。
                self.hangover_remaining_ms = (self.hangover_remaining_ms - frame_ms).max(0.0);
            } else {
                self.speech_active = false;
                self.total_silence_since_start_ms += frame_ms;
                if self.has_spoken {
                    self.consecutive_silence_ms += frame_ms;
                }
            }
        }

        let silence_u64 = self.consecutive_silence_ms.round() as u64;
        let signal = if let Some((at, p)) = self.pending_eou.take() {
            EndpointSignal::FinalizeUtterance(FinalizeReason::ModelEou { at, p })
        } else if self.has_spoken && silence_u64 >= self.cfg.silence_endpoint_ms {
            EndpointSignal::FinalizeUtterance(FinalizeReason::SilenceFallback {
                silence_ms: silence_u64,
            })
        } else if self.cfg.auto_stop_on_silence
            && (self.total_silence_since_start_ms.round() as u64) >= self.cfg.auto_stop_silence_ms
        {
            EndpointSignal::AutoStopSilence {
                silence_ms: self.total_silence_since_start_ms.round() as u64,
            }
        } else {
            EndpointSignal::Continue
        };

        VadStep {
            speech_active: self.speech_active,
            speech_onset_just_triggered: onset_triggered,
            consecutive_silence_ms: silence_u64,
            smoothed_level: self.smoothed_level,
            signal,
        }
    }
}
