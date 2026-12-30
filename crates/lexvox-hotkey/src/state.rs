/// 平台触发键定义（spec §2.1–§2.3）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TriggerKey {
    /// macOS 默认主键：Fn / 🌐 地球键（仅苹果自家键盘可发系统事件）。
    MacFn,
    /// macOS 默认备用键：Option + Space。
    MacOptionSpace,
    /// macOS 单键备选：Right Option（标准 HID 修饰键，不受 Globe/表情面板拦截）。
    MacRightOption,
    /// Windows 默认主键：Right Ctrl（标准 HID 事件）。
    WinRightCtrl,
    /// Windows 可选备用键：Ctrl + Space（注意可能与中文输入法冲突）。
    WinCtrlSpace,
}

impl TriggerKey {
    pub fn platform_default() -> Self {
        if cfg!(windows) {
            Self::WinRightCtrl
        } else {
            Self::MacFn
        }
    }

    pub fn platform_fallback() -> Self {
        if cfg!(windows) {
            Self::WinCtrlSpace
        } else {
            Self::MacOptionSpace
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MacFn => "Fn / Globe",
            Self::MacOptionSpace => "Option + Space",
            Self::MacRightOption => "Right Option",
            Self::WinRightCtrl => "Right Ctrl",
            Self::WinCtrlSpace => "Ctrl + Space",
        }
    }

    /// 当前编译平台可选的触发键预设列表（macOS: Fn / Option+Space / Right Option；Windows: Right Ctrl / Ctrl+Space）。
    pub fn platform_presets() -> &'static [Self] {
        if cfg!(windows) {
            &[Self::WinRightCtrl, Self::WinCtrlSpace]
        } else {
            &[Self::MacFn, Self::MacOptionSpace, Self::MacRightOption]
        }
    }
}

/// 激活方式（spec §2.3 第 3 点：默认 Hold-or-Toggle 300ms）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivationMode {
    PushToTalk,
    Toggle,
    HoldOrToggle { hold_threshold_ms: u64 },
}

/// Hold-or-Toggle 长短按分界阈值：300ms（spec §2.3，Handy 实证）。
pub const DEFAULT_HOLD_THRESHOLD_MS: u64 = 300;
/// 按下防抖窗口：30ms（spec §2.3，Handy 实证）。
pub const PRESS_DEBOUNCE_MS: u64 = 30;
/// 松开宽限期：50ms（spec §2.3，Handy 实证，吸收自动重复与按键回弹）。
pub const RELEASE_GRACE_MS: u64 = 50;
/// 状态切换冷却防抖窗口：80ms（防止刚停录瞬间误二次触发）。
pub const STATE_SWITCH_COOLDOWN_MS: u64 = 80;

impl Default for ActivationMode {
    fn default() -> Self {
        Self::HoldOrToggle {
            hold_threshold_ms: DEFAULT_HOLD_THRESHOLD_MS,
        }
    }
}

/// 状态机参数配置（V2 以内置常量为主，V4 接入设置页持久化）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerConfig {
    pub mode: ActivationMode,
    pub press_debounce_ms: u64,
    pub release_grace_ms: u64,
    pub state_switch_cooldown_ms: u64,
}

impl Default for TriggerConfig {
    fn default() -> Self {
        Self {
            mode: ActivationMode::default(),
            press_debounce_ms: PRESS_DEBOUNCE_MS,
            release_grace_ms: RELEASE_GRACE_MS,
            state_switch_cooldown_ms: STATE_SWITCH_COOLDOWN_MS,
        }
    }
}

/// 底层原始键盘事件（真实钩子与模拟触发共用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RawKeyEvent {
    TriggerDown { key: TriggerKey, at_ms: u64 },
    TriggerUp { key: TriggerKey, at_ms: u64 },
    CancelDown { at_ms: u64 },
    FunctionKeyObserved { f_num: u8, at_ms: u64 },
}

/// 上层识别管线忙碌状态，供热键状态机防重复触发。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineBusyState {
    Idle,
    Listening,
    Processing,
}

/// 状态机输出动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerAction {
    StartListening,
    StopListening,
    CancelListening,
}

/// 纯逻辑触发状态机（无线程与系统调用，可确定性单测）。
#[derive(Clone, Debug)]
pub struct TriggerStateMachine {
    cfg: TriggerConfig,
    key_down: bool,
    down_at_ms: Option<u64>,
    last_down_ms: Option<u64>,
    last_stop_ms: Option<u64>,
    toggle_locked: bool,
    pending_release_at_ms: Option<u64>,
    suppress_next_up: bool,
}

impl TriggerStateMachine {
    pub fn new(cfg: TriggerConfig) -> Self {
        Self {
            cfg,
            key_down: false,
            down_at_ms: None,
            last_down_ms: None,
            last_stop_ms: None,
            toggle_locked: false,
            pending_release_at_ms: None,
            suppress_next_up: false,
        }
    }

    pub fn config(&self) -> TriggerConfig {
        self.cfg
    }

    /// 热更新触发模式与防抖参数（设置页改激活方式或长按判定时间后立即生效）。
    pub fn set_config(&mut self, cfg: TriggerConfig) {
        self.cfg = cfg;
        if matches!(cfg.mode, ActivationMode::PushToTalk) {
            self.toggle_locked = false;
        }
    }

    pub fn is_toggle_locked(&self) -> bool {
        self.toggle_locked
    }

    /// 外部停止（如超时硬顶、无声自动停或设备出错）后复位内部锁定状态。
    pub fn reset_to_idle(&mut self, now_ms: u64) {
        self.key_down = false;
        self.down_at_ms = None;
        self.toggle_locked = false;
        self.pending_release_at_ms = None;
        self.suppress_next_up = false;
        self.last_stop_ms = Some(now_ms);
    }

    pub fn on_event(
        &mut self,
        event: RawKeyEvent,
        busy: PipelineBusyState,
    ) -> Option<TriggerAction> {
        match event {
            RawKeyEvent::FunctionKeyObserved { .. } => None,
            RawKeyEvent::CancelDown { at_ms } => {
                if busy == PipelineBusyState::Listening {
                    self.reset_to_idle(at_ms);
                    Some(TriggerAction::CancelListening)
                } else {
                    None
                }
            }
            RawKeyEvent::TriggerDown { at_ms, .. } => self.handle_down(at_ms, busy),
            RawKeyEvent::TriggerUp { at_ms, .. } => self.handle_up(at_ms, busy),
        }
    }

    /// 推进松开宽限期定时器（按单调毫秒时钟调用）。
    pub fn poll(&mut self, now_ms: u64, busy: PipelineBusyState) -> Option<TriggerAction> {
        let pending = self.pending_release_at_ms?;
        if busy != PipelineBusyState::Listening {
            self.pending_release_at_ms = None;
            return None;
        }
        if now_ms.saturating_sub(pending) >= self.cfg.release_grace_ms {
            self.pending_release_at_ms = None;
            self.key_down = false;
            self.down_at_ms = None;
            self.toggle_locked = false;
            self.last_stop_ms = Some(now_ms);
            return Some(TriggerAction::StopListening);
        }
        None
    }

    fn handle_down(&mut self, at_ms: u64, busy: PipelineBusyState) -> Option<TriggerAction> {
        // 若正在松开宽限期内收到回弹按下，则吸收抖动，继续保持按住录音。
        if let Some(pending) = self.pending_release_at_ms
            && at_ms.saturating_sub(pending) < self.cfg.release_grace_ms
        {
            self.pending_release_at_ms = None;
            self.key_down = true;
            return None;
        }

        // 忙碌（正在定稿处理）期间忽略重复触发。
        if busy == PipelineBusyState::Processing {
            return None;
        }

        // 过滤系统自动重复键事件（已按下状态再次收到 Down）。
        if self.key_down {
            return None;
        }

        // 按下防抖窗口（30ms）。
        if let Some(prev) = self.last_down_ms
            && at_ms.saturating_sub(prev) < self.cfg.press_debounce_ms
        {
            return None;
        }

        self.last_down_ms = Some(at_ms);

        match busy {
            PipelineBusyState::Idle => {
                // 状态切换冷却窗口（80ms）：防止刚停录立刻误开新会话。
                if let Some(stopped) = self.last_stop_ms
                    && at_ms.saturating_sub(stopped) < self.cfg.state_switch_cooldown_ms
                {
                    return None;
                }
                self.key_down = true;
                self.down_at_ms = Some(at_ms);
                self.toggle_locked = matches!(self.cfg.mode, ActivationMode::Toggle);
                self.suppress_next_up = false;
                Some(TriggerAction::StartListening)
            }
            PipelineBusyState::Listening => {
                // 处于锁定录音或 Toggle 模式时，再次按下立即停录。
                if self.toggle_locked || matches!(self.cfg.mode, ActivationMode::Toggle) {
                    self.key_down = true;
                    self.toggle_locked = false;
                    self.down_at_ms = None;
                    self.pending_release_at_ms = None;
                    self.suppress_next_up = true;
                    self.last_stop_ms = Some(at_ms);
                    Some(TriggerAction::StopListening)
                } else {
                    self.key_down = true;
                    None
                }
            }
            PipelineBusyState::Processing => None,
        }
    }

    fn handle_up(&mut self, at_ms: u64, busy: PipelineBusyState) -> Option<TriggerAction> {
        self.key_down = false;
        if self.suppress_next_up {
            self.suppress_next_up = false;
            return None;
        }
        if busy != PipelineBusyState::Listening {
            self.down_at_ms = None;
            self.pending_release_at_ms = None;
            return None;
        }

        match self.cfg.mode {
            ActivationMode::Toggle => None,
            ActivationMode::PushToTalk => {
                if self.cfg.release_grace_ms == 0 {
                    self.down_at_ms = None;
                    self.last_stop_ms = Some(at_ms);
                    Some(TriggerAction::StopListening)
                } else {
                    self.pending_release_at_ms = Some(at_ms);
                    None
                }
            }
            ActivationMode::HoldOrToggle { hold_threshold_ms } => {
                let held_ms = self
                    .down_at_ms
                    .map(|t0| at_ms.saturating_sub(t0))
                    .unwrap_or(0);
                if held_ms < hold_threshold_ms {
                    // 短按（<300ms）进入锁定录音态，再点一次停录。
                    self.toggle_locked = true;
                    self.pending_release_at_ms = None;
                    None
                } else if self.cfg.release_grace_ms == 0 {
                    self.down_at_ms = None;
                    self.toggle_locked = false;
                    self.last_stop_ms = Some(at_ms);
                    Some(TriggerAction::StopListening)
                } else {
                    self.pending_release_at_ms = Some(at_ms);
                    None
                }
            }
        }
    }
}
