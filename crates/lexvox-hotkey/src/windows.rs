#![cfg(windows)]

//! Windows 全局低级键盘钩子（`WH_KEYBOARD_LL`）实现骨架：监听默认 `Right Ctrl`、备用 `Ctrl+Space` 与 `Esc`。
//! 本棒在 macOS 下经 `x86_64-pc-windows-msvc` 交叉编译检查，真机按键验证留待 Windows 实测。

use crate::{HotkeyBackendStatus, HotkeyDiagnostics, PlatformGuard, RawKeyEvent, TriggerKey};
use std::{
    ffi::c_void,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Instant,
};

type HHOOK = *mut c_void;
type HINSTANCE = *mut c_void;
type HWND = *mut c_void;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;

const WH_KEYBOARD_LL: i32 = 13;
const WM_KEYDOWN: usize = 0x0100;
const WM_KEYUP: usize = 0x0101;
const WM_SYSKEYDOWN: usize = 0x0104;
const WM_SYSKEYUP: usize = 0x0105;
const WM_QUIT: u32 = 0x0012;

const VK_RCONTROL: u32 = 0xA3;
const VK_LCONTROL: u32 = 0xA2;
const VK_SPACE: u32 = 0x20;
const VK_ESCAPE: u32 = 0x1B;

#[repr(C)]
struct KBDLLHOOKSTRUCT {
    vk_code: u32,
    scan_code: u32,
    flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    w_param: WPARAM,
    l_param: LPARAM,
    time: u32,
    pt: POINT,
}

type HOOKPROC = unsafe extern "system" fn(code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT;

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(id_hook: i32, lpfn: HOOKPROC, hmod: HINSTANCE, dw_thread_id: u32)
    -> HHOOK;
    fn UnhookWindowsHookEx(hhk: HHOOK) -> i32;
    fn CallNextHookEx(hhk: HHOOK, n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT;
    fn GetMessageW(
        lp_msg: *mut MSG,
        h_wnd: HWND,
        w_msg_filter_min: u32,
        w_msg_filter_max: u32,
    ) -> i32;
    fn PostThreadMessageW(id_thread: u32, msg: u32, w_param: WPARAM, l_param: LPARAM) -> i32;
    fn GetAsyncKeyState(v_key: i32) -> i16;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

struct HookState {
    primary: TriggerKey,
    fallback: TriggerKey,
    tx: mpsc::Sender<RawKeyEvent>,
    started_at: Instant,
    ctrl_space_pressed: bool,
}

impl HookState {
    fn listens_to(&self, key: TriggerKey) -> bool {
        self.primary == key || self.fallback == key
    }

    fn now_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }
}

static HOOK_STATE: OnceLock<Mutex<Option<HookState>>> = OnceLock::new();

unsafe extern "system" fn ll_keyboard_proc(code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    if code >= 0 && l_param != 0 {
        let kb = unsafe { &*(l_param as *const KBDLLHOOKSTRUCT) };
        let is_down = w_param == WM_KEYDOWN || w_param == WM_SYSKEYDOWN;
        let is_up = w_param == WM_KEYUP || w_param == WM_SYSKEYUP;

        if let Some(lock) = HOOK_STATE.get()
            && let Ok(mut guard) = lock.lock()
            && let Some(state) = guard.as_mut()
        {
            let at_ms = state.now_ms();
            if kb.vk_code == VK_ESCAPE && is_down {
                let _ = state.tx.send(RawKeyEvent::CancelDown { at_ms });
            } else if kb.vk_code == VK_RCONTROL && state.listens_to(TriggerKey::WinRightCtrl) {
                if is_down {
                    let _ = state.tx.send(RawKeyEvent::TriggerDown {
                        key: TriggerKey::WinRightCtrl,
                        at_ms,
                    });
                } else if is_up {
                    let _ = state.tx.send(RawKeyEvent::TriggerUp {
                        key: TriggerKey::WinRightCtrl,
                        at_ms,
                    });
                }
            } else if kb.vk_code == VK_SPACE && state.listens_to(TriggerKey::WinCtrlSpace) {
                let ctrl_held = unsafe {
                    (GetAsyncKeyState(VK_LCONTROL as i32) as u16 & 0x8000) != 0
                        || (GetAsyncKeyState(VK_RCONTROL as i32) as u16 & 0x8000) != 0
                };
                if is_down && ctrl_held {
                    state.ctrl_space_pressed = true;
                    let _ = state.tx.send(RawKeyEvent::TriggerDown {
                        key: TriggerKey::WinCtrlSpace,
                        at_ms,
                    });
                } else if is_up && state.ctrl_space_pressed {
                    state.ctrl_space_pressed = false;
                    let _ = state.tx.send(RawKeyEvent::TriggerUp {
                        key: TriggerKey::WinCtrlSpace,
                        at_ms,
                    });
                }
            }
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, w_param, l_param) }
}

struct WinHookGuard {
    stop_flag: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    handle: Option<JoinHandle<()>>,
}

impl PlatformGuard for WinHookGuard {}

impl Drop for WinHookGuard {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let tid = self.thread_id.load(Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        if let Some(lock) = HOOK_STATE.get()
            && let Ok(mut guard) = lock.lock()
        {
            *guard = None;
        }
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
    event_log_path: Option<std::path::PathBuf>,
) -> (HotkeyBackendStatus, Option<Box<dyn PlatformGuard>>) {
    if let Ok(mut d) = diagnostics.lock() {
        d.primary_key = primary;
        d.fallback_key = fallback;
        d.simulated_only = false;
        d.tap_placement = "WH_KEYBOARD_LL".to_owned();
        d.event_mask_desc = "WM_KEYDOWN|WM_KEYUP|WM_SYSKEYDOWN|WM_SYSKEYUP".to_owned();
        d.runloop_add_mode = "Win32 GetMessageW".to_owned();
        d.runloop_run_mode = "Win32 GetMessageW".to_owned();
        d.event_log_path = event_log_path.as_ref().map(|p| p.display().to_string());
        d.tap_created = false;
        d.tap_running = false;
        d.tap_enabled = false;
        d.last_error = None;
    }
    let lock = HOOK_STATE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(HookState {
            primary,
            fallback,
            tx,
            started_at,
            ctrl_space_pressed: false,
        });
    }

    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
    let thread_id = Arc::new(AtomicU32::new(0));
    let thread_id_bg = Arc::clone(&thread_id);
    let stop_bg = Arc::clone(&stop_flag);
    let diag_bg = Arc::clone(&diagnostics);

    let spawn_res = thread::Builder::new()
        .name("lexvox-win-hotkey".into())
        .spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            thread_id_bg.store(tid, Ordering::SeqCst);
            let hook = unsafe {
                SetWindowsHookExW(WH_KEYBOARD_LL, ll_keyboard_proc, std::ptr::null_mut(), 0)
            };
            if hook.is_null() {
                let msg = "SetWindowsHookExW(WH_KEYBOARD_LL) 注册失败。".to_owned();
                if let Ok(mut d) = diag_bg.lock() {
                    d.last_error = Some(msg.clone());
                }
                let _ = init_tx.send(Err(msg));
                return;
            }
            if let Ok(mut d) = diag_bg.lock() {
                d.tap_created = true;
                d.tap_running = true;
                d.tap_enabled = true;
                d.permission_granted = true;
                d.last_error = None;
            }
            let _ = init_tx.send(Ok(()));

            let mut msg = MSG {
                hwnd: std::ptr::null_mut(),
                message: 0,
                w_param: 0,
                l_param: 0,
                time: 0,
                pt: POINT { x: 0, y: 0 },
            };
            while !stop_bg.load(Ordering::Relaxed) {
                let res = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                if res <= 0 {
                    break;
                }
            }
            if let Ok(mut d) = diag_bg.lock() {
                d.tap_running = false;
                d.tap_enabled = false;
            }
            unsafe {
                UnhookWindowsHookEx(hook);
            }
        });

    let handle = match spawn_res {
        Ok(h) => h,
        Err(err) => {
            return (
                HotkeyBackendStatus::SimulatedOnly {
                    reason: format!("启动 Windows 热键线程失败：{err}"),
                },
                None,
            );
        }
    };

    match init_rx.recv() {
        Ok(Ok(())) => (
            HotkeyBackendStatus::Active { primary, fallback },
            Some(Box::new(WinHookGuard {
                stop_flag,
                thread_id,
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
                    message: "Windows 热键线程初始化异常。".into(),
                },
                None,
            )
        }
    }
}
