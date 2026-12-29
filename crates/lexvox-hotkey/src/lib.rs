//! 全局热键监听、触发状态机、首次键盘检测接口与模拟触发入口（spec §2）。
//!
//! - macOS：通过 `CGEventTap` 监听默认 `Fn / Globe` 及备用键 `Option + Space`（及 `Esc` 取消），
//!   仅在 `#[cfg(target_os = "macos")]` 下链接 CoreGraphics / CoreFoundation / ApplicationServices。
//! - Windows：通过 `WH_KEYBOARD_LL` 监听默认 `Right Ctrl` 及备用键 `Ctrl + Space`（及 `Esc` 取消），
//!   严格隔离在 `#[cfg(windows)]` 下支持交叉编译检查。
//! - 无权限或无真机按键的自动化环境可通过 [`SimulatedTrigger`] 走同一状态机与事件总线验证整条管线。

mod macos;
mod probe;
mod state;
mod windows;

pub use probe::{KeyboardProbe, ProbeVerdict};
pub use state::{
    ActivationMode, DEFAULT_HOLD_THRESHOLD_MS, PRESS_DEBOUNCE_MS, PipelineBusyState,
    RELEASE_GRACE_MS, RawKeyEvent, STATE_SWITCH_COOLDOWN_MS, TriggerAction, TriggerConfig,
    TriggerKey, TriggerStateMachine,
};

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// 底层硬件监听状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyBackendStatus {
    /// 平台全局热键监听已激活（同时监听主键与备用键）。
    Active {
        primary: TriggerKey,
        fallback: TriggerKey,
    },
    /// 缺少系统权限，硬件全局热键降级为仅模拟触发可用。
    PermissionRequired { message: String },
    /// 仅模拟模式（例如自动化测试或明确关闭硬件钩子）。
    SimulatedOnly { reason: String },
}

impl HotkeyBackendStatus {
    pub fn summary(&self) -> String {
        match self {
            Self::Active { primary, fallback } => {
                format!(
                    "全局监听已就绪（主键 {}，备用 {}）",
                    primary.label(),
                    fallback.label()
                )
            }
            Self::PermissionRequired { message } => format!("缺少热键权限：{message}"),
            Self::SimulatedOnly { reason } => format!("模拟触发模式：{reason}"),
        }
    }
}

/// 可克隆的模拟触发句柄（内部 API），向与真实硬件完全一致的事件通道注入按下/松开/点按/取消事件。
#[derive(Clone)]
pub struct SimulatedTrigger {
    tx: mpsc::Sender<RawKeyEvent>,
    primary: Arc<Mutex<TriggerKey>>,
    started_at: Instant,
}

impl SimulatedTrigger {
    fn now_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    fn current_primary(&self) -> TriggerKey {
        *self.primary.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn press(&self) {
        let _ = self.tx.send(RawKeyEvent::TriggerDown {
            key: self.current_primary(),
            at_ms: self.now_ms(),
        });
    }

    pub fn press_key(&self, key: TriggerKey) {
        let _ = self.tx.send(RawKeyEvent::TriggerDown {
            key,
            at_ms: self.now_ms(),
        });
    }

    pub fn release(&self) {
        let _ = self.tx.send(RawKeyEvent::TriggerUp {
            key: self.current_primary(),
            at_ms: self.now_ms(),
        });
    }

    pub fn release_key(&self, key: TriggerKey) {
        let _ = self.tx.send(RawKeyEvent::TriggerUp {
            key,
            at_ms: self.now_ms(),
        });
    }

    /// 模拟短点（切换锁定 / 再次点按停录）。
    pub fn tap(&self) {
        let t = self.now_ms();
        let key = self.current_primary();
        let _ = self.tx.send(RawKeyEvent::TriggerDown { key, at_ms: t });
        let _ = self.tx.send(RawKeyEvent::TriggerUp {
            key,
            at_ms: t + 20,
        });
    }

    /// 模拟 Esc 取消。
    pub fn cancel(&self) {
        let _ = self.tx.send(RawKeyEvent::CancelDown {
            at_ms: self.now_ms(),
        });
    }

    /// 向热键通道注入任意原始按键事件（用于键盘检测与自动化测试）。
    pub fn send_raw(&self, event: RawKeyEvent) {
        let _ = self.tx.send(event);
    }
}

/// 热键控制器：统一收拢平台全局监听与模拟触发入口。
pub struct HotkeyController {
    tx: mpsc::Sender<RawKeyEvent>,
    rx: mpsc::Receiver<RawKeyEvent>,
    sim: SimulatedTrigger,
    started_at: Instant,
    simulated_only: bool,
    status: HotkeyBackendStatus,
    stop_flag: Arc<AtomicBool>,
    _guard: Option<Box<dyn PlatformGuard>>,
}

pub(crate) trait PlatformGuard: Send {}

impl HotkeyController {
    /// 启动平台全局热键监听（若系统未授权限则优雅降级为 `PermissionRequired`，仍保留模拟触发能力）。
    pub fn start(primary: TriggerKey, fallback: TriggerKey) -> Self {
        let (tx, rx) = mpsc::channel();
        let started_at = Instant::now();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let sim = SimulatedTrigger {
            tx: tx.clone(),
            primary: Arc::new(Mutex::new(primary)),
            started_at,
        };

        let (status, guard) = start_platform_listener(
            primary,
            fallback,
            tx.clone(),
            started_at,
            Arc::clone(&stop_flag),
        );

        Self {
            tx,
            rx,
            sim,
            started_at,
            simulated_only: false,
            status,
            stop_flag,
            _guard: guard,
        }
    }

    /// 仅启动模拟触发控制器（不注册系统级钩子，适用于单元测试与无硬件自动化冒烟）。
    pub fn simulated_only(primary: TriggerKey, reason: impl Into<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        let started_at = Instant::now();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let sim = SimulatedTrigger {
            tx: tx.clone(),
            primary: Arc::new(Mutex::new(primary)),
            started_at,
        };
        Self {
            tx,
            rx,
            sim,
            started_at,
            simulated_only: true,
            status: HotkeyBackendStatus::SimulatedOnly {
                reason: reason.into(),
            },
            stop_flag,
            _guard: None,
        }
    }

    /// 热重新绑定主键与备用键（停掉旧平台钩子并按新键位重启监听，设置页改键后立即生效）。
    pub fn rebind(&mut self, primary: TriggerKey, fallback: TriggerKey) -> HotkeyBackendStatus {
        *self.sim.primary.lock().unwrap_or_else(|e| e.into_inner()) = primary;
        if self.simulated_only {
            return self.status.clone();
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        self._guard = None;
        let next_stop = Arc::new(AtomicBool::new(false));
        let (status, guard) = start_platform_listener(
            primary,
            fallback,
            self.tx.clone(),
            self.started_at,
            Arc::clone(&next_stop),
        );
        self.stop_flag = next_stop;
        self.status = status.clone();
        self._guard = guard;
        status
    }

    pub fn status(&self) -> &HotkeyBackendStatus {
        &self.status
    }

    pub fn simulator(&self) -> SimulatedTrigger {
        self.sim.clone()
    }

    pub fn try_recv(&self) -> Option<RawKeyEvent> {
        self.rx.try_recv().ok()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<RawKeyEvent> {
        self.rx.recv_timeout(timeout).ok()
    }
}

impl Drop for HotkeyController {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

/// 检查当前进程是否具备全局按键监听所需的系统辅助功能权限。
pub fn platform_accessibility_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::is_accessibility_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

fn start_platform_listener(
    primary: TriggerKey,
    fallback: TriggerKey,
    tx: mpsc::Sender<RawKeyEvent>,
    started_at: Instant,
    stop_flag: Arc<AtomicBool>,
) -> (HotkeyBackendStatus, Option<Box<dyn PlatformGuard>>) {
    #[cfg(target_os = "macos")]
    {
        macos::start_listener(primary, fallback, tx, started_at, stop_flag)
    }
    #[cfg(windows)]
    {
        windows::start_listener(primary, fallback, tx, started_at, stop_flag)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (primary, fallback, tx, started_at, stop_flag);
        (
            HotkeyBackendStatus::SimulatedOnly {
                reason: "当前平台未启用原生全局钩子".into(),
            },
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_or_toggle_short_tap_locks_and_second_tap_stops() {
        let mut sm = TriggerStateMachine::new(TriggerConfig::default());
        let key = TriggerKey::platform_default();

        // 首次短按（100ms < 300ms）-> 开始聆听并进入锁定态
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1000 },
                PipelineBusyState::Idle
            ),
            Some(TriggerAction::StartListening)
        );
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerUp { key, at_ms: 1100 },
                PipelineBusyState::Listening
            ),
            None
        );
        assert!(sm.is_toggle_locked());

        // 再次点按 -> 停止聆听
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1500 },
                PipelineBusyState::Listening
            ),
            Some(TriggerAction::StopListening)
        );
        assert!(!sm.is_toggle_locked());
        // 停止后的松开不应误触发
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerUp { key, at_ms: 1540 },
                PipelineBusyState::Idle
            ),
            None
        );
    }

    #[test]
    fn hold_or_toggle_long_press_stops_after_release_grace_and_absorbs_bounce() {
        let mut sm = TriggerStateMachine::new(TriggerConfig::default());
        let key = TriggerKey::MacFn;

        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1000 },
                PipelineBusyState::Idle
            ),
            Some(TriggerAction::StartListening)
        );
        // 长按 400ms 后松开 -> 进入 50ms 松开宽限期
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerUp { key, at_ms: 1400 },
                PipelineBusyState::Listening
            ),
            None
        );
        // 宽限期内出现系统按键回弹 Down -> 吸收抖动，不停止
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1420 },
                PipelineBusyState::Listening
            ),
            None
        );
        assert_eq!(sm.poll(1500, PipelineBusyState::Listening), None);

        // 真正松开并渡过 50ms 宽限期 -> 触发 StopListening
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerUp { key, at_ms: 1600 },
                PipelineBusyState::Listening
            ),
            None
        );
        assert_eq!(sm.poll(1649, PipelineBusyState::Listening), None);
        assert_eq!(
            sm.poll(1650, PipelineBusyState::Listening),
            Some(TriggerAction::StopListening)
        );
    }

    #[test]
    fn busy_processing_and_cooldown_debounce_duplicate_triggers() {
        let mut sm = TriggerStateMachine::new(TriggerConfig::default());
        let key = TriggerKey::MacOptionSpace;

        // 忙碌（处理中）时按下被忽略
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1000 },
                PipelineBusyState::Processing
            ),
            None
        );

        // 正常开始 -> 立即取消 -> 冷却窗口 80ms 内重复按下被防抖忽略
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 2000 },
                PipelineBusyState::Idle
            ),
            Some(TriggerAction::StartListening)
        );
        assert_eq!(
            sm.on_event(
                RawKeyEvent::CancelDown { at_ms: 2100 },
                PipelineBusyState::Listening
            ),
            Some(TriggerAction::CancelListening)
        );
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 2150 },
                PipelineBusyState::Idle
            ),
            None
        );
        // 过冷却窗口后恢复响应
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 2200 },
                PipelineBusyState::Idle
            ),
            Some(TriggerAction::StartListening)
        );
    }

    #[test]
    fn keyboard_probe_detects_fn_pass_fn_lock_and_timeout_fallback() {
        let mut probe_ok =
            KeyboardProbe::new(TriggerKey::MacFn, TriggerKey::MacOptionSpace, 0, 5000);
        probe_ok.feed(&RawKeyEvent::TriggerDown {
            key: TriggerKey::MacFn,
            at_ms: 400,
        });
        assert_eq!(
            probe_ok.evaluate(500),
            ProbeVerdict::Passed {
                key: TriggerKey::MacFn
            }
        );

        let mut probe_lock =
            KeyboardProbe::new(TriggerKey::MacFn, TriggerKey::MacOptionSpace, 0, 5000);
        probe_lock.feed(&RawKeyEvent::FunctionKeyObserved {
            f_num: 1,
            at_ms: 800,
        });
        assert!(matches!(
            probe_lock.evaluate(900),
            ProbeVerdict::FnLockSuspected {
                fallback: TriggerKey::MacOptionSpace
            }
        ));

        let probe_timeout =
            KeyboardProbe::new(TriggerKey::MacFn, TriggerKey::MacOptionSpace, 0, 5000);
        assert_eq!(probe_timeout.evaluate(2000), ProbeVerdict::Pending);
        assert!(matches!(
            probe_timeout.evaluate(5000),
            ProbeVerdict::NoEventFallbackRecommended {
                fallback: TriggerKey::MacOptionSpace,
                ..
            }
        ));
    }

    #[test]
    fn simulated_trigger_feeds_controller_channel() {
        let ctrl = HotkeyController::simulated_only(TriggerKey::platform_default(), "单元测试");
        let sim = ctrl.simulator();
        sim.tap();
        let ev1 = ctrl
            .recv_timeout(Duration::from_millis(50))
            .expect("应收到按下事件");
        let ev2 = ctrl
            .recv_timeout(Duration::from_millis(50))
            .expect("应收到松开事件");
        assert!(matches!(ev1, RawKeyEvent::TriggerDown { .. }));
        assert!(matches!(ev2, RawKeyEvent::TriggerUp { .. }));
    }
}
