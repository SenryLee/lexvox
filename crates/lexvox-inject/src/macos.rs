#![cfg(target_os = "macos")]

//! macOS 上屏实现（spec §11.1 / §11.3 / §2.4）：
//! - 逐句键入：`CGEventCreateKeyboardEvent` + `CGEventKeyboardSetUnicodeString` + `CGEventPost`；
//! - 剪贴板粘贴备选：`pbpaste` 备份 → `pbcopy` 写入 → `CGEventPost(Cmd+V)` → 延迟恢复原剪贴板；
//! - 权限与安全护栏：`AXIsProcessTrusted()` + `IsSecureEventInputEnabled()`，绝不静默失败。

use crate::{InjectError, InjectOutcome, InjectionConfig, InjectionMode, PermissionStatus, split_utf16_chunks};
use std::{
    ffi::c_void,
    io::Write,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

type CGEventSourceRef = *const c_void;
type CGEventRef = *mut c_void;
type CGEventFlags = u64;
type CGKeyCode = u16;

/// `kCGSessionEventTap = 1`：将合成键盘事件送入当前登录会话的前台应用。
const K_CG_SESSION_EVENT_TAP: u32 = 1;
const K_CG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 0x0010_0000;

const K_VK_ANSI_V: CGKeyCode = 9;
const K_VK_RETURN: CGKeyCode = 36;

/// macOS `CGEventKeyboardSetUnicodeString` 单事件稳妥码元上限（避免 Electron/浏览器丢字）。
const MACOS_UNICODE_CHUNK_UNITS: usize = 16;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: *const c_void;
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const u16,
    );
    fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
    fn CGEventPost(tap: u32, event: CGEventRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// 触发 macOS 官方辅助功能授权提示（`AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})`），
/// 并在系统设置「隐私与安全性 → 辅助功能」列表中登记本应用。
pub fn request_accessibility_permission_with_prompt() -> bool {
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let dict = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        if dict.is_null() {
            return AXIsProcessTrusted();
        }
        let trusted = AXIsProcessTrustedWithOptions(dict);
        CFRelease(dict);
        trusted
    }
}

pub fn is_secure_input_enabled() -> bool {
    unsafe { IsSecureEventInputEnabled() }
}

pub fn check_permission() -> PermissionStatus {
    if is_accessibility_trusted() {
        PermissionStatus::Granted
    } else {
        PermissionStatus::Denied {
            guidance: "请前往「系统设置 → 隐私与安全性 → 辅助功能」勾选 LexVox（授权后需重启生效）"
                .to_owned(),
        }
    }
}

pub fn inject_text(text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError> {
    if text.is_empty() {
        return Err(InjectError::EmptyText);
    }

    // spec §11.1：密码框等系统安全输入态一律拒绝合成键入
    if is_secure_input_enabled() {
        return Err(InjectError::SecureInputActive {
            guidance: "当前焦点位于密码框或系统安全输入区域，已保留在待上屏队列，切换至普通输入框后重试。"
                .to_owned(),
        });
    }

    // spec §2.4 / §11.1：缺失辅助功能权限时按降级路径处理（可暂存剪贴板）并明确报错，绝不静默成功
    if !is_accessibility_trusted() {
        let copied = if cfg.fallback_to_clipboard_on_no_permission {
            write_clipboard_text(text).is_ok()
        } else {
            false
        };
        let guidance = if copied {
            "请前往「系统设置 → 隐私与安全性 → 辅助功能」开启权限后点重试；当前文本已复制到剪贴板，也可直接按 Cmd+V 手动粘贴。"
        } else {
            "请前往「系统设置 → 隐私与安全性 → 辅助功能」开启权限后点重试。"
        };
        return Err(InjectError::AccessibilityPermissionDenied {
            copied_to_clipboard: copied,
            guidance: guidance.to_owned(),
        });
    }

    match cfg.mode {
        InjectionMode::Keystroke => {
            post_unicode_text(text)?;
            Ok(InjectOutcome {
                mode_used: InjectionMode::Keystroke,
                char_count: text.chars().count(),
            })
        }
        InjectionMode::ClipboardPaste => {
            paste_via_clipboard(text, cfg.restore_clipboard)?;
            Ok(InjectOutcome {
                mode_used: InjectionMode::ClipboardPaste,
                char_count: text.chars().count(),
            })
        }
    }
}

fn post_unicode_text(text: &str) -> Result<(), InjectError> {
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        let clean_line = line.trim_end_matches('\r');
        for chunk in split_utf16_chunks(clean_line, MACOS_UNICODE_CHUNK_UNITS) {
            post_unicode_chunk(&chunk)?;
            thread::sleep(Duration::from_millis(3));
        }
        if idx + 1 < lines.len() {
            post_virtual_key(K_VK_RETURN, 0)?;
            thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}

fn post_unicode_chunk(utf16: &[u16]) -> Result<(), InjectError> {
    unsafe {
        let down = CGEventCreateKeyboardEvent(std::ptr::null(), 0, true);
        if down.is_null() {
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(down) 返回空指针".to_owned(),
            ));
        }
        let up = CGEventCreateKeyboardEvent(std::ptr::null(), 0, false);
        if up.is_null() {
            CFRelease(down);
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(up) 返回空指针".to_owned(),
            ));
        }
        CGEventKeyboardSetUnicodeString(down, utf16.len(), utf16.as_ptr());
        CGEventKeyboardSetUnicodeString(up, utf16.len(), utf16.as_ptr());
        CGEventPost(K_CG_SESSION_EVENT_TAP, down);
        CGEventPost(K_CG_SESSION_EVENT_TAP, up);
        CFRelease(down);
        CFRelease(up);
    }
    Ok(())
}

fn post_virtual_key(vk: CGKeyCode, flags: CGEventFlags) -> Result<(), InjectError> {
    unsafe {
        let down = CGEventCreateKeyboardEvent(std::ptr::null(), vk, true);
        if down.is_null() {
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(vk down) 返回空指针".to_owned(),
            ));
        }
        let up = CGEventCreateKeyboardEvent(std::ptr::null(), vk, false);
        if up.is_null() {
            CFRelease(down);
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(vk up) 返回空指针".to_owned(),
            ));
        }
        if flags != 0 {
            CGEventSetFlags(down, flags);
            CGEventSetFlags(up, flags);
        }
        CGEventPost(K_CG_SESSION_EVENT_TAP, down);
        CGEventPost(K_CG_SESSION_EVENT_TAP, up);
        CFRelease(down);
        CFRelease(up);
    }
    Ok(())
}

fn paste_via_clipboard(text: &str, restore_clipboard: bool) -> Result<(), InjectError> {
    let previous = if restore_clipboard {
        read_clipboard_text().ok()
    } else {
        None
    };

    write_clipboard_text(text)?;
    thread::sleep(Duration::from_millis(15));
    post_virtual_key(K_VK_ANSI_V, K_CG_EVENT_FLAG_MASK_COMMAND)?;

    if let Some(prev) = previous {
        // 等待目标应用完成 Cmd+V 读取后再恢复原剪贴板
        thread::sleep(Duration::from_millis(100));
        let _ = write_clipboard_text(&prev);
    }
    Ok(())
}

/// 读取当前 macOS 剪贴板 UTF-8 文本。
pub fn read_clipboard_text() -> Result<String, InjectError> {
    let output = Command::new("/usr/bin/pbpaste")
        .env("LANG", "en_US.UTF-8")
        .output()
        .map_err(|e| InjectError::ClipboardFailed(format!("执行 pbpaste 失败：{e}")))?;
    if !output.status.success() {
        return Err(InjectError::ClipboardFailed(format!(
            "pbpaste 返回状态 {}",
            output.status
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 写入 UTF-8 文本到 macOS 剪贴板。
pub fn write_clipboard_text(text: &str) -> Result<(), InjectError> {
    let mut child = Command::new("/usr/bin/pbcopy")
        .env("LANG", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| InjectError::ClipboardFailed(format!("启动 pbcopy 失败：{e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| InjectError::ClipboardFailed(format!("写入 pbcopy 失败：{e}")))?;
    }
    let status = child
        .wait()
        .map_err(|e| InjectError::ClipboardFailed(format!("等待 pbcopy 失败：{e}")))?;
    if !status.success() {
        return Err(InjectError::ClipboardFailed(format!(
            "pbcopy 返回状态 {status}"
        )));
    }
    Ok(())
}
