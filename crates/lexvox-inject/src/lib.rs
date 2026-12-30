//! LexVox 双平台上屏引擎（spec §11 + 2026-12-30 流式直入输入框与光标跟随形态变更）。
//!
//! - 默认模式（[`InjectionMode::Keystroke`]）：流式增量直入当前聚焦输入框（macOS `CGEventPost` Unicode +
//!   安全区间内 Backspace 差量修订 / Windows `SendInput(KEYEVENTF_UNICODE)` + `VK_BACK`）；
//! - 备选模式（[`InjectionMode::ClipboardPaste`]）：保存原剪贴板 → 写入文本 → 合成 Cmd+V / Ctrl+V → 恢复原剪贴板；
//! - 区间修订护栏（[`SessionSpanTracker`]）：仅在本会话已插入区间内做差量删除加重打，数学上绝不删除区间外字符；
//!   一旦检测到用户切换应用、移动光标或手动编辑，立即安全收尾停止注入防止串扰；
//! - 权限与安全护栏：macOS 检测辅助功能权限（`AXIsProcessTrusted`）、密码框安全输入（`IsSecureEventInputEnabled`
//!   及 `AXSecureTextField`）与已知终端类应用，缺权限或遇不可注入目标绝不静默成功。

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

pub use lexvox_store::{InjectionConfig, InjectionMode};

use std::{
    error::Error,
    fmt,
    sync::{Arc, Mutex},
};

/// 光标坐标来源（P3 要求在诊断中明确标注来源：精确 AX 光标、Web 文本标记、控件框或鼠标回退）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaretSource {
    #[default]
    AxBoundsForRange,
    AxTextMarkerBounds,
    AxElementBounds,
    MouseCursor,
}

impl CaretSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::AxBoundsForRange => "AXBoundsForRange（精确光标）",
            Self::AxTextMarkerBounds => "AXBoundsForTextMarkerRange（Web/富文本光标）",
            Self::AxElementBounds => "AXElementBounds（输入框边界）",
            Self::MouseCursor => "MouseCursor（鼠标回退）",
        }
    }
}

/// 屏幕坐标系下的光标/编辑区矩形（逻辑点，左上角为原点，与 egui `OuterPosition` 一致）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CaretRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub source: CaretSource,
}

/// 开始聆听或轮询光标时捕获的目标应用与编辑区快照（供防串扰校验、光标跟随与诊断留痕）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TargetAppInfo {
    pub pid: i32,
    pub app_name: String,
    pub bundle_id: String,
    pub element_role: String,
    pub is_secure_field: bool,
    pub is_terminal: bool,
    /// 当前焦点文本框的 UTF-16 选区 `(location, length)`（由平台无障碍接口提供）。
    pub selected_range: Option<(usize, usize)>,
    /// 当前光标（或退化为聚焦输入框）在屏幕上的位置矩形。
    pub caret_rect: Option<CaretRect>,
}

impl TargetAppInfo {
    pub fn short_summary(&self) -> String {
        let app = if self.app_name.is_empty() {
            "未知应用"
        } else {
            self.app_name.as_str()
        };
        let role = if self.element_role.is_empty() {
            "未知控件"
        } else {
            self.element_role.as_str()
        };
        let range = match self.selected_range {
            Some((loc, len)) => format!("caret={loc}+{len}"),
            None => "caret=unknown".to_owned(),
        };
        let rect = match self.caret_rect {
            Some(r) => format!(
                "pos=({:.0},{:.0} {:.0}x{:.0}, src={})",
                r.x,
                r.y,
                r.width,
                r.height,
                r.source.label()
            ),
            None => "pos=unknown".to_owned(),
        };
        format!(
            "{app} (pid={}, bundle={}, role={role}, {range}, {rect}, secure={}, terminal={})",
            self.pid, self.bundle_id, self.is_secure_field, self.is_terminal
        )
    }
}

/// 区间内最小差量修订操作：先删 `delete_chars` 个字符，再在光标处键入 `insert_text`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamingDiff {
    pub delete_chars: usize,
    pub insert_text: String,
}

impl StreamingDiff {
    pub fn is_noop(&self) -> bool {
        self.delete_chars == 0 && self.insert_text.is_empty()
    }
}

/// 计算当前会话已插入文本 `current_inserted` 到新文本 `next_text` 的最小差量修订。
///
/// **硬不变量**：`delete_chars <= current_inserted.chars().count()`，绝不可能删除本会话区间外的任何字符。
pub fn compute_in_span_diff(current_inserted: &str, next_text: &str) -> StreamingDiff {
    let cur_chars: Vec<char> = current_inserted.chars().collect();
    let next_chars: Vec<char> = next_text.chars().collect();
    let lcp = cur_chars
        .iter()
        .zip(next_chars.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let delete_chars = cur_chars.len().saturating_sub(lcp);
    let insert_text: String = next_chars[lcp..].iter().collect();
    debug_assert!(delete_chars <= cur_chars.len());
    StreamingDiff {
        delete_chars,
        insert_text,
    }
}

/// 追踪单次听写会话内「已插入文本区间」与防串扰守卫的状态机（纯逻辑、跨平台可单测）。
#[derive(Clone, Debug, Default)]
pub struct SessionSpanTracker {
    captured_target: Option<TargetAppInfo>,
    /// 本句开始插入时目标文本框的 UTF-16 光标起点（用于校验用户是否中途移动光标或手动键入）。
    anchor_utf16: Option<usize>,
    /// 本句当前已经插入到目标框中的精确文本（后续 partial 修订与定稿纠错只在此区间内做差量替换）。
    inserted_text: String,
    /// 本次听写累计已锁定的历史句子数（历史句子永不再被后续修订回删）。
    committed_spans: usize,
    /// 累计执行的区间修订次数（含退格修改）。
    revision_count: u64,
    /// 累计因修订而被退格并重打的字符数（P5 指标：长句中应远小于总句长）。
    retyped_chars: usize,
    /// 若中途发生切窗、移光标或手打导致安全收尾，记录具体原因并不再向任何目标发送事件。
    aborted_reason: Option<String>,
}

impl SessionSpanTracker {
    pub fn start_session(target: Option<TargetAppInfo>) -> Self {
        let anchor_utf16 = target
            .as_ref()
            .and_then(|t| t.selected_range.map(|(loc, _len)| loc));
        Self {
            captured_target: target,
            anchor_utf16,
            inserted_text: String::new(),
            committed_spans: 0,
            revision_count: 0,
            retyped_chars: 0,
            aborted_reason: None,
        }
    }

    pub fn captured_target(&self) -> Option<&TargetAppInfo> {
        self.captured_target.as_ref()
    }

    pub fn inserted_text(&self) -> &str {
        &self.inserted_text
    }

    pub fn inserted_char_count(&self) -> usize {
        self.inserted_text.chars().count()
    }

    pub fn committed_spans(&self) -> usize {
        self.committed_spans
    }

    pub fn revision_count(&self) -> u64 {
        self.revision_count
    }

    pub fn retyped_chars(&self) -> usize {
        self.retyped_chars
    }

    pub fn aborted_reason(&self) -> Option<&str> {
        self.aborted_reason.as_deref()
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted_reason.is_some()
    }

    /// 计算当前预期光标 UTF-16 位置（`anchor + inserted_text.encode_utf16().count()`）。
    pub fn expected_caret_utf16(&self) -> Option<usize> {
        self.anchor_utf16
            .map(|start| start.saturating_add(self.inserted_text.encode_utf16().count()))
    }

    /// 在执行每一次流式增量写入或定稿原位替换前检查目标焦点与光标，防止切窗/移光标/手打串扰。
    ///
    /// 注意：macOS `CGEventPost` 为异步队列投递，目标应用主线程消化键盘事件可能有数毫秒延迟；
    /// 因此容忍当前光标处于本会话已写区间 `[anchor, expected]` 内的在途追赶态，仅在用户切窗、
    /// 选中非空文本、或将光标跳出本会话区间（`< anchor` 或 `> expected + 2`）时判定人工干预并安全停手。
    pub fn verify_live_target(&mut self, live: Option<&TargetAppInfo>) -> Result<(), String> {
        if let Some(reason) = &self.aborted_reason {
            return Err(reason.clone());
        }
        let Some(live) = live else {
            return Ok(());
        };
        if live.is_secure_field {
            let msg =
                "检测到焦点进入密码框或系统安全输入区，已安全停止注入并保留既有文本。".to_owned();
            self.aborted_reason = Some(msg.clone());
            return Err(msg);
        }
        if let Some(cap) = &self.captured_target {
            if cap.pid != 0 && live.pid != 0 && live.pid != cap.pid {
                let msg = format!(
                    "检测到中途切换目标应用（{} → {}），已安全收尾停止注入防止串扰。",
                    if cap.app_name.is_empty() {
                        "原应用"
                    } else {
                        &cap.app_name
                    },
                    if live.app_name.is_empty() {
                        "其他应用"
                    } else {
                        &live.app_name
                    }
                );
                self.aborted_reason = Some(msg.clone());
                return Err(msg);
            }
            if !self.inserted_text.is_empty()
                && let (Some(anchor), Some(expected), Some((loc, len))) = (
                    self.anchor_utf16,
                    self.expected_caret_utf16(),
                    live.selected_range,
                )
            {
                let moved_outside = len != 0 || loc < anchor || loc > expected.saturating_add(2);
                if moved_outside {
                    let msg = format!(
                        "检测到光标移动或手动编辑（本句区间 [{anchor}..={expected}]，当前 {loc}+{len}），已保留已输入文本并安全停止后续注入。"
                    );
                    self.aborted_reason = Some(msg.clone());
                    return Err(msg);
                }
            }
        }
        Ok(())
    }

    /// 规划一次区间内更新，返回严格受限在 `inserted_text` 长度内的差量操作。
    pub fn plan_update(&self, next_text: &str) -> StreamingDiff {
        compute_in_span_diff(&self.inserted_text, next_text)
    }

    /// 差量注入成功后同步更新本区间文本记录、重打字数统计与初始锚点（已有有效锚点不再被在途延迟覆盖）。
    pub fn record_applied_diff(
        &mut self,
        next_text: &str,
        diff: &StreamingDiff,
        live_after: Option<&TargetAppInfo>,
    ) {
        if self.inserted_text != next_text {
            self.revision_count += 1;
            if diff.delete_chars > 0 {
                self.retyped_chars = self
                    .retyped_chars
                    .saturating_add(diff.delete_chars)
                    .saturating_add(diff.insert_text.chars().count());
            }
            self.inserted_text = next_text.to_owned();
        }
        // 仅当起录时尚未拿到锚点时，才根据写后实际光标反推一次初始锚点，防止异步 HID 延迟倒灌破坏既有锚点。
        if self.anchor_utf16.is_none()
            && let Some(after) = live_after
            && let Some((loc, 0)) = after.selected_range
        {
            let utf16_len = self.inserted_text.encode_utf16().count();
            if loc >= utf16_len {
                self.anchor_utf16 = Some(loc - utf16_len);
            }
        }
    }

    pub fn record_applied(&mut self, next_text: &str, live_after: Option<&TargetAppInfo>) {
        let diff = compute_in_span_diff(&self.inserted_text, next_text);
        self.record_applied_diff(next_text, &diff, live_after);
    }

    /// 当前句已定稿并完成原位纠错后，推进区间起点以迎接同一录音中的下一句，永不回删已锁定句子。
    pub fn seal_current_span(&mut self, live_after: Option<&TargetAppInfo>) {
        if !self.inserted_text.is_empty() {
            self.committed_spans += 1;
        }
        let next_anchor = live_after
            .and_then(|t| t.selected_range.map(|(loc, _)| loc))
            .or_else(|| self.expected_caret_utf16());
        self.anchor_utf16 = next_anchor;
        self.inserted_text.clear();
    }
}

/// 平台上屏权限状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionStatus {
    Granted,
    Denied { guidance: String },
    Unknown,
}

impl PermissionStatus {
    pub fn is_granted(&self) -> bool {
        matches!(self, Self::Granted)
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Granted => "已授权（可合成键入上屏）".to_owned(),
            Self::Denied { guidance } => format!("未授权：{guidance}"),
            Self::Unknown => "未知".to_owned(),
        }
    }
}

/// 单次上屏成功结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InjectOutcome {
    pub mode_used: InjectionMode,
    pub char_count: usize,
}

/// 上屏失败原因（全路径明确返回，绝不静默失败或 panic）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InjectError {
    EmptyText,
    AccessibilityPermissionDenied {
        copied_to_clipboard: bool,
        guidance: String,
    },
    SecureInputActive {
        guidance: String,
    },
    TerminalTargetUnsupported {
        app_name: String,
        guidance: String,
    },
    TargetChanged {
        reason: String,
    },
    UipiBlocked {
        guidance: String,
    },
    ClipboardFailed(String),
    EventPostFailed(String),
}

impl fmt::Display for InjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyText => write!(f, "待上屏文本为空"),
            Self::AccessibilityPermissionDenied {
                copied_to_clipboard,
                guidance,
            } => {
                if *copied_to_clipboard {
                    write!(f, "缺少辅助功能权限（文本已暂存剪贴板并保留在队列）：{guidance}")
                } else {
                    write!(f, "缺少辅助功能权限，无法自动上屏：{guidance}")
                }
            }
            Self::SecureInputActive { guidance } => {
                write!(f, "检测到系统安全输入（密码框），已拒绝合成键入：{guidance}")
            }
            Self::TerminalTargetUnsupported { app_name, guidance } => {
                write!(f, "当前目标「{app_name}」为终端窗口，不适配流式直入修订：{guidance}")
            }
            Self::TargetChanged { reason } => write!(f, "{reason}"),
            Self::UipiBlocked { guidance } => {
                write!(f, "目标应用权限高于本程序（UIPI 拦截）：{guidance}")
            }
            Self::ClipboardFailed(msg) => write!(f, "剪贴板读写失败：{msg}"),
            Self::EventPostFailed(msg) => write!(f, "合成按键发送失败：{msg}"),
        }
    }
}

impl Error for InjectError {}

/// 触发当前平台的辅助功能授权官方提示路径并返回当前信任状态。
pub fn request_accessibility_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::request_accessibility_permission_with_prompt()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// 查询当前前台目标应用、聚焦控件角色与选区偏移（仅在开始聆听与上屏防串扰校验时按需读取，绝不后台轮询）。
pub fn query_frontmost_target() -> Option<TargetAppInfo> {
    #[cfg(target_os = "macos")]
    {
        macos::query_frontmost_target()
    }
    #[cfg(windows)]
    {
        windows::query_frontmost_target()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

/// 跨平台上屏注入抽象（便于核心管线与测试替换假注入器）。
pub trait TextInjector: Send + Sync {
    fn name(&self) -> &'static str;
    fn check_permission(&self) -> PermissionStatus;
    fn inject(&self, text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError>;

    /// 捕获当前前台应用与焦点编辑区信息（用于开始聆听锚定与防串扰）。
    fn capture_target(&self) -> Option<TargetAppInfo> {
        None
    }

    /// 在当前会话已插入区间内执行差量修订：先退格 `delete_chars` 个字符，再插入 `insert_text`。
    fn apply_streaming_diff(
        &self,
        delete_chars: usize,
        insert_text: &str,
        cfg: &InjectionConfig,
    ) -> Result<InjectOutcome, InjectError> {
        if delete_chars == 0 && insert_text.is_empty() {
            return Ok(InjectOutcome {
                mode_used: cfg.mode,
                char_count: 0,
            });
        }
        if delete_chars == 0 {
            return self.inject(insert_text, cfg);
        }
        Err(InjectError::EventPostFailed(
            "当前注入器未实现区间差量修订".to_owned(),
        ))
    }
}

/// 当前平台真实上屏注入器。
#[derive(Clone, Copy, Debug, Default)]
pub struct PlatformInjector;

impl PlatformInjector {
    pub fn new() -> Self {
        Self
    }
}

impl TextInjector for PlatformInjector {
    fn name(&self) -> &'static str {
        #[cfg(target_os = "macos")]
        {
            "macos-cgevent"
        }
        #[cfg(windows)]
        {
            "windows-sendinput"
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            "unsupported-platform"
        }
    }

    fn check_permission(&self) -> PermissionStatus {
        #[cfg(target_os = "macos")]
        {
            macos::check_permission()
        }
        #[cfg(windows)]
        {
            windows::check_permission()
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            PermissionStatus::Unknown
        }
    }

    fn capture_target(&self) -> Option<TargetAppInfo> {
        query_frontmost_target()
    }

    fn inject(&self, text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError> {
        if text.is_empty() {
            return Err(InjectError::EmptyText);
        }
        #[cfg(target_os = "macos")]
        {
            macos::inject_text(text, cfg)
        }
        #[cfg(windows)]
        {
            windows::inject_text(text, cfg)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = cfg;
            Err(InjectError::EventPostFailed(
                "当前操作系统暂未实现原生上屏注入".to_owned(),
            ))
        }
    }

    fn apply_streaming_diff(
        &self,
        delete_chars: usize,
        insert_text: &str,
        cfg: &InjectionConfig,
    ) -> Result<InjectOutcome, InjectError> {
        if delete_chars == 0 && insert_text.is_empty() {
            return Ok(InjectOutcome {
                mode_used: cfg.mode,
                char_count: 0,
            });
        }
        #[cfg(target_os = "macos")]
        {
            macos::apply_streaming_diff(delete_chars, insert_text, cfg)
        }
        #[cfg(windows)]
        {
            windows::apply_streaming_diff(delete_chars, insert_text, cfg)
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let _ = (delete_chars, insert_text, cfg);
            Err(InjectError::EventPostFailed(
                "当前操作系统暂未实现原生流式差量上屏".to_owned(),
            ))
        }
    }
}

/// 将单行文本按最多 `max_units` 个 UTF-16 码元切块，严格保证不拆断 UTF-16 代理对（emoji 等非 BMP 字符）。
pub fn split_utf16_chunks(line: &str, max_units: usize) -> Vec<Vec<u16>> {
    let limit = max_units.max(2);
    let mut chunks = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    let mut buf = [0u16; 2];

    for ch in line.chars() {
        let encoded = ch.encode_utf16(&mut buf);
        if current.len() + encoded.len() > limit && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        current.extend_from_slice(encoded);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// 测试用可控假注入器：支持整句注入、流式差量修订模拟（内置虚拟文本框与光标位置）、目标切窗与失败注入。
#[derive(Clone, Debug, Default)]
pub struct MockInjector {
    state: Arc<Mutex<MockState>>,
}

#[derive(Debug, Default)]
struct MockState {
    injected: Vec<(String, InjectionMode)>,
    diff_ops: Vec<(usize, String)>,
    /// 虚拟文档内容与光标偏移（按 char 索引），用于精确验证流式原位生长与修订绝不破坏前后文。
    doc_prefix: String,
    doc_inserted: String,
    doc_suffix: String,
    live_target: Option<TargetAppInfo>,
    next_error: Option<InjectError>,
    fail_remaining: usize,
    attempts: usize,
    permission: Option<PermissionStatus>,
}

impl MockInjector {
    pub fn new() -> Self {
        Self::default()
    }

    /// 构造带初始前后文的虚拟文档，光标置于 `prefix` 与 `suffix` 之间。
    pub fn with_virtual_document(prefix: &str, suffix: &str, target: TargetAppInfo) -> Self {
        let mock = Self::new();
        {
            let mut s = mock.state.lock().unwrap_or_else(|e| e.into_inner());
            s.doc_prefix = prefix.to_owned();
            s.doc_suffix = suffix.to_owned();
            let mut t = target;
            t.selected_range = Some((prefix.encode_utf16().count(), 0));
            s.live_target = Some(t);
        }
        mock
    }

    pub fn set_live_target(&self, target: Option<TargetAppInfo>) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.live_target = target;
    }

    pub fn virtual_document_text(&self) -> String {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        format!("{}{}{}", s.doc_prefix, s.doc_inserted, s.doc_suffix)
    }

    pub fn diff_ops(&self) -> Vec<(usize, String)> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .diff_ops
            .clone()
    }

    pub fn fail_next(&self, count: usize, err: InjectError) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.fail_remaining = count;
        s.next_error = Some(err);
    }

    pub fn clear_failure(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.fail_remaining = 0;
        s.next_error = None;
    }

    pub fn set_permission(&self, status: PermissionStatus) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.permission = Some(status);
    }

    pub fn injected_texts(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .injected
            .iter()
            .map(|(t, _)| t.clone())
            .collect()
    }

    pub fn injected_records(&self) -> Vec<(String, InjectionMode)> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .injected
            .clone()
    }

    pub fn attempts(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).attempts
    }
}

impl TextInjector for MockInjector {
    fn name(&self) -> &'static str {
        "mock-injector"
    }

    fn check_permission(&self) -> PermissionStatus {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .permission
            .clone()
            .unwrap_or(PermissionStatus::Granted)
    }

    fn capture_target(&self) -> Option<TargetAppInfo> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .live_target
            .clone()
    }

    fn inject(&self, text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError> {
        if text.is_empty() {
            return Err(InjectError::EmptyText);
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.attempts += 1;
        if s.fail_remaining > 0 {
            s.fail_remaining -= 1;
            let err = s
                .next_error
                .clone()
                .unwrap_or_else(|| InjectError::EventPostFailed("模拟注入失败".to_owned()));
            return Err(err);
        }
        s.injected.push((text.to_owned(), cfg.mode));
        s.doc_inserted.push_str(text);
        let new_loc = s.doc_prefix.encode_utf16().count() + s.doc_inserted.encode_utf16().count();
        if let Some(t) = s.live_target.as_mut() {
            t.selected_range = Some((new_loc, 0));
        }
        Ok(InjectOutcome {
            mode_used: cfg.mode,
            char_count: text.chars().count(),
        })
    }

    fn apply_streaming_diff(
        &self,
        delete_chars: usize,
        insert_text: &str,
        cfg: &InjectionConfig,
    ) -> Result<InjectOutcome, InjectError> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.attempts += 1;
        if s.fail_remaining > 0 {
            s.fail_remaining -= 1;
            let err = s
                .next_error
                .clone()
                .unwrap_or_else(|| InjectError::EventPostFailed("模拟流式注入失败".to_owned()));
            return Err(err);
        }
        s.diff_ops.push((delete_chars, insert_text.to_owned()));
        for _ in 0..delete_chars {
            if s.doc_inserted.pop().is_none() {
                s.doc_prefix.pop();
            }
        }
        s.doc_inserted.push_str(insert_text);
        let new_loc = s.doc_prefix.encode_utf16().count() + s.doc_inserted.encode_utf16().count();
        if let Some(t) = s.live_target.as_mut() {
            t.selected_range = Some((new_loc, 0));
        }
        Ok(InjectOutcome {
            mode_used: cfg.mode,
            char_count: insert_text.chars().count(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_chunking_preserves_cjk_and_never_splits_surrogate_pairs() {
        let text = "民法典第三百五十六条⚖️法律文书测试";
        let chunks = split_utf16_chunks(text, 6);
        assert!(chunks.len() >= 3);
        let mut rebuilt = String::new();
        for chunk in chunks {
            assert!(chunk.len() <= 6);
            rebuilt.push_str(&String::from_utf16(&chunk).expect("绝不可拆断 UTF-16 代理对"));
        }
        assert_eq!(rebuilt, text);
    }

    #[test]
    fn mock_injector_tracks_failures_and_retries() {
        let mock = MockInjector::new();
        let cfg = InjectionConfig::default();
        mock.fail_next(
            1,
            InjectError::AccessibilityPermissionDenied {
                copied_to_clipboard: true,
                guidance: "请在系统设置授权".into(),
            },
        );
        assert!(mock.inject("测试句", &cfg).is_err());
        assert!(mock.injected_texts().is_empty());

        let ok = mock.inject("测试句", &cfg).expect("第二次重试应成功");
        assert_eq!(ok.mode_used, InjectionMode::Keystroke);
        assert_eq!(ok.char_count, 3);
        assert_eq!(mock.injected_texts(), vec!["测试句"]);
        assert_eq!(mock.attempts(), 2);
    }

    #[test]
    fn streaming_diff_never_deletes_outside_session_span_and_aborts_on_focus_or_caret_change() {
        let d1 = compute_in_span_diff("", "根据中华人民");
        assert_eq!(d1.delete_chars, 0);
        assert_eq!(d1.insert_text, "根据中华人民");

        let d2 = compute_in_span_diff("根据中华人民", "根据《中华人民共和国民法典》第356条");
        assert_eq!(d2.delete_chars, 4);
        assert_eq!(d2.insert_text, "《中华人民共和国民法典》第356条");
        assert!(d2.delete_chars <= "根据中华人民".chars().count());

        let d3 = compute_in_span_diff(
            "根据《中华人民共和国民法典》第356条，赠予",
            "根据《中华人民共和国民法典》第三百五十六条，赠与",
        );
        assert_eq!(d3.delete_chars, 7);
        assert_eq!(d3.insert_text, "三百五十六条，赠与");

        let target = TargetAppInfo {
            pid: 1001,
            app_name: "TextEdit".into(),
            bundle_id: "com.apple.TextEdit".into(),
            element_role: "AXTextArea".into(),
            selected_range: Some((5, 0)),
            ..TargetAppInfo::default()
        };
        let mut tracker = SessionSpanTracker::start_session(Some(target.clone()));
        assert!(tracker.verify_live_target(Some(&target)).is_ok());
        tracker.record_applied("你好", None);
        assert_eq!(tracker.expected_caret_utf16(), Some(7));

        // 模拟用户手动移动光标到偏移 2 -> 立即安全中止
        let mut moved = target.clone();
        moved.selected_range = Some((2, 0));
        assert!(tracker.verify_live_target(Some(&moved)).is_err());
        assert!(tracker.is_aborted());

        // 新会话模拟中途切窗 -> 立即安全中止防串扰
        let mut tracker2 = SessionSpanTracker::start_session(Some(target));
        let other_app = TargetAppInfo {
            pid: 2002,
            app_name: "Safari".into(),
            bundle_id: "com.apple.Safari".into(),
            element_role: "AXWebArea".into(),
            ..TargetAppInfo::default()
        };
        assert!(tracker2.verify_live_target(Some(&other_app)).is_err());
        assert!(tracker2.aborted_reason().unwrap().contains("切换目标应用"));
    }
}
