#![cfg(target_os = "macos")]

use crate::{
    HotkeyBackendStatus, HotkeyDiagnostics, PlatformGuard, RawKeyEvent, SyntheticTapLoopback,
    TriggerKey,
    decoder::{
        MAC_EVENT_FLAGS_CHANGED, MAC_EVENT_KEY_DOWN, MAC_EVENT_KEY_UP, MAC_FLAG_SECONDARY_FN,
        MAC_KEYCODE_FN, MacKeyDecoder, is_mac_fn_keycode,
    },
    now_unix_ms,
};
use std::{
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type CGEventTapProxy = *mut c_void;
type CGEventRef = *mut c_void;
type CGEventSourceRef = *const c_void;
type CFMachPortRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;
type CFRunLoopRef = *mut c_void;
type CFStringRef = *const c_void;
type CGEventType = u32;
type CGEventFlags = u64;
type CGEventField = u32;

const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;

const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: CGEventType = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: CGEventType = 0xFFFF_FFFF;
const K_CG_KEYBOARD_EVENT_KEYCODE: CGEventField = 9;

type CGEventTapCallBack = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventTapIsEnabled(tap: CFMachPortRef) -> bool;
    fn CGEventGetFlags(event: CGEventRef) -> CGEventFlags;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: CGEventField) -> i64;
    fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    fn CGEventSetType(event: CGEventRef, event_type: CGEventType);
    fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
    fn CGEventSetIntegerValueField(event: CGEventRef, field: CGEventField, value: i64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;
    static kCFRunLoopDefaultMode: CFStringRef;
    static kCFBooleanTrue: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRunInMode(
        mode: CFStringRef,
        seconds: f64,
        return_after_source_handled: bool,
    ) -> i32;
    fn CFRunLoopStop(rl: CFRunLoopRef);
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

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: *const c_void;
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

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

pub fn is_input_monitoring_trusted() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

pub fn request_input_monitoring_permission() -> bool {
    unsafe { CGRequestListenEventAccess() }
}

struct TapContext {
    decoder: MacKeyDecoder,
    tx: mpsc::Sender<RawKeyEvent>,
    started_at: Instant,
    tap_port: CFMachPortRef,
    diagnostics: Arc<Mutex<HotkeyDiagnostics>>,
    probe_capture_active: Arc<AtomicBool>,
    probe_fn_events_seen: Arc<AtomicU64>,
}

impl TapContext {
    fn now_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }
}

unsafe extern "C" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef {
    if user_info.is_null() {
        return event;
    }
    let ctx = unsafe { &mut *(user_info as *mut TapContext) };

    if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
        || event_type == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        let by_timeout = event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT;
        let reenabled = if !ctx.tap_port.is_null() {
            unsafe {
                CGEventTapEnable(ctx.tap_port, true);
                CGEventTapIsEnabled(ctx.tap_port)
            }
        } else {
            false
        };
        if let Ok(mut d) = ctx.diagnostics.lock() {
            if by_timeout {
                d.disabled_by_timeout_count = d.disabled_by_timeout_count.saturating_add(1);
            } else {
                d.disabled_by_user_input_count = d.disabled_by_user_input_count.saturating_add(1);
            }
            if reenabled {
                d.reenable_success_count = d.reenable_success_count.saturating_add(1);
                d.tap_enabled = true;
                d.last_error = None;
            } else {
                d.reenable_failed_count = d.reenable_failed_count.saturating_add(1);
                d.tap_enabled = false;
                d.last_error = Some(if by_timeout {
                    "CGEventTap 因超时被系统禁用，自动重启用失败（请检查输入监控/辅助功能权限）。"
                        .to_owned()
                } else {
                    "CGEventTap 被系统/用户输入禁用，自动重启用失败（请检查输入监控/辅助功能权限）。"
                        .to_owned()
                });
            }
        }
        return event;
    }

    let flags = unsafe { CGEventGetFlags(event) };
    let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
    let at_ms = ctx.now_ms();

    // 若正处于合成回环自测窗口，先记录 tap 实际收到的 Fn FlagsChanged 计数而不误触发录音。
    if ctx.probe_capture_active.load(Ordering::Relaxed)
        && event_type == MAC_EVENT_FLAGS_CHANGED
        && is_mac_fn_keycode(keycode)
    {
        ctx.probe_fn_events_seen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut d) = ctx.diagnostics.lock() {
            d.last_event_unix_ms = Some(now_unix_ms());
            d.last_event_summary = format!(
                "[自测回环] Tap 收到 FlagsChanged kc={keycode} secFn={}",
                u8::from((flags & MAC_FLAG_SECONDARY_FN) != 0)
            );
        }
        return event;
    }

    if let Some(decoded) = ctx.decoder.decode(event_type, keycode, flags, at_ms) {
        if let Ok(mut d) = ctx.diagnostics.lock() {
            d.last_event_unix_ms = Some(now_unix_ms());
            d.last_event_summary = decoded.summary;
            d.fn_lock_inverted_detected = decoded.fn_lock_inverted;
        }
        let _ = ctx.tx.send(decoded.event);
    }

    event
}

struct MacosTapGuard {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    probe_capture_active: Arc<AtomicBool>,
    probe_fn_events_seen: Arc<AtomicU64>,
}

impl PlatformGuard for MacosTapGuard {
    fn probe_os_synthetic_fn(&self) -> SyntheticTapLoopback {
        if !is_accessibility_trusted() {
            return SyntheticTapLoopback {
                attempted: false,
                received: false,
                detail: "跳过系统级 CGEventPost 合成回环：当前未授辅助功能权限（AXIsProcessTrusted=false），系统拒绝向 HID 注入事件。".to_owned(),
            };
        }
        self.probe_fn_events_seen.store(0, Ordering::SeqCst);
        self.probe_capture_active.store(true, Ordering::SeqCst);

        let posted = post_synthetic_fn_flags_changed(true)
            && {
                thread::sleep(Duration::from_millis(30));
                post_synthetic_fn_flags_changed(false)
            };

        let mut seen = 0u64;
        if posted {
            let deadline = Instant::now() + Duration::from_millis(350);
            while Instant::now() < deadline {
                seen = self.probe_fn_events_seen.load(Ordering::SeqCst);
                if seen >= 2 {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
        }
        self.probe_capture_active.store(false, Ordering::SeqCst);

        if !posted {
            return SyntheticTapLoopback {
                attempted: true,
                received: false,
                detail: "CGEventCreate/CGEventPost 构造合成 Fn FlagsChanged 失败。".to_owned(),
            };
        }
        if seen > 0 {
            SyntheticTapLoopback {
                attempted: true,
                received: true,
                detail: format!(
                    "系统级合成 Fn FlagsChanged 已送出，本进程 CGEventTap 实测收到 {seen} 次回调。"
                ),
            }
        } else {
            SyntheticTapLoopback {
                attempted: true,
                received: false,
                detail: "已通过 CGEventPost 发送合成 Fn FlagsChanged，但 350ms 内本进程 CGEventTap 未收到回调（macOS 可能屏蔽合成 SecondaryFn 或缺输入监控权限）。".to_owned(),
            }
        }
    }
}

fn post_synthetic_fn_flags_changed(pressed: bool) -> bool {
    unsafe {
        let ev = CGEventCreate(std::ptr::null());
        if ev.is_null() {
            return false;
        }
        CGEventSetType(ev, MAC_EVENT_FLAGS_CHANGED);
        CGEventSetIntegerValueField(ev, K_CG_KEYBOARD_EVENT_KEYCODE, MAC_KEYCODE_FN);
        CGEventSetFlags(ev, if pressed { MAC_FLAG_SECONDARY_FN } else { 0 });
        CGEventPost(K_CG_HID_EVENT_TAP, ev);
        CFRelease(ev as *const c_void);
        true
    }
}

impl Drop for MacosTapGuard {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub fn start_listener(
    primary: TriggerKey,
    fallback: TriggerKey,
    tx: mpsc::Sender<RawKeyEvent>,
    started_at: Instant,
    stop_flag: Arc<AtomicBool>,
    diagnostics: Arc<Mutex<HotkeyDiagnostics>>,
) -> (HotkeyBackendStatus, Option<Box<dyn PlatformGuard>>) {
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let stop_thread = Arc::clone(&stop_flag);
    let diag_thread = Arc::clone(&diagnostics);
    let probe_capture_active = Arc::new(AtomicBool::new(false));
    let probe_fn_events_seen = Arc::new(AtomicU64::new(0));
    let probe_capture_cb = Arc::clone(&probe_capture_active);
    let probe_seen_cb = Arc::clone(&probe_fn_events_seen);

    if let Ok(mut d) = diagnostics.lock() {
        d.primary_key = primary;
        d.fallback_key = fallback;
        d.simulated_only = false;
        d.tap_created = false;
        d.tap_running = false;
        d.tap_enabled = false;
        d.last_error = None;
    }

    let spawn_res = thread::Builder::new()
        .name("lexvox-macos-hotkey".into())
        .spawn(move || {
            let mask = (1u64 << MAC_EVENT_KEY_DOWN)
                | (1u64 << MAC_EVENT_KEY_UP)
                | (1u64 << MAC_EVENT_FLAGS_CHANGED);

            let mut ctx = Box::new(TapContext {
                decoder: MacKeyDecoder::new(primary, fallback),
                tx,
                started_at,
                tap_port: std::ptr::null_mut(),
                diagnostics: Arc::clone(&diag_thread),
                probe_capture_active: probe_capture_cb,
                probe_fn_events_seen: probe_seen_cb,
            });
            let ctx_ptr = ctx.as_mut() as *mut TapContext as *mut c_void;

            let tap = unsafe {
                CGEventTapCreate(
                    K_CG_HID_EVENT_TAP,
                    K_CG_HEAD_INSERT_EVENT_TAP,
                    K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                    mask,
                    event_tap_callback,
                    ctx_ptr,
                )
            };

            if tap.is_null() {
                let listen_ok = is_input_monitoring_trusted();
                let ax_ok = is_accessibility_trusted();
                let msg = match (listen_ok, ax_ok) {
                    (false, false) => {
                        "未授予 macOS「输入监控」与「辅助功能」权限，CGEventTap 创建失败，全局热键不可用。"
                            .to_owned()
                    }
                    (false, true) => {
                        "未授予 macOS「输入监控」权限（CGPreflightListenEventAccess=false），CGEventTap 创建失败。"
                            .to_owned()
                    }
                    (true, false) => {
                        "CGEventTap 创建失败（请确认「输入监控」与「辅助功能」已勾选当前版本 LexVox；更新重打包后需先移除旧条目再重新勾选）。"
                            .to_owned()
                    }
                    (true, true) => {
                        "CGEventTapCreate 返回空指针（若刚重新授权，请完全退出并重启 LexVox）。"
                            .to_owned()
                    }
                };
                if let Ok(mut d) = diag_thread.lock() {
                    d.tap_created = false;
                    d.tap_running = false;
                    d.tap_enabled = false;
                    d.last_error = Some(msg.clone());
                }
                let _ = init_tx.send(Err(msg));
                return;
            }

            ctx.tap_port = tap;
            let source = unsafe { CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0) };
            if source.is_null() {
                unsafe { CFRelease(tap as *const c_void) };
                let msg = "创建 CFRunLoopSource 失败。".to_owned();
                if let Ok(mut d) = diag_thread.lock() {
                    d.last_error = Some(msg.clone());
                }
                let _ = init_tx.send(Err(msg));
                return;
            }

            let rl = unsafe { CFRunLoopGetCurrent() };
            let enabled = unsafe {
                CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, true);
                CGEventTapIsEnabled(tap)
            };
            let listen_ok = is_input_monitoring_trusted();
            if let Ok(mut d) = diag_thread.lock() {
                d.tap_created = true;
                d.tap_running = true;
                d.tap_enabled = enabled;
                d.permission_granted = listen_ok;
                d.last_error = if !listen_ok {
                    Some(
                        "CGEventTap 句柄已创建，但系统「输入监控」未授权（CGPreflightListenEventAccess=false），跨应用全局按键会被 macOS 拦截。"
                            .to_owned(),
                    )
                } else if !enabled {
                    Some("CGEventTap 已创建但处于禁用状态，请检查「输入监控」权限。".to_owned())
                } else {
                    None
                };
            }
            let _ = init_tx.send(Ok(()));

            // 关键修复：CFRunLoopRunInMode 必须传入具体模式 kCFRunLoopDefaultMode；
            // 传入伪模式 kCFRunLoopCommonModes 会立刻返回 kCFRunLoopRunFinished(1) 且永不分发任何事件！
            let mut loop_iter: u64 = 0;
            while !stop_thread.load(Ordering::Relaxed) {
                unsafe {
                    CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.1, false);
                }
                loop_iter = loop_iter.saturating_add(1);
                if loop_iter.is_multiple_of(5) {
                    let is_en = unsafe { CGEventTapIsEnabled(tap) };
                    let final_en = if !is_en {
                        unsafe {
                            CGEventTapEnable(tap, true);
                            CGEventTapIsEnabled(tap)
                        }
                    } else {
                        true
                    };
                    let cur_listen_ok = is_input_monitoring_trusted();
                    if let Ok(mut d) = diag_thread.lock() {
                        d.runloop_ticks = loop_iter;
                        d.permission_granted = cur_listen_ok;
                        if !is_en {
                            if final_en {
                                d.reenable_success_count =
                                    d.reenable_success_count.saturating_add(1);
                            } else {
                                d.reenable_failed_count = d.reenable_failed_count.saturating_add(1);
                            }
                        }
                        d.tap_enabled = final_en;
                        d.last_error = if !cur_listen_ok {
                            Some(
                                "CGEventTap 句柄已创建，但系统「输入监控」未授权（CGPreflightListenEventAccess=false），跨应用全局按键会被 macOS 拦截。"
                                    .to_owned(),
                            )
                        } else if !final_en {
                            Some(
                                "检测到 CGEventTap 被禁用且自动重启用失败，请检查系统权限。"
                                    .to_owned(),
                            )
                        } else {
                            None
                        };
                    }
                }
            }

            if let Ok(mut d) = diag_thread.lock() {
                d.tap_running = false;
                d.tap_enabled = false;
            }
            unsafe {
                CGEventTapEnable(tap, false);
                CFRunLoopStop(rl);
                CFRelease(source as *const c_void);
                CFRelease(tap as *const c_void);
            }
            drop(ctx);
        });

    let handle = match spawn_res {
        Ok(h) => h,
        Err(err) => {
            let reason = format!("启动热键线程失败：{err}");
            if let Ok(mut d) = diagnostics.lock() {
                d.last_error = Some(reason.clone());
            }
            return (HotkeyBackendStatus::SimulatedOnly { reason }, None);
        }
    };

    match init_rx.recv() {
        Ok(Ok(())) => {
            let status = {
                let d = diagnostics.lock().unwrap_or_else(|e| e.into_inner());
                if d.is_effectively_active() {
                    HotkeyBackendStatus::Active { primary, fallback }
                } else {
                    HotkeyBackendStatus::PermissionRequired {
                        message: d.last_error.clone().unwrap_or_else(|| {
                            "全局热键监听受限，请确认「输入监控」已授权。".to_owned()
                        }),
                    }
                }
            };
            (
                status,
                Some(Box::new(MacosTapGuard {
                    stop_flag,
                    handle: Some(handle),
                    probe_capture_active,
                    probe_fn_events_seen,
                })),
            )
        }
        Ok(Err(message)) => {
            let _ = handle.join();
            (HotkeyBackendStatus::PermissionRequired { message }, None)
        }
        Err(_) => {
            let _ = handle.join();
            let message = "macOS 热键监听线程未能初始化。".to_owned();
            if let Ok(mut d) = diagnostics.lock() {
                d.last_error = Some(message.clone());
            }
            (HotkeyBackendStatus::PermissionRequired { message }, None)
        }
    }
}
