//! LexVox 双平台上屏引擎（spec §11）。
//!
//! - 默认模式（[`InjectionMode::Keystroke`]）：逐句合成键入（macOS `CGEventPost` Unicode / Windows `SendInput(KEYEVENTF_UNICODE)`）；
//! - 备选模式（[`InjectionMode::ClipboardPaste`]）：保存原剪贴板 → 写入定稿文本 → 合成 Cmd+V / Ctrl+V → 恢复原剪贴板；
//! - 严守 D4：只消费已定稿且纠错润色后的文本，绝不回改已上屏文本；
//! - 权限与安全护栏：macOS 检测辅助功能权限（`AXIsProcessTrusted`）与密码框安全输入（`IsSecureEventInputEnabled`），
//!   缺权限绝不静默成功，按 spec §2.4 执行降级（可暂存剪贴板）并返回明确错误以便保留队列和重试；
//!   Windows 侧对 `SendInput` UIPI 拦截返回明确错误（本棒仅交叉编译核验，真机验收留待 Windows）。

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
///
/// - macOS：调用 `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})`；
/// - 其他平台：返回 `true`。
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

/// 跨平台上屏注入抽象（便于核心管线与测试替换假注入器）。
pub trait TextInjector: Send + Sync {
    fn name(&self) -> &'static str;
    fn check_permission(&self) -> PermissionStatus;
    fn inject(&self, text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError>;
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

/// 测试用可控假注入器：支持记录全部成功上屏文本、模拟前 N 次失败或按需切换错误，用于验证队列失败保留与重试语义。
#[derive(Clone, Debug, Default)]
pub struct MockInjector {
    state: Arc<Mutex<MockState>>,
}

#[derive(Debug, Default)]
struct MockState {
    injected: Vec<(String, InjectionMode)>,
    next_error: Option<InjectError>,
    fail_remaining: usize,
    attempts: usize,
    permission: Option<PermissionStatus>,
}

impl MockInjector {
    pub fn new() -> Self {
        Self::default()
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

    fn inject(&self, text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError> {
        if text.is_empty() {
            return Err(InjectError::EmptyText);
        }
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.attempts += 1;
        if s.fail_remaining > 0 {
            s.fail_remaining -= 1;
            let err = s.next_error.clone().unwrap_or_else(|| {
                InjectError::EventPostFailed("模拟注入失败".to_owned())
            });
            return Err(err);
        }
        s.injected.push((text.to_owned(), cfg.mode));
        Ok(InjectOutcome {
            mode_used: cfg.mode,
            char_count: text.chars().count(),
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
}
