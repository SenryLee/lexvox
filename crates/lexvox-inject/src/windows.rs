#![cfg(windows)]

//! Windows 上屏实现（spec §11.2 / §11.3）：
//! - 默认模式：`SendInput(KEYEVENTF_UNICODE)` 逐字注入，检测 UIPI（管理员窗口拦截）并返回明确错误；
//! - 备选模式：`CF_UNICODETEXT` 剪贴板备份/写入 + `SendInput(Ctrl+V)` + 恢复原剪贴板。
//! 本棒在 macOS 交叉 `cargo check --target x86_64-pc-windows-msvc` 验证编译，Windows 真机验收留待后续切片。

use crate::{
    InjectError, InjectOutcome, InjectionConfig, InjectionMode, PermissionStatus, TargetAppInfo,
};
use std::{ffi::c_void, mem::size_of, ptr, thread, time::Duration};

const INPUT_KEYBOARD: u32 = 1;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_UNICODE: u32 = 0x0004;

const VK_BACK: u16 = 0x08;
const VK_RETURN: u16 = 0x0D;
const VK_CONTROL: u16 = 0x11;
const VK_V: u16 = 0x56;

const CF_UNICODETEXT: u32 = 13;
const GMEM_MOVEABLE: u32 = 0x0002;
const ERROR_ACCESS_DENIED: u32 = 5;

#[repr(C)]
#[derive(Clone, Copy)]
struct KEYBDINPUT {
    w_vk: u16,
    w_scan: u16,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MOUSEINPUT {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct HARDWAREINPUT {
    u_msg: u32,
    w_param_l: u16,
    w_param_h: u16,
}

#[repr(C)]
union INPUT_UNION {
    mi: MOUSEINPUT,
    ki: KEYBDINPUT,
    hi: HARDWAREINPUT,
}

#[repr(C)]
struct INPUT {
    r#type: u32,
    u: INPUT_UNION,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SendInput(c_inputs: u32, p_inputs: *const INPUT, cb_size: i32) -> u32;
    fn GetForegroundWindow() -> *mut c_void;
    fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
    fn OpenClipboard(h_wnd_new_owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(u_format: u32) -> *mut c_void;
    fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLastError() -> u32;
    fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
    fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(h_mem: *mut c_void) -> i32;
    fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
}

pub fn check_permission() -> PermissionStatus {
    // Windows 标准进程无需单独系统权限弹窗，但目标为管理员窗口时会被 UIPI 拦截（发送期感知）。
    PermissionStatus::Granted
}

pub fn query_frontmost_target() -> Option<TargetAppInfo> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, &mut pid);
        Some(TargetAppInfo {
            pid: pid as i32,
            ..TargetAppInfo::default()
        })
    }
}

pub fn apply_streaming_diff(
    delete_chars: usize,
    insert_text: &str,
    cfg: &InjectionConfig,
) -> Result<InjectOutcome, InjectError> {
    if delete_chars > 0 {
        let mut backs = Vec::with_capacity(delete_chars * 2);
        for _ in 0..delete_chars {
            backs.push(keyboard_input(VK_BACK, 0, 0));
            backs.push(keyboard_input(VK_BACK, 0, KEYEVENTF_KEYUP));
        }
        dispatch_inputs(&backs)?;
    }
    if insert_text.is_empty() {
        return Ok(InjectOutcome {
            mode_used: cfg.mode,
            char_count: 0,
        });
    }
    inject_text(insert_text, cfg)
}

pub fn inject_text(text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError> {
    if text.is_empty() {
        return Err(InjectError::EmptyText);
    }
    match cfg.mode {
        InjectionMode::Keystroke => {
            send_unicode_text(text)?;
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

fn keyboard_input(w_vk: u16, w_scan: u16, dw_flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        u: INPUT_UNION {
            ki: KEYBDINPUT {
                w_vk,
                w_scan,
                dw_flags,
                time: 0,
                dw_extra_info: 0,
            },
        },
    }
}

fn dispatch_inputs(inputs: &[INPUT]) -> Result<(), InjectError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let expected = inputs.len() as u32;
    let sent = unsafe { SendInput(expected, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent < expected {
        let code = unsafe { GetLastError() };
        if code == ERROR_ACCESS_DENIED || sent == 0 {
            return Err(InjectError::UipiBlocked {
                guidance: "目标应用可能以管理员权限运行，普通权限进程被 UIPI 拦截；文本已保留在队列与历史中，可手动粘贴或提升权限后重试。".to_owned(),
            });
        }
        return Err(InjectError::EventPostFailed(format!(
            "SendInput 仅发送 {sent}/{expected} 个事件（Win32 错误码 {code}）"
        )));
    }
    Ok(())
}

fn send_unicode_text(text: &str) -> Result<(), InjectError> {
    let mut inputs = Vec::with_capacity(text.len() * 2);
    let mut buf = [0u16; 2];

    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            inputs.push(keyboard_input(VK_RETURN, 0, 0));
            inputs.push(keyboard_input(VK_RETURN, 0, KEYEVENTF_KEYUP));
            continue;
        }
        for &mut unit in ch.encode_utf16(&mut buf) {
            inputs.push(keyboard_input(0, unit, KEYEVENTF_UNICODE));
            inputs.push(keyboard_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
        }
    }
    dispatch_inputs(&inputs)
}

fn paste_via_clipboard(text: &str, restore_clipboard: bool) -> Result<(), InjectError> {
    let previous = if restore_clipboard {
        read_clipboard_text().ok()
    } else {
        None
    };

    write_clipboard_text(text)?;
    thread::sleep(Duration::from_millis(15));
    let ctrl_v = [
        keyboard_input(VK_CONTROL, 0, 0),
        keyboard_input(VK_V, 0, 0),
        keyboard_input(VK_V, 0, KEYEVENTF_KEYUP),
        keyboard_input(VK_CONTROL, 0, KEYEVENTF_KEYUP),
    ];
    dispatch_inputs(&ctrl_v)?;

    if let Some(prev) = previous {
        thread::sleep(Duration::from_millis(100));
        let _ = write_clipboard_text(&prev);
    }
    Ok(())
}

fn read_clipboard_text() -> Result<String, InjectError> {
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return Err(InjectError::ClipboardFailed("OpenClipboard 失败".into()));
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            CloseClipboard();
            return Ok(String::new());
        }
        let locked = GlobalLock(handle) as *const u16;
        if locked.is_null() {
            CloseClipboard();
            return Err(InjectError::ClipboardFailed("GlobalLock 失败".into()));
        }
        let mut len = 0usize;
        while *locked.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(locked, len);
        let text = String::from_utf16_lossy(slice);
        GlobalUnlock(handle);
        CloseClipboard();
        Ok(text)
    }
}

fn write_clipboard_text(text: &str) -> Result<(), InjectError> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * size_of::<u16>();

    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return Err(InjectError::ClipboardFailed("OpenClipboard 失败".into()));
        }
        if EmptyClipboard() == 0 {
            CloseClipboard();
            return Err(InjectError::ClipboardFailed("EmptyClipboard 失败".into()));
        }
        let h_mem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if h_mem.is_null() {
            CloseClipboard();
            return Err(InjectError::ClipboardFailed("GlobalAlloc 失败".into()));
        }
        let locked = GlobalLock(h_mem) as *mut u16;
        if locked.is_null() {
            GlobalFree(h_mem);
            CloseClipboard();
            return Err(InjectError::ClipboardFailed("GlobalLock 失败".into()));
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), locked, wide.len());
        GlobalUnlock(h_mem);
        if SetClipboardData(CF_UNICODETEXT, h_mem).is_null() {
            GlobalFree(h_mem);
            CloseClipboard();
            return Err(InjectError::ClipboardFailed("SetClipboardData 失败".into()));
        }
        CloseClipboard();
    }
    Ok(())
}
