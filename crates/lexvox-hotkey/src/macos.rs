#![cfg(target_os = "macos")]

use crate::{HotkeyBackendStatus, PlatformGuard, RawKeyEvent, TriggerKey};
use std::{
    ffi::c_void,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Instant,
};

type CGEventTapProxy = *mut c_void;
type CGEventRef = *mut c_void;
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

const K_CG_EVENT_KEY_DOWN: CGEventType = 10;
const K_CG_EVENT_KEY_UP: CGEventType = 11;
const K_CG_EVENT_FLAGS_CHANGED: CGEventType = 12;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: CGEventType = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: CGEventType = 0xFFFF_FFFF;

const K_CG_KEYBOARD_EVENT_KEYCODE: CGEventField = 9;

const K_CG_EVENT_FLAG_MASK_ALTERNATE: CGEventFlags = 0x0008_0000;
const K_CG_EVENT_FLAG_MASK_SECONDARY_FN: CGEventFlags = 0x0080_0000;

const KEYCODE_SPACE: i64 = 49;
const KEYCODE_ESCAPE: i64 = 53;
const KEYCODE_FN: i64 = 63;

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
    fn CGEventGetFlags(event: CGEventRef) -> CGEventFlags;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: CGEventField) -> i64;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;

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
    fn CFRelease(cf: *const c_void);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

struct TapContext {
    primary: TriggerKey,
    fallback: TriggerKey,
    tx: mpsc::Sender<RawKeyEvent>,
    started_at: Instant,
    fn_pressed: bool,
    opt_space_pressed: bool,
    tap_port: CFMachPortRef,
}

impl TapContext {
    fn now_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    fn listens_to(&self, key: TriggerKey) -> bool {
        self.primary == key || self.fallback == key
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
        if !ctx.tap_port.is_null() {
            unsafe { CGEventTapEnable(ctx.tap_port, true) };
        }
        return event;
    }

    let flags = unsafe { CGEventGetFlags(event) };
    let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
    let at_ms = ctx.now_ms();

    match event_type {
        K_CG_EVENT_FLAGS_CHANGED => {
            if ctx.listens_to(TriggerKey::MacFn) {
                let fn_now = (flags & K_CG_EVENT_FLAG_MASK_SECONDARY_FN) != 0;
                // 仅在 Fn 键位本身或 SecondaryFn 修饰变化时发送事件，过滤方向键附带标志。
                if fn_now != ctx.fn_pressed && (keycode == KEYCODE_FN || !fn_now) {
                    ctx.fn_pressed = fn_now;
                    let ev = if fn_now {
                        RawKeyEvent::TriggerDown {
                            key: TriggerKey::MacFn,
                            at_ms,
                        }
                    } else {
                        RawKeyEvent::TriggerUp {
                            key: TriggerKey::MacFn,
                            at_ms,
                        }
                    };
                    let _ = ctx.tx.send(ev);
                }
            }
            // 若在 Option+Space 按下期间提前松开 Option，补发松开防止卡键。
            if ctx.opt_space_pressed && (flags & K_CG_EVENT_FLAG_MASK_ALTERNATE) == 0 {
                ctx.opt_space_pressed = false;
                let _ = ctx.tx.send(RawKeyEvent::TriggerUp {
                    key: TriggerKey::MacOptionSpace,
                    at_ms,
                });
            }
        }
        K_CG_EVENT_KEY_DOWN => {
            if keycode == KEYCODE_ESCAPE {
                let _ = ctx.tx.send(RawKeyEvent::CancelDown { at_ms });
            } else if ctx.listens_to(TriggerKey::MacOptionSpace)
                && keycode == KEYCODE_SPACE
                && (flags & K_CG_EVENT_FLAG_MASK_ALTERNATE) != 0
            {
                ctx.opt_space_pressed = true;
                let _ = ctx.tx.send(RawKeyEvent::TriggerDown {
                    key: TriggerKey::MacOptionSpace,
                    at_ms,
                });
            } else if let Some(f_num) = macos_f_key_number(keycode) {
                let _ = ctx
                    .tx
                    .send(RawKeyEvent::FunctionKeyObserved { f_num, at_ms });
            }
        }
        K_CG_EVENT_KEY_UP if ctx.opt_space_pressed && keycode == KEYCODE_SPACE => {
            ctx.opt_space_pressed = false;
            let _ = ctx.tx.send(RawKeyEvent::TriggerUp {
                key: TriggerKey::MacOptionSpace,
                at_ms,
            });
        }
        _ => {}
    }

    event
}

fn macos_f_key_number(keycode: i64) -> Option<u8> {
    match keycode {
        122 => Some(1),
        120 => Some(2),
        99 => Some(3),
        118 => Some(4),
        96 => Some(5),
        97 => Some(6),
        98 => Some(7),
        100 => Some(8),
        101 => Some(9),
        109 => Some(10),
        103 => Some(11),
        111 => Some(12),
        _ => None,
    }
}

struct MacosTapGuard {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl PlatformGuard for MacosTapGuard {}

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
) -> (HotkeyBackendStatus, Option<Box<dyn PlatformGuard>>) {
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let stop_thread = Arc::clone(&stop_flag);

    let spawn_res = thread::Builder::new()
        .name("lexvox-macos-hotkey".into())
        .spawn(move || {
            let mask = (1u64 << K_CG_EVENT_KEY_DOWN)
                | (1u64 << K_CG_EVENT_KEY_UP)
                | (1u64 << K_CG_EVENT_FLAGS_CHANGED);

            let mut ctx = Box::new(TapContext {
                primary,
                fallback,
                tx,
                started_at,
                fn_pressed: false,
                opt_space_pressed: false,
                tap_port: std::ptr::null_mut(),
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
                let msg = if is_accessibility_trusted() {
                    "无法创建 CGEventTap（请确认已授予「输入监控」权限）。".to_owned()
                } else {
                    "未授予 macOS「辅助功能 / 输入监控」权限，全局热键暂不可用。".to_owned()
                };
                let _ = init_tx.send(Err(msg));
                return;
            }

            ctx.tap_port = tap;
            let source = unsafe { CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0) };
            if source.is_null() {
                unsafe { CFRelease(tap as *const c_void) };
                let _ = init_tx.send(Err("创建 CFRunLoopSource 失败。".to_owned()));
                return;
            }

            let rl = unsafe { CFRunLoopGetCurrent() };
            unsafe {
                CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, true);
            }
            let _ = init_tx.send(Ok(()));

            while !stop_thread.load(Ordering::Relaxed) {
                unsafe {
                    CFRunLoopRunInMode(kCFRunLoopCommonModes, 0.1, false);
                }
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
            return (
                HotkeyBackendStatus::SimulatedOnly {
                    reason: format!("启动热键线程失败：{err}"),
                },
                None,
            );
        }
    };

    match init_rx.recv() {
        Ok(Ok(())) => (
            HotkeyBackendStatus::Active { primary, fallback },
            Some(Box::new(MacosTapGuard {
                stop_flag,
                handle: Some(handle),
            })),
        ),
        Ok(Err(message)) => {
            let _ = handle.join();
            (HotkeyBackendStatus::PermissionRequired { message }, None)
        }
        Err(_) => {
            let _ = handle.join();
            (
                HotkeyBackendStatus::PermissionRequired {
                    message: "macOS 热键监听线程未能初始化。".into(),
                },
                None,
            )
        }
    }
}
