#![cfg(target_os = "macos")]

//! macOS 上屏与光标捕获实现（spec §11.1 / §11.3 + 2026-12-30 流式直入与光标跟随）：
//! - 流式差量键入：使用独立 `CGEventSourceCreate(kCGEventSourceStatePrivate)` 且显式清零修饰键标志
//!   （`CGEventSetFlags(ev, 0)`），防止按住 Fn/Option 说话时污染 `kVK_Delete` 为整词删除；
//! - 光标与目标捕获：经 `NSWorkspace` + `AXUIElementCopySystemWide` 读取当前前台应用 PID/BundleID、
//!   聚焦控件角色（含 `AXSecureTextField`）、UTF-16 选区偏移及 `AXBoundsForRange` 屏幕光标矩形；
//! - 剪贴板粘贴备选：`pbpaste` 备份 → `pbcopy` 写入 → `CGEventPost(Cmd+V)` → 延迟恢复原剪贴板；
//! - 权限与安全护栏：`AXIsProcessTrusted()` + `IsSecureEventInputEnabled()` + 密码框/终端识别。

use crate::{
    CaretRect, CaretSource, InjectError, InjectOutcome, InjectionConfig, InjectionMode,
    PermissionStatus, TargetAppInfo, split_utf16_chunks,
};
use std::{
    ffi::{CStr, c_char, c_void},
    io::Write,
    process::{Command, Stdio},
    ptr, thread,
    time::Duration,
};

type CGEventSourceRef = *const c_void;
type CGEventRef = *mut c_void;
type CGEventFlags = u64;
type CGKeyCode = u16;
type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;
type AXError = i32;

const K_AX_ERROR_SUCCESS: AXError = 0;
const K_AX_VALUE_TYPE_CGPOINT: u32 = 1;
const K_AX_VALUE_TYPE_CGSIZE: u32 = 2;
const K_AX_VALUE_TYPE_CGRECT: u32 = 3;
const K_AX_VALUE_TYPE_CFRANGE: u32 = 4;

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// `kCGEventSourceStatePrivate = -1`：独立私有事件源，不继承用户按住 Fn/Option 时的 HID 修饰键状态。
const K_CG_EVENT_SOURCE_STATE_PRIVATE: i32 = -1;

/// `kCGSessionEventTap = 1`：将合成键盘事件送入当前登录会话的前台应用。
const K_CG_SESSION_EVENT_TAP: u32 = 1;
const K_CG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 0x0010_0000;

const K_VK_ANSI_V: CGKeyCode = 9;
const K_VK_RETURN: CGKeyCode = 36;
const K_VK_DELETE: CGKeyCode = 51;

/// macOS `CGEventKeyboardSetUnicodeString` 单事件稳妥码元上限（避免 Electron/浏览器丢字）。
const MACOS_UNICODE_CHUNK_UNITS: usize = 16;

/// 已知不适配流式退格差量修订的终端类 Bundle ID 列表。
const TERMINAL_BUNDLE_IDS: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "dev.warp.Warp-Stable",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "com.github.wez.wezterm",
];

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CFRange {
    location: isize,
    length: isize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: *const c_void;
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> AXError;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: AXUIElementRef,
        parameterized_attribute: CFStringRef,
        parameter: CFTypeRef,
        result: *mut CFTypeRef,
    ) -> AXError;
    fn AXValueGetValue(value: AXValueRef, value_type: u32, value_ptr: *mut c_void) -> bool;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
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
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
    fn objc_msgSend();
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
            ptr::null(),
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

fn is_terminal_bundle(bundle_id: &str) -> bool {
    TERMINAL_BUNDLE_IDS
        .iter()
        .any(|b| b.eq_ignore_ascii_case(bundle_id))
}

/// 查询当前 macOS 前台应用、聚焦控件与选区偏移（仅在开始聆听与上屏防串扰校验时按需读取，绝不后台轮询）。
pub fn query_frontmost_target() -> Option<TargetAppInfo> {
    let (mut pid, app_name, bundle_id) = query_frontmost_app_via_workspace();
    let secure_event = is_secure_input_enabled();

    let mut info = TargetAppInfo {
        pid,
        app_name,
        bundle_id: bundle_id.clone(),
        element_role: String::new(),
        is_secure_field: secure_event,
        is_terminal: is_terminal_bundle(&bundle_id),
        selected_range: None,
        caret_rect: None,
    };

    if !is_accessibility_trusted() {
        return if pid != 0 || !info.app_name.is_empty() {
            Some(info)
        } else {
            None
        };
    }

    unsafe {
        let sys_wide = AXUIElementCreateSystemWide();
        if sys_wide.is_null() {
            return Some(info);
        }
        let focused = copy_ax_attr(sys_wide, c"AXFocusedUIElement");
        CFRelease(sys_wide);

        if focused.is_null() {
            return Some(info);
        }

        if pid == 0 {
            let mut ax_pid: i32 = 0;
            if AXUIElementGetPid(focused, &mut ax_pid) == K_AX_ERROR_SUCCESS {
                pid = ax_pid;
                info.pid = pid;
            }
        }

        if let Some(role) = copy_ax_string(focused, c"AXRole") {
            if role == "AXSecureTextField" {
                info.is_secure_field = true;
            }
            info.element_role = role;
        }
        if let Some(subrole) = copy_ax_string(focused, c"AXSubrole")
            && subrole == "AXSecureTextField"
        {
            info.is_secure_field = true;
        }

        // 优先级 1：读取标准文本控件的 AXSelectedTextRange + AXBoundsForRange（精确光标坐标）
        let range_val = copy_ax_attr(focused, c"AXSelectedTextRange");
        if !range_val.is_null() {
            let mut range = CFRange::default();
            if AXValueGetValue(
                range_val,
                K_AX_VALUE_TYPE_CFRANGE,
                (&raw mut range).cast::<c_void>(),
            ) && range.location >= 0
                && range.length >= 0
            {
                info.selected_range = Some((range.location as usize, range.length as usize));
            }

            let bounds_val = copy_ax_param_attr(focused, c"AXBoundsForRange", range_val);
            if !bounds_val.is_null() {
                let mut rect = CGRect::default();
                if AXValueGetValue(
                    bounds_val,
                    K_AX_VALUE_TYPE_CGRECT,
                    (&raw mut rect).cast::<c_void>(),
                ) && rect.origin.x.is_finite()
                    && rect.origin.y.is_finite()
                    && rect.size.height > 0.0
                    && rect.size.height <= 180.0
                    && (rect.origin.x > 0.0 || rect.origin.y > 0.0)
                {
                    info.caret_rect = Some(CaretRect {
                        x: rect.origin.x,
                        y: rect.origin.y,
                        width: rect.size.width.max(2.0),
                        height: rect.size.height.max(16.0),
                        source: CaretSource::AxBoundsForRange,
                    });
                }
                CFRelease(bounds_val);
            }
            CFRelease(range_val);
        }

        // 优先级 2：WebKit / Safari / Electron 富文本编辑器常用 AXSelectedTextMarkerRange + AXBoundsForTextMarkerRange
        if info.caret_rect.is_none() {
            let marker_range = copy_ax_attr(focused, c"AXSelectedTextMarkerRange");
            if !marker_range.is_null() {
                let bounds_val =
                    copy_ax_param_attr(focused, c"AXBoundsForTextMarkerRange", marker_range);
                if !bounds_val.is_null() {
                    let mut rect = CGRect::default();
                    if AXValueGetValue(
                        bounds_val,
                        K_AX_VALUE_TYPE_CGRECT,
                        (&raw mut rect).cast::<c_void>(),
                    ) && rect.origin.x.is_finite()
                        && rect.origin.y.is_finite()
                        && rect.size.height > 0.0
                        && rect.size.height <= 180.0
                        && (rect.origin.x > 0.0 || rect.origin.y > 0.0)
                    {
                        info.caret_rect = Some(CaretRect {
                            x: rect.origin.x,
                            y: rect.origin.y,
                            width: rect.size.width.max(2.0),
                            height: rect.size.height.max(16.0),
                            source: CaretSource::AxTextMarkerBounds,
                        });
                    }
                    CFRelease(bounds_val);
                }
                CFRelease(marker_range);
            }
        }

        // 优先级 3：紧凑输入框控件边框（拒绝超大整窗容器，防止 Electron/聊天大框把 mic 图标拉到屏幕中间）
        if info.caret_rect.is_none() {
            let pos_val = copy_ax_attr(focused, c"AXPosition");
            let size_val = copy_ax_attr(focused, c"AXSize");
            if !pos_val.is_null() && !size_val.is_null() {
                let mut pt = CGPoint::default();
                let mut sz = CGSize::default();
                if AXValueGetValue(pos_val, K_AX_VALUE_TYPE_CGPOINT, (&raw mut pt).cast())
                    && AXValueGetValue(size_val, K_AX_VALUE_TYPE_CGSIZE, (&raw mut sz).cast())
                    && sz.width > 12.0
                    && sz.height > 12.0
                    && !(sz.width > 760.0 && sz.height > 320.0)
                {
                    info.caret_rect = Some(CaretRect {
                        x: pt.x,
                        y: pt.y,
                        width: sz.width,
                        height: sz.height,
                        source: CaretSource::AxElementBounds,
                    });
                }
            }
            if !pos_val.is_null() {
                CFRelease(pos_val);
            }
            if !size_val.is_null() {
                CFRelease(size_val);
            }
        }

        CFRelease(focused);
    }

    Some(info)
}

unsafe fn copy_ax_attr(element: AXUIElementRef, attr: &CStr) -> CFTypeRef {
    let key = unsafe { CFStringCreateWithCString(ptr::null(), attr.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
    if key.is_null() {
        return ptr::null();
    }
    let mut out: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(element, key, &mut out) };
    unsafe { CFRelease(key) };
    if err == K_AX_ERROR_SUCCESS {
        out
    } else {
        ptr::null()
    }
}

unsafe fn copy_ax_param_attr(
    element: AXUIElementRef,
    attr: &CStr,
    param: CFTypeRef,
) -> CFTypeRef {
    let key = unsafe { CFStringCreateWithCString(ptr::null(), attr.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
    if key.is_null() {
        return ptr::null();
    }
    let mut out: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyParameterizedAttributeValue(element, key, param, &mut out) };
    unsafe { CFRelease(key) };
    if err == K_AX_ERROR_SUCCESS {
        out
    } else {
        ptr::null()
    }
}

unsafe fn copy_ax_string(element: AXUIElementRef, attr: &CStr) -> Option<String> {
    let val = unsafe { copy_ax_attr(element, attr) };
    if val.is_null() {
        return None;
    }
    let out = if unsafe { CFGetTypeID(val) == CFStringGetTypeID() } {
        let mut buf = [0i8; 256];
        if unsafe {
            CFStringGetCString(
                val,
                buf.as_mut_ptr(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        } {
            Some(
                unsafe { CStr::from_ptr(buf.as_ptr()) }
                    .to_string_lossy()
                    .into_owned(),
            )
        } else {
            None
        }
    } else {
        None
    };
    unsafe { CFRelease(val) };
    out
}

fn query_frontmost_app_via_workspace() -> (i32, String, String) {
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let res = query_frontmost_app_inner();
        objc_autoreleasePoolPop(pool);
        res
    }
}

unsafe fn query_frontmost_app_inner() -> (i32, String, String) {
    let ws_cls = unsafe { objc_getClass(c"NSWorkspace".as_ptr()) };
    if ws_cls.is_null() {
        return (0, String::new(), String::new());
    }
    let sel_shared = unsafe { sel_registerName(c"sharedWorkspace".as_ptr()) };
    let sel_front = unsafe { sel_registerName(c"frontmostApplication".as_ptr()) };
    let sel_pid = unsafe { sel_registerName(c"processIdentifier".as_ptr()) };
    let sel_name = unsafe { sel_registerName(c"localizedName".as_ptr()) };
    let sel_bundle = unsafe { sel_registerName(c"bundleIdentifier".as_ptr()) };
    let sel_utf8 = unsafe { sel_registerName(c"UTF8String".as_ptr()) };

    let msg_obj: unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let msg_pid: unsafe extern "C" fn(*const c_void, *const c_void) -> i32 =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    let msg_cstr: unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_char =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };

    let ws = unsafe { msg_obj(ws_cls, sel_shared) };
    if ws.is_null() {
        return (0, String::new(), String::new());
    }
    let app = unsafe { msg_obj(ws, sel_front) };
    if app.is_null() {
        return (0, String::new(), String::new());
    }
    let pid = unsafe { msg_pid(app, sel_pid) };

    let read_nsstring = |sel: *const c_void| -> String {
        let s = unsafe { msg_obj(app, sel) };
        if s.is_null() {
            return String::new();
        }
        let ptr = unsafe { msg_cstr(s, sel_utf8) };
        if ptr.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    };

    (pid, read_nsstring(sel_name), read_nsstring(sel_bundle))
}

fn check_preconditions(
    fallback_text: Option<&str>,
    cfg: &InjectionConfig,
) -> Result<(), InjectError> {
    if is_secure_input_enabled() {
        return Err(InjectError::SecureInputActive {
            guidance: "当前焦点位于密码框或系统安全输入区域，已拒绝注入；切换至普通输入框后继续。"
                .to_owned(),
        });
    }
    if let Some(target) = query_frontmost_target() {
        if target.is_secure_field {
            return Err(InjectError::SecureInputActive {
                guidance: "当前焦点位于密码输入框（AXSecureTextField），已拒绝注入。".to_owned(),
            });
        }
        if target.is_terminal && cfg.mode == InjectionMode::Keystroke {
            return Err(InjectError::TerminalTargetUnsupported {
                app_name: if target.app_name.is_empty() {
                    target.bundle_id
                } else {
                    target.app_name
                },
                guidance: "终端窗口不支持安全区间退格修订；请切换至文本编辑器/聊天输入框，或在设置页切为「剪贴板粘贴」模式。".to_owned(),
            });
        }
    }

    if !is_accessibility_trusted() {
        let copied = if cfg.fallback_to_clipboard_on_no_permission
            && let Some(text) = fallback_text
            && !text.is_empty()
        {
            write_clipboard_text(text).is_ok()
        } else {
            false
        };
        let guidance = if copied {
            "请前往「系统设置 → 隐私与安全性 → 辅助功能」开启权限后重试；当前文本已复制到剪贴板，也可直接按 Cmd+V 手动粘贴。"
        } else {
            "请前往「系统设置 → 隐私与安全性 → 辅助功能」开启权限后重试。"
        };
        return Err(InjectError::AccessibilityPermissionDenied {
            copied_to_clipboard: copied,
            guidance: guidance.to_owned(),
        });
    }
    Ok(())
}

pub fn inject_text(text: &str, cfg: &InjectionConfig) -> Result<InjectOutcome, InjectError> {
    if text.is_empty() {
        return Err(InjectError::EmptyText);
    }
    check_preconditions(Some(text), cfg)?;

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

/// 在本会话区间内执行流式差量修订：先发 `delete_chars` 次干净退格（零修饰键），再插入 `insert_text`。
pub fn apply_streaming_diff(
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
    check_preconditions(Some(insert_text), cfg)?;

    let src = create_private_source();
    let res = (|| {
        if delete_chars > 0 {
            for _ in 0..delete_chars {
                post_virtual_key_with_source(src, K_VK_DELETE, 0)?;
                thread::sleep(Duration::from_millis(2));
            }
            thread::sleep(Duration::from_millis(4));
        }
        if !insert_text.is_empty() {
            match cfg.mode {
                InjectionMode::Keystroke => post_unicode_text_with_source(src, insert_text)?,
                InjectionMode::ClipboardPaste => {
                    paste_via_clipboard(insert_text, cfg.restore_clipboard)?;
                }
            }
        }
        // 给目标应用主 RunLoop 预留极短落键时间，避免紧随其后的 AXSelectedTextRange 读到未消化完的滞后偏移
        thread::sleep(Duration::from_millis(14));
        Ok(InjectOutcome {
            mode_used: cfg.mode,
            char_count: insert_text.chars().count(),
        })
    })();
    if !src.is_null() {
        unsafe { CFRelease(src) };
    }
    res
}

fn create_private_source() -> CGEventSourceRef {
    unsafe { CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_PRIVATE) }
}

fn post_unicode_text(text: &str) -> Result<(), InjectError> {
    let src = create_private_source();
    let res = post_unicode_text_with_source(src, text);
    if !src.is_null() {
        unsafe { CFRelease(src) };
    }
    res
}

fn post_unicode_text_with_source(src: CGEventSourceRef, text: &str) -> Result<(), InjectError> {
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        let clean_line = line.trim_end_matches('\r');
        for chunk in split_utf16_chunks(clean_line, MACOS_UNICODE_CHUNK_UNITS) {
            post_unicode_chunk(src, &chunk)?;
            thread::sleep(Duration::from_millis(3));
        }
        if idx + 1 < lines.len() {
            post_virtual_key_with_source(src, K_VK_RETURN, 0)?;
            thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(())
}

fn post_unicode_chunk(src: CGEventSourceRef, utf16: &[u16]) -> Result<(), InjectError> {
    unsafe {
        let down = CGEventCreateKeyboardEvent(src, 0, true);
        if down.is_null() {
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(down) 返回空指针".to_owned(),
            ));
        }
        let up = CGEventCreateKeyboardEvent(src, 0, false);
        if up.is_null() {
            CFRelease(down);
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(up) 返回空指针".to_owned(),
            ));
        }
        // 显式清零修饰键，避免按住 Fn/Option 听写期间污染合成字符
        CGEventSetFlags(down, 0);
        CGEventSetFlags(up, 0);
        CGEventKeyboardSetUnicodeString(down, utf16.len(), utf16.as_ptr());
        CGEventKeyboardSetUnicodeString(up, utf16.len(), utf16.as_ptr());
        CGEventPost(K_CG_SESSION_EVENT_TAP, down);
        CGEventPost(K_CG_SESSION_EVENT_TAP, up);
        CFRelease(down);
        CFRelease(up);
    }
    Ok(())
}

fn post_virtual_key_with_source(
    src: CGEventSourceRef,
    vk: CGKeyCode,
    flags: CGEventFlags,
) -> Result<(), InjectError> {
    unsafe {
        let down = CGEventCreateKeyboardEvent(src, vk, true);
        if down.is_null() {
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(vk down) 返回空指针".to_owned(),
            ));
        }
        let up = CGEventCreateKeyboardEvent(src, vk, false);
        if up.is_null() {
            CFRelease(down);
            return Err(InjectError::EventPostFailed(
                "CGEventCreateKeyboardEvent(vk up) 返回空指针".to_owned(),
            ));
        }
        CGEventSetFlags(down, flags);
        CGEventSetFlags(up, flags);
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
    let src = create_private_source();
    let post_res = post_virtual_key_with_source(src, K_VK_ANSI_V, K_CG_EVENT_FLAG_MASK_COMMAND);
    if !src.is_null() {
        unsafe { CFRelease(src) };
    }
    post_res?;

    if let Some(prev) = previous {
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
