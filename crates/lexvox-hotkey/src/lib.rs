//! 全局热键监听、触发状态机、首次键盘检测接口、原始事件诊断与模拟触发入口（spec §2）。
//!
//! - macOS：通过 `CGEventTap`（`CFRunLoopAddSource` 与 `CFRunLoopRunInMode` 统一使用 `kCFRunLoopDefaultMode`）
//!   监听默认 `Fn / Globe`、备用键 `Option + Space` / `Right Option` 与 `Esc` 取消；回调内零阻塞锁、零磁盘 I/O，
//!   原始事件经有界通道落盘至本地 `hotkey-events.log`（仅记录类型/keycode/修饰标志/时间戳，不含录音与转写内容）。
//! - Windows：通过 `WH_KEYBOARD_LL` 监听默认 `Right Ctrl` 及备用键 `Ctrl + Space`（及 `Esc` 取消），
//!   严格隔离在 `#[cfg(windows)]` 下支持交叉编译检查。
//! - 无权限或无真机按键的自动化环境可通过 [`SimulatedTrigger`] 与应用内合成 Fn 自测走同一解码器、状态机与事件总线验证链路。

pub mod decoder;
mod macos;
mod probe;
mod state;
mod windows;

pub use decoder::{
    DecodedMacEvent, MAC_EVENT_FLAGS_CHANGED, MAC_EVENT_KEY_DOWN, MAC_EVENT_KEY_UP,
    MAC_EVENT_TAP_DISABLED_BY_TIMEOUT, MAC_EVENT_TAP_DISABLED_BY_USER_INPUT, MAC_FLAG_ALTERNATE,
    MAC_FLAG_SECONDARY_FN, MAC_KEYCODE_ESCAPE, MAC_KEYCODE_FN, MAC_KEYCODE_GLOBE,
    MAC_KEYCODE_RIGHT_OPTION, MAC_KEYCODE_SPACE, MacKeyDecoder, is_mac_fn_keycode,
    mac_event_type_name,
};
pub use probe::{KeyboardProbe, ProbeVerdict};
pub use state::{
    ActivationMode, DEFAULT_HOLD_THRESHOLD_MS, PRESS_DEBOUNCE_MS, PipelineBusyState,
    RELEASE_GRACE_MS, RawKeyEvent, STATE_SWITCH_COOLDOWN_MS, TriggerAction, TriggerConfig,
    TriggerKey, TriggerStateMachine,
};

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_EVENT_LOG_BYTES: u64 = 256 * 1024;

pub(crate) fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 原始键盘事件诊断样本（仅记录事件类型、键码、修饰键位标志与时间戳，不含文本与录音）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawKeyEventSample {
    pub seq: u64,
    pub unix_ms: u64,
    pub event_type: u32,
    pub event_type_name: String,
    pub keycode: i64,
    pub flags: u64,
    pub decoded: Option<String>,
}

impl RawKeyEventSample {
    pub fn format_log_line(&self) -> String {
        format!(
            "[{}][seq={}][{}] kc={} flags=0x{:08x} decoded={}\n",
            self.unix_ms,
            self.seq,
            self.event_type_name,
            self.keycode,
            self.flags,
            self.decoded.as_deref().unwrap_or("-")
        )
    }

    pub fn short_summary(&self) -> String {
        match &self.decoded {
            Some(dec) => format!(
                "#{} {} kc={} flags=0x{:x} → {}",
                self.seq, self.event_type_name, self.keycode, self.flags, dec
            ),
            None => format!(
                "#{} {} kc={} flags=0x{:x}",
                self.seq, self.event_type_name, self.keycode, self.flags
            ),
        }
    }
}

/// 写入单行或多行原始事件诊断日志（滚动上限 256 KiB，Unix 收紧为 0600，绝不阻断回调线程）。
pub fn append_event_log_lines(path: &Path, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(meta) = fs::metadata(path)
        && meta.len() > MAX_EVENT_LOG_BYTES
    {
        let rotated = path.with_extension("log.1");
        let _ = fs::rename(path, rotated);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        for line in lines {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// 底层硬件监听状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyBackendStatus {
    /// 平台全局热键监听已激活（同时监听主键与备用键）。
    Active {
        primary: TriggerKey,
        fallback: TriggerKey,
    },
    /// 缺少系统权限或系统禁用，硬件全局热键降级为仅模拟触发可用。
    PermissionRequired { message: String },
    /// 仅模拟模式（例如自动化测试或明确关闭硬件钩子）。
    SimulatedOnly { reason: String },
}

impl HotkeyBackendStatus {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active { .. })
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Active { primary, fallback } => {
                format!(
                    "全局监听已就绪（主键 {}，备用 {}）",
                    primary.label(),
                    fallback.label()
                )
            }
            Self::PermissionRequired { message } => format!("热键监听未就绪：{message}"),
            Self::SimulatedOnly { reason } => format!("模拟触发模式：{reason}"),
        }
    }
}

/// 面向 UI 诊断面板与日志的热键实时诊断快照（不含录音与转写文本）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyDiagnostics {
    pub tap_created: bool,
    pub tap_running: bool,
    pub tap_enabled: bool,
    /// 当前进程是否已获得操作系统全局事件监听权限（macOS `CGPreflightListenEventAccess`）。
    /// 即使 `CGEventTapCreate` 返回非空句柄，缺少该权限时 macOS 仍会拦截跨应用键盘事件。
    pub permission_granted: bool,
    /// Tap 安装位置（如 `kCGHIDEventTap` / `kCGSessionEventTap` / `WH_KEYBOARD_LL`）。
    pub tap_placement: String,
    /// 监听事件掩码描述（如 `0x1c00 (KeyDown|KeyUp|FlagsChanged)`）。
    pub event_mask_desc: String,
    /// `CFRunLoopAddSource` 使用的 mode。
    pub runloop_add_mode: String,
    /// `CFRunLoopRunInMode` 使用的 mode。
    pub runloop_run_mode: String,
    pub runloop_ticks: u64,
    pub disabled_by_timeout_count: u64,
    pub disabled_by_user_input_count: u64,
    pub reenable_success_count: u64,
    pub reenable_failed_count: u64,
    /// 真实 Tap 回调收到的原始 `FlagsChanged` 总数（不含应用内合成自测）。
    pub raw_flags_changed_count: u64,
    /// 真实 Tap 回调收到的原始 `KeyDown` 总数（不含应用内合成自测）。
    pub raw_key_down_count: u64,
    /// 真实 Tap 回调收到的原始 `KeyUp` 总数（不含应用内合成自测）。
    pub raw_key_up_count: u64,
    /// 真实 Tap 回调收到的 Fn / Globe 原始事件计数（keycode 63 / 179）。
    pub fn_event_count: u64,
    /// 真实 Tap 回调解码出的备用键（Option+Space / Right Option / Ctrl+Space）事件计数。
    pub fallback_event_count: u64,
    /// 有界诊断队列满时丢弃的日志样本数（不影响真实按键状态机投递）。
    pub raw_dropped_log_count: u64,
    /// 最近一条原始按键事件样本（事件类型、keycode、修饰标志与时间戳）。
    pub last_raw_event: Option<RawKeyEventSample>,
    /// 原始按键事件诊断日志文件路径。
    pub event_log_path: Option<String>,
    pub last_error: Option<String>,
    pub primary_key: TriggerKey,
    pub fallback_key: TriggerKey,
    pub fn_lock_inverted_detected: bool,
    pub last_event_unix_ms: Option<u64>,
    pub last_event_summary: String,
    pub simulated_only: bool,
}

impl Default for HotkeyDiagnostics {
    fn default() -> Self {
        Self {
            tap_created: false,
            tap_running: false,
            tap_enabled: false,
            permission_granted: false,
            tap_placement: "none".to_owned(),
            event_mask_desc: "none".to_owned(),
            runloop_add_mode: "none".to_owned(),
            runloop_run_mode: "none".to_owned(),
            runloop_ticks: 0,
            disabled_by_timeout_count: 0,
            disabled_by_user_input_count: 0,
            reenable_success_count: 0,
            reenable_failed_count: 0,
            raw_flags_changed_count: 0,
            raw_key_down_count: 0,
            raw_key_up_count: 0,
            fn_event_count: 0,
            fallback_event_count: 0,
            raw_dropped_log_count: 0,
            last_raw_event: None,
            event_log_path: None,
            last_error: None,
            primary_key: TriggerKey::platform_default(),
            fallback_key: TriggerKey::platform_fallback(),
            fn_lock_inverted_detected: false,
            last_event_unix_ms: None,
            last_event_summary: "尚未收到触发键事件".to_owned(),
            simulated_only: false,
        }
    }
}

impl HotkeyDiagnostics {
    pub fn is_effectively_active(&self) -> bool {
        self.tap_created && self.tap_running && self.tap_enabled && self.permission_granted
    }

    pub fn total_raw_events(&self) -> u64 {
        self.raw_flags_changed_count
            .saturating_add(self.raw_key_down_count)
            .saturating_add(self.raw_key_up_count)
    }

    pub fn total_disabled_count(&self) -> u64 {
        self.disabled_by_timeout_count
            .saturating_add(self.disabled_by_user_input_count)
    }

    pub fn tap_state_label(&self) -> &'static str {
        if self.simulated_only {
            "仅模拟模式（未注册系统钩子）"
        } else if self.is_effectively_active() {
            "已建立且运行中"
        } else if self.tap_created && !self.permission_granted {
            "缺输入监控权限（受限句柄）"
        } else if self.tap_created && !self.tap_enabled {
            "已建立但被系统禁用"
        } else {
            "未建立（缺权限或初始化失败）"
        }
    }
}

/// 平台级合成回环自测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntheticTapLoopback {
    pub attempted: bool,
    pub received: bool,
    pub detail: String,
}

/// 应用内合成 Fn `FlagsChanged` 链路自测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntheticFnTestReport {
    pub os_tap_loopback: SyntheticTapLoopback,
    pub decoder_normal_ok: bool,
    pub decoder_fn_lock_ok: bool,
    pub dispatched_to_channel: bool,
    pub summary: String,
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

/// 热键控制器：统一收拢平台全局监听、实时原始事件诊断与模拟触发入口。
pub struct HotkeyController {
    tx: mpsc::Sender<RawKeyEvent>,
    rx: mpsc::Receiver<RawKeyEvent>,
    sim: SimulatedTrigger,
    started_at: Instant,
    simulated_only: bool,
    status: HotkeyBackendStatus,
    diagnostics: Arc<Mutex<HotkeyDiagnostics>>,
    event_log_path: Option<PathBuf>,
    stop_flag: Arc<AtomicBool>,
    guard: Option<Box<dyn PlatformGuard>>,
}

pub(crate) trait PlatformGuard: Send {
    fn probe_os_synthetic_fn(&self) -> SyntheticTapLoopback {
        SyntheticTapLoopback {
            attempted: false,
            received: false,
            detail: "当前平台未实现系统级 CGEventPost 回环探测。".to_owned(),
        }
    }
}

impl HotkeyController {
    /// 启动平台全局热键监听（无本地事件日志文件）。
    pub fn start(primary: TriggerKey, fallback: TriggerKey) -> Self {
        Self::start_with_log(primary, fallback, None)
    }

    /// 启动平台全局热键监听，并可选将原始按键事件（type/keycode/flags/timestamp）滚动落盘至本地诊断文件。
    pub fn start_with_log(
        primary: TriggerKey,
        fallback: TriggerKey,
        event_log_path: Option<PathBuf>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let started_at = Instant::now();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let diagnostics = Arc::new(Mutex::new(HotkeyDiagnostics {
            primary_key: primary,
            fallback_key: fallback,
            event_log_path: event_log_path.as_ref().map(|p| p.display().to_string()),
            ..HotkeyDiagnostics::default()
        }));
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
            Arc::clone(&diagnostics),
            event_log_path.clone(),
        );

        Self {
            tx,
            rx,
            sim,
            started_at,
            simulated_only: false,
            status,
            diagnostics,
            event_log_path,
            stop_flag,
            guard,
        }
    }

    /// 仅启动模拟触发控制器（不注册系统级钩子，适用于单元测试与无硬件自动化冒烟）。
    pub fn simulated_only(primary: TriggerKey, reason: impl Into<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        let started_at = Instant::now();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let reason_str = reason.into();
        let diagnostics = Arc::new(Mutex::new(HotkeyDiagnostics {
            primary_key: primary,
            fallback_key: TriggerKey::platform_fallback(),
            simulated_only: true,
            last_event_summary: format!("模拟触发模式（{reason_str}）"),
            ..HotkeyDiagnostics::default()
        }));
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
            status: HotkeyBackendStatus::SimulatedOnly { reason: reason_str },
            diagnostics,
            event_log_path: None,
            stop_flag,
            guard: None,
        }
    }

    /// 与 `PipelineRuntime` 共享的唯一单调时钟起点，消除热键时间戳与管线轮询时钟偏移。
    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    /// 返回当前原始按键事件诊断日志路径（若已启用）。
    pub fn event_log_path(&self) -> Option<&Path> {
        self.event_log_path.as_deref()
    }

    /// 热重新绑定主键与备用键（或权限变更后重试建立 `CGEventTap`）。
    pub fn rebind(&mut self, primary: TriggerKey, fallback: TriggerKey) -> HotkeyBackendStatus {
        *self.sim.primary.lock().unwrap_or_else(|e| e.into_inner()) = primary;
        if self.simulated_only {
            return self.status.clone();
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        self.guard = None;
        let next_stop = Arc::new(AtomicBool::new(false));
        let (status, guard) = start_platform_listener(
            primary,
            fallback,
            self.tx.clone(),
            self.started_at,
            Arc::clone(&next_stop),
            Arc::clone(&self.diagnostics),
            self.event_log_path.clone(),
        );
        self.stop_flag = next_stop;
        self.status = status.clone();
        self.guard = guard;
        status
    }

    pub fn status(&self) -> &HotkeyBackendStatus {
        &self.status
    }

    /// 返回包含实时 tap 禁用态与系统监听权限的动态状态摘要。
    pub fn live_status(&self) -> HotkeyBackendStatus {
        let diag = self.diagnostics();
        if diag.simulated_only {
            return self.status.clone();
        }
        if diag.is_effectively_active() {
            HotkeyBackendStatus::Active {
                primary: diag.primary_key,
                fallback: diag.fallback_key,
            }
        } else {
            HotkeyBackendStatus::PermissionRequired {
                message: diag
                    .last_error
                    .unwrap_or_else(|| "全局热键监听未激活，请检查输入监控与辅助功能权限。".into()),
            }
        }
    }

    pub fn diagnostics(&self) -> HotkeyDiagnostics {
        self.diagnostics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 执行应用内合成 Fn `FlagsChanged` 链路自测（严格与物理按键计数隔离）：
    /// 1. 若当前 tap 已建成，先探测系统级 `CGEventPost(kCGHIDEventTap)` 合成 Fn 能否被自家 `CGEventTap` 回调收到；
    /// 2. 通过与 `event_tap_callback` 完全相同的 `MacKeyDecoder` 验证正常 Fn 与 FnLock 反转态解码；
    /// 3. 当 `dispatch_to_channel == true` 时，将解码产出的 `TriggerDown`/`TriggerUp` 注入真实热键通道驱动状态机与录音启动。
    pub fn run_synthetic_fn_self_test(&self, dispatch_to_channel: bool) -> SyntheticFnTestReport {
        let os_tap_loopback = if let Some(guard) = self.guard.as_ref() {
            guard.probe_os_synthetic_fn()
        } else {
            SyntheticTapLoopback {
                attempted: false,
                received: false,
                detail: if self.simulated_only {
                    "跳过系统级 CGEventTap 回环：当前为纯模拟触发模式。".to_owned()
                } else {
                    "跳过系统级 CGEventTap 回环：当前 CGEventTap 未建立（缺输入监控/辅助功能权限）。"
                        .to_owned()
                },
            }
        };

        // 验证正常模式 Fn（0 -> 1 -> 0）
        let t0 = self.started_at.elapsed().as_millis() as u64;
        let mut normal_dec = MacKeyDecoder::new(TriggerKey::MacFn, TriggerKey::MacOptionSpace);
        let d_down = normal_dec.decode(
            MAC_EVENT_FLAGS_CHANGED,
            MAC_KEYCODE_FN,
            MAC_FLAG_SECONDARY_FN,
            t0,
        );
        let d_up = normal_dec.decode(MAC_EVENT_FLAGS_CHANGED, MAC_KEYCODE_FN, 0, t0 + 20);
        let decoder_normal_ok = matches!(
            (&d_down, &d_up),
            (
                Some(DecodedMacEvent {
                    event: RawKeyEvent::TriggerDown {
                        key: TriggerKey::MacFn,
                        ..
                    },
                    ..
                }),
                Some(DecodedMacEvent {
                    event: RawKeyEvent::TriggerUp {
                        key: TriggerKey::MacFn,
                        ..
                    },
                    ..
                })
            )
        );

        // 验证 FnLock 反转模式（静息 1，按下 0 -> 松开 1）
        let mut inv_dec = MacKeyDecoder::new(TriggerKey::MacFn, TriggerKey::MacOptionSpace);
        let inv_down = inv_dec.decode(MAC_EVENT_FLAGS_CHANGED, MAC_KEYCODE_FN, 0, t0 + 40);
        let inv_up = inv_dec.decode(
            MAC_EVENT_FLAGS_CHANGED,
            MAC_KEYCODE_FN,
            MAC_FLAG_SECONDARY_FN,
            t0 + 60,
        );
        let decoder_fn_lock_ok = matches!(
            (&inv_down, &inv_up),
            (
                Some(DecodedMacEvent {
                    event: RawKeyEvent::TriggerDown {
                        key: TriggerKey::MacFn,
                        ..
                    },
                    fn_lock_inverted: true,
                    ..
                }),
                Some(DecodedMacEvent {
                    event: RawKeyEvent::TriggerUp {
                        key: TriggerKey::MacFn,
                        ..
                    },
                    fn_lock_inverted: true,
                    ..
                })
            )
        );

        let mut dispatched = false;
        if dispatch_to_channel
            && let (Some(down), Some(up)) = (d_down, d_up)
        {
            let _ = self.tx.send(down.event);
            let _ = self.tx.send(up.event);
            dispatched = true;
            let now_ms = now_unix_ms();
            if let Ok(mut d) = self.diagnostics.lock() {
                d.last_event_unix_ms = Some(now_ms);
                d.last_event_summary =
                    "[合成自测] FlagsChanged kc=63 secFn=1→0 → 已注入真实状态机通道（不计入物理 Fn 计数）"
                        .to_owned();
            }
            if let Some(log_path) = &self.event_log_path {
                append_event_log_lines(
                    log_path,
                    &[format!(
                        "[{now_ms}][SYNTHETIC_SELFTEST] FlagsChanged kc=63 secFn=1->0 decoder_normal={decoder_normal_ok} decoder_fnlock={decoder_fn_lock_ok} os_loopback_attempted={} os_loopback_received={}\n",
                        os_tap_loopback.attempted, os_tap_loopback.received
                    )],
                );
            }
        }

        let summary = format!(
            "解码器(正常Fn={}, FnLock反转={}) · 通道注入={} · 系统Tap回环(尝试={}, 收到={})：{}",
            decoder_normal_ok,
            decoder_fn_lock_ok,
            dispatched,
            os_tap_loopback.attempted,
            os_tap_loopback.received,
            os_tap_loopback.detail
        );

        SyntheticFnTestReport {
            os_tap_loopback,
            decoder_normal_ok,
            decoder_fn_lock_ok,
            dispatched_to_channel: dispatched,
            summary,
        }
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

/// 检查当前进程是否具备系统辅助功能权限（`AXIsProcessTrusted`）。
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

/// 触发系统辅助功能官方授权提示（macOS `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})`）。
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

/// 检查当前进程是否具备 macOS「输入监控」权限（`CGPreflightListenEventAccess`）。
pub fn platform_input_monitoring_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::is_input_monitoring_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// 触发 macOS「输入监控」官方授权提示（`CGRequestListenEventAccess`），并向系统设置登记本应用。
pub fn request_input_monitoring_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::request_input_monitoring_permission()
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
    diagnostics: Arc<Mutex<HotkeyDiagnostics>>,
    event_log_path: Option<PathBuf>,
) -> (HotkeyBackendStatus, Option<Box<dyn PlatformGuard>>) {
    #[cfg(target_os = "macos")]
    {
        macos::start_listener(
            primary,
            fallback,
            tx,
            started_at,
            stop_flag,
            diagnostics,
            event_log_path,
        )
    }
    #[cfg(windows)]
    {
        windows::start_listener(
            primary,
            fallback,
            tx,
            started_at,
            stop_flag,
            diagnostics,
            event_log_path,
        )
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (primary, fallback, tx, started_at, stop_flag, event_log_path);
        let reason = "当前平台未启用原生全局钩子".to_owned();
        if let Ok(mut d) = diagnostics.lock() {
            d.simulated_only = true;
            d.last_error = Some(reason.clone());
        }
        (HotkeyBackendStatus::SimulatedOnly { reason }, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_or_toggle_short_tap_locks_and_second_tap_stops() {
        let mut sm = TriggerStateMachine::new(TriggerConfig::default());
        let key = TriggerKey::platform_default();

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

        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1500 },
                PipelineBusyState::Listening
            ),
            Some(TriggerAction::StopListening)
        );
        assert!(!sm.is_toggle_locked());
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
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerUp { key, at_ms: 1400 },
                PipelineBusyState::Listening
            ),
            None
        );
        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1420 },
                PipelineBusyState::Listening
            ),
            None
        );
        assert_eq!(sm.poll(1500, PipelineBusyState::Listening), None);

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

        assert_eq!(
            sm.on_event(
                RawKeyEvent::TriggerDown { key, at_ms: 1000 },
                PipelineBusyState::Processing
            ),
            None
        );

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

    #[test]
    fn mac_key_decoder_handles_normal_fn_fnlock_inverted_and_ignores_arrow_secondary_fn() {
        let mut dec = MacKeyDecoder::new(TriggerKey::MacFn, TriggerKey::MacOptionSpace);

        assert!(
            dec.decode(MAC_EVENT_FLAGS_CHANGED, 126, MAC_FLAG_SECONDARY_FN, 100)
                .is_none()
        );
        assert!(!dec.is_fn_pressed());

        let down = dec
            .decode(
                MAC_EVENT_FLAGS_CHANGED,
                MAC_KEYCODE_FN,
                MAC_FLAG_SECONDARY_FN,
                200,
            )
            .expect("正常按下 Fn 应解码为 TriggerDown");
        assert_eq!(
            down.event,
            RawKeyEvent::TriggerDown {
                key: TriggerKey::MacFn,
                at_ms: 200
            }
        );
        assert!(!down.fn_lock_inverted);

        let up = dec
            .decode(MAC_EVENT_FLAGS_CHANGED, MAC_KEYCODE_FN, 0, 260)
            .expect("正常松开 Fn 应解码为 TriggerUp");
        assert_eq!(
            up.event,
            RawKeyEvent::TriggerUp {
                key: TriggerKey::MacFn,
                at_ms: 260
            }
        );

        let inv_down = dec
            .decode(MAC_EVENT_FLAGS_CHANGED, MAC_KEYCODE_FN, 0, 500)
            .expect("FnLock 反转按下 Fn 应自适应为 TriggerDown");
        assert_eq!(
            inv_down.event,
            RawKeyEvent::TriggerDown {
                key: TriggerKey::MacFn,
                at_ms: 500
            }
        );
        assert!(inv_down.fn_lock_inverted);
        assert!(dec.is_fn_lock_inverted());

        let inv_up = dec
            .decode(
                MAC_EVENT_FLAGS_CHANGED,
                MAC_KEYCODE_FN,
                MAC_FLAG_SECONDARY_FN,
                620,
            )
            .expect("FnLock 反转松开 Fn 应解码为 TriggerUp");
        assert_eq!(
            inv_up.event,
            RawKeyEvent::TriggerUp {
                key: TriggerKey::MacFn,
                at_ms: 620
            }
        );

        let globe_down = dec
            .decode(
                MAC_EVENT_FLAGS_CHANGED,
                MAC_KEYCODE_GLOBE,
                MAC_FLAG_SECONDARY_FN,
                900,
            )
            .expect("Globe 键恢复正常态应解码为 TriggerDown");
        assert!(!globe_down.fn_lock_inverted);
        let globe_up = dec
            .decode(MAC_EVENT_FLAGS_CHANGED, MAC_KEYCODE_GLOBE, 0, 950)
            .expect("Globe 键松开应解码为 TriggerUp");
        assert!(matches!(
            globe_up.event,
            RawKeyEvent::TriggerUp {
                key: TriggerKey::MacFn,
                ..
            }
        ));
    }

    #[test]
    fn mac_key_decoder_supports_right_option_without_colliding_with_left_option() {
        let mut dec = MacKeyDecoder::new(TriggerKey::MacFn, TriggerKey::MacRightOption);

        // Left Option (keycode 58) 不应触发 Right Option
        assert!(
            dec.decode(MAC_EVENT_FLAGS_CHANGED, 58, MAC_FLAG_ALTERNATE, 100)
                .is_none()
        );

        // Right Option (keycode 61) 按下与松开
        let down = dec
            .decode(
                MAC_EVENT_FLAGS_CHANGED,
                MAC_KEYCODE_RIGHT_OPTION,
                MAC_FLAG_ALTERNATE,
                200,
            )
            .expect("Right Option 按下应解码为 TriggerDown");
        assert_eq!(
            down.event,
            RawKeyEvent::TriggerDown {
                key: TriggerKey::MacRightOption,
                at_ms: 200
            }
        );
        let up = dec
            .decode(MAC_EVENT_FLAGS_CHANGED, MAC_KEYCODE_RIGHT_OPTION, 0, 260)
            .expect("Right Option 松开应解码为 TriggerUp");
        assert_eq!(
            up.event,
            RawKeyEvent::TriggerUp {
                key: TriggerKey::MacRightOption,
                at_ms: 260
            }
        );
    }

    #[test]
    fn synthetic_fn_self_test_dispatches_decoded_events_into_controller_channel() {
        let ctrl = HotkeyController::simulated_only(TriggerKey::MacFn, "合成自测单测");
        let report = ctrl.run_synthetic_fn_self_test(true);
        assert!(report.decoder_normal_ok);
        assert!(report.decoder_fn_lock_ok);
        assert!(report.dispatched_to_channel);
        // 合成自测绝不污染物理 Fn 事件计数
        assert_eq!(ctrl.diagnostics().fn_event_count, 0);

        let ev1 = ctrl
            .recv_timeout(Duration::from_millis(50))
            .expect("通道应收到解码后的 Fn Down");
        let ev2 = ctrl
            .recv_timeout(Duration::from_millis(50))
            .expect("通道应收到解码后的 Fn Up");
        assert!(matches!(
            ev1,
            RawKeyEvent::TriggerDown {
                key: TriggerKey::MacFn,
                ..
            }
        ));
        assert!(matches!(
            ev2,
            RawKeyEvent::TriggerUp {
                key: TriggerKey::MacFn,
                ..
            }
        ));
        assert!(
            ctrl.diagnostics()
                .last_event_summary
                .contains("FlagsChanged")
        );
    }

    #[test]
    fn hotkey_diagnostics_never_reports_active_without_listen_permission() {
        let mut diag = HotkeyDiagnostics {
            tap_created: true,
            tap_running: true,
            tap_enabled: true,
            permission_granted: false,
            ..HotkeyDiagnostics::default()
        };
        assert!(!diag.is_effectively_active());
        assert!(diag.tap_state_label().contains("缺输入监控"));

        diag.permission_granted = true;
        assert!(diag.is_effectively_active());
        assert_eq!(diag.tap_state_label(), "已建立且运行中");
    }

    #[test]
    fn raw_event_sample_formats_structured_diagnostic_log_line() {
        let sample = RawKeyEventSample {
            seq: 7,
            unix_ms: 1_798_600_000_123,
            event_type: MAC_EVENT_FLAGS_CHANGED,
            event_type_name: "FlagsChanged".to_owned(),
            keycode: MAC_KEYCODE_FN,
            flags: MAC_FLAG_SECONDARY_FN,
            decoded: Some("按下 Fn / Globe".to_owned()),
        };
        let line = sample.format_log_line();
        assert!(line.contains("[seq=7][FlagsChanged] kc=63 flags=0x00800000"));
        assert!(line.contains("按下 Fn / Globe"));
        assert!(sample.short_summary().contains("#7 FlagsChanged kc=63"));
    }
}
