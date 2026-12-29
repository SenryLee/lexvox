use lexvox_asr::Word;
use std::collections::VecDeque;

/// 句段定稿原因（同时用于队列元数据与调试追踪）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FinalizeReason {
    /// 模型 EOU 头判定句末（通道一）。
    ModelEou { at: f32, p: f32 },
    /// 静音时长达阈值触发兜底定稿（通道二，zh 包主力路径）。
    SilenceFallback { silence_ms: u64 },
    /// ASR 引擎流式内部触发句末 Commit（如内部停顿或标点 SURE 冻结）。
    EngineCommit,
    /// 单次录音达到 120 秒软上限，切段定稿并续开新会话（spec §8.1）。
    SoftDurationRollover { segment_index: u32 },
    /// 达到 3600 秒硬顶自动定稿停录。
    HardDurationLimit,
    /// 开启无声自动停时连续静音超时停录。
    AutoStopSilence,
    /// 用户主动停止（松开按键 / 再次点按）。
    ManualStop,
    /// 文件/合成音频源到达自然尾端。
    AudioEof,
}

impl FinalizeReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::ModelEou { .. } => "模型 EOU 句末",
            Self::SilenceFallback { .. } => "静音兜底成句",
            Self::EngineCommit => "引擎句末定稿",
            Self::SoftDurationRollover { .. } => "120 秒续段定稿",
            Self::HardDurationLimit => "硬顶时长停录",
            Self::AutoStopSilence => "无声自动停录",
            Self::ManualStop => "手动停录定稿",
            Self::AudioEof => "音频尾端定稿",
        }
    }
}

/// 一条已定稿、等待 V3 上屏模块消费的文本条目。
///
/// 强约束（spec §0.2 / §3.1 / §7.1）：
/// - 句内 `Partial` 绝不进入本队列，仅显示在悬浮窗预览区；
/// - 只有经句末或 `finish()` 定稿的 `Commit` 文本才会进入本队列。
#[derive(Clone, Debug, PartialEq)]
pub struct PendingUtterance {
    pub id: u64,
    pub segment_index: u32,
    pub text: String,
    pub words: Vec<Word>,
    pub reason: FinalizeReason,
    pub committed_at_ms: u64,
}

/// 应用内待上屏 FIFO 队列（为 V3 合成键入/粘贴上屏预留的稳定结构）。
#[derive(Clone, Debug, Default)]
pub struct PendingCommitQueue {
    next_id: u64,
    items: VecDeque<PendingUtterance>,
}

impl PendingCommitQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// 入队一条定稿文本；空白文本自动忽略，返回入队后的条目引用。
    pub fn enqueue(
        &mut self,
        segment_index: u32,
        text: String,
        words: Vec<Word>,
        reason: FinalizeReason,
        committed_at_ms: u64,
    ) -> Option<&PendingUtterance> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.next_id += 1;
        let item = PendingUtterance {
            id: self.next_id,
            segment_index,
            text: trimmed.to_owned(),
            words,
            reason,
            committed_at_ms,
        };
        self.items.push_back(item);
        self.items.back()
    }

    /// V3 上屏线程按 FIFO 顺序弹出下一条待上屏定稿句。
    pub fn pop_next(&mut self) -> Option<PendingUtterance> {
        self.items.pop_front()
    }

    pub fn peek_latest(&self) -> Option<&PendingUtterance> {
        self.items.back()
    }

    pub fn iter(&self) -> impl Iterator<Item = &PendingUtterance> {
        self.items.iter()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// 拼接队列内全部已定稿文本（用于展示与无丢字/无重复断言）。
    pub fn combined_text(&self) -> String {
        let mut out = String::new();
        for item in &self.items {
            if !out.is_empty() && needs_ascii_space(&out, &item.text) {
                out.push(' ');
            }
            out.push_str(&item.text);
        }
        out
    }
}

fn needs_ascii_space(prev: &str, next: &str) -> bool {
    let last_ascii = prev
        .chars()
        .last()
        .is_some_and(|c| c.is_ascii_alphanumeric());
    let first_ascii = next
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric());
    last_ascii && first_ascii
}
