//! 跨平台可单测的 macOS `CGEvent` 键盘事件解码器（覆盖 Fn / Globe、FnLock 反转、Option+Space、Right Option、Esc、F1–F12）。
//!
//! 本模块无平台 FFI 依赖，供 `macos.rs` 回调实时调用，亦可在 macOS / Windows 交叉检查与单元测试中确定性验证。

use crate::{RawKeyEvent, TriggerKey};

pub const MAC_EVENT_KEY_DOWN: u32 = 10;
pub const MAC_EVENT_KEY_UP: u32 = 11;
pub const MAC_EVENT_FLAGS_CHANGED: u32 = 12;
pub const MAC_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
pub const MAC_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

pub const MAC_FLAG_ALTERNATE: u64 = 0x0008_0000;
pub const MAC_FLAG_SECONDARY_FN: u64 = 0x0080_0000;

pub const MAC_KEYCODE_SPACE: i64 = 49;
pub const MAC_KEYCODE_ESCAPE: i64 = 53;
/// Apple 标准右侧 Option 键码（`kVK_RightOption = 0x3D`）。
pub const MAC_KEYCODE_RIGHT_OPTION: i64 = 61;
/// Apple 标准 Fn 键码（`kVK_Function = 0x3F`）。
pub const MAC_KEYCODE_FN: i64 = 63;
/// 部分新款 Apple 键盘 / Globe 键码。
pub const MAC_KEYCODE_GLOBE: i64 = 179;

pub fn is_mac_fn_keycode(keycode: i64) -> bool {
    keycode == MAC_KEYCODE_FN || keycode == MAC_KEYCODE_GLOBE
}

pub fn mac_event_type_name(event_type: u32) -> &'static str {
    match event_type {
        MAC_EVENT_KEY_DOWN => "KeyDown",
        MAC_EVENT_KEY_UP => "KeyUp",
        MAC_EVENT_FLAGS_CHANGED => "FlagsChanged",
        MAC_EVENT_TAP_DISABLED_BY_TIMEOUT => "TapDisabledByTimeout",
        MAC_EVENT_TAP_DISABLED_BY_USER_INPUT => "TapDisabledByUserInput",
        _ => "Other",
    }
}

pub fn macos_f_key_number(keycode: i64) -> Option<u8> {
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

/// 解码输出（仅包含触发键 / Esc / F1–F12 摘要，绝不记录普通打字内容）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedMacEvent {
    pub event: RawKeyEvent,
    pub summary: String,
    pub fn_lock_inverted: bool,
}

/// macOS `CGEvent` 解码状态机：兼容普通 Fn、FnLock 反转态、Right Option 与 Option+Space，防止方向键误触与卡键。
#[derive(Clone, Debug)]
pub struct MacKeyDecoder {
    primary: TriggerKey,
    fallback: TriggerKey,
    fn_pressed: bool,
    /// 未按下 Fn 时的 `kCGEventFlagMaskSecondaryFn` 静息位：
    /// - `false`：正常模式（按下时 SecondaryFn 0→1，松开时 1→0）；
    /// - `true`：FnLock 反转模式（按下时 SecondaryFn 1→0，松开时 0→1）。
    baseline_secondary_fn: bool,
    right_opt_pressed: bool,
    opt_space_pressed: bool,
}

impl MacKeyDecoder {
    pub fn new(primary: TriggerKey, fallback: TriggerKey) -> Self {
        Self {
            primary,
            fallback,
            fn_pressed: false,
            baseline_secondary_fn: false,
            right_opt_pressed: false,
            opt_space_pressed: false,
        }
    }

    pub fn listens_to(&self, key: TriggerKey) -> bool {
        self.primary == key || self.fallback == key
    }

    pub fn is_fn_lock_inverted(&self) -> bool {
        self.baseline_secondary_fn
    }

    pub fn is_fn_pressed(&self) -> bool {
        self.fn_pressed
    }

    pub fn decode(
        &mut self,
        event_type: u32,
        keycode: i64,
        flags: u64,
        at_ms: u64,
    ) -> Option<DecodedMacEvent> {
        match event_type {
            MAC_EVENT_FLAGS_CHANGED => self.decode_flags_changed(keycode, flags, at_ms),
            MAC_EVENT_KEY_DOWN => self.decode_key_down(keycode, flags, at_ms),
            MAC_EVENT_KEY_UP => self.decode_key_up(keycode, at_ms),
            _ => None,
        }
    }

    fn decode_flags_changed(
        &mut self,
        keycode: i64,
        flags: u64,
        at_ms: u64,
    ) -> Option<DecodedMacEvent> {
        if self.listens_to(TriggerKey::MacFn) {
            let sec_fn = (flags & MAC_FLAG_SECONDARY_FN) != 0;
            let fn_kc = is_mac_fn_keycode(keycode);

            if !self.fn_pressed {
                // 仅接受真正的 Fn/Globe 键码触发按下，过滤方向键/功能键附带的 SecondaryFn 标志。
                if fn_kc {
                    if sec_fn == self.baseline_secondary_fn {
                        // FnLock 状态在闲置期间发生翻转（例如静息位由 0 变为 1，按下 Fn 时变为 0），自动自适应新基线。
                        self.baseline_secondary_fn = !sec_fn;
                    }
                    self.fn_pressed = true;
                    let ev = RawKeyEvent::TriggerDown {
                        key: TriggerKey::MacFn,
                        at_ms,
                    };
                    let mode_tag = if self.baseline_secondary_fn {
                        "FnLock反转"
                    } else {
                        "正常"
                    };
                    return Some(DecodedMacEvent {
                        event: ev,
                        summary: format!(
                            "FlagsChanged kc={keycode} secFn={} ({mode_tag}) → 按下 Fn / Globe",
                            u8::from(sec_fn)
                        ),
                        fn_lock_inverted: self.baseline_secondary_fn,
                    });
                }
            } else if sec_fn == self.baseline_secondary_fn {
                // 已按下态一旦 SecondaryFn 回到静息基线即释放（兼容释放事件 keycode 为 63/179 或 0），绝不卡键。
                self.fn_pressed = false;
                let ev = RawKeyEvent::TriggerUp {
                    key: TriggerKey::MacFn,
                    at_ms,
                };
                let mode_tag = if self.baseline_secondary_fn {
                    "FnLock反转"
                } else {
                    "正常"
                };
                return Some(DecodedMacEvent {
                    event: ev,
                    summary: format!(
                        "FlagsChanged kc={keycode} secFn={} ({mode_tag}) → 松开 Fn / Globe",
                        u8::from(sec_fn)
                    ),
                    fn_lock_inverted: self.baseline_secondary_fn,
                });
            }
        }

        // Right Option（keycode 61，标准 HID 单键修饰，不受 Globe 面板拦截）
        if self.listens_to(TriggerKey::MacRightOption) {
            let alt_now = (flags & MAC_FLAG_ALTERNATE) != 0;
            if !self.right_opt_pressed && keycode == MAC_KEYCODE_RIGHT_OPTION && alt_now {
                self.right_opt_pressed = true;
                return Some(DecodedMacEvent {
                    event: RawKeyEvent::TriggerDown {
                        key: TriggerKey::MacRightOption,
                        at_ms,
                    },
                    summary: format!("FlagsChanged kc={keycode} alt=1 → 按下 Right Option"),
                    fn_lock_inverted: self.baseline_secondary_fn,
                });
            } else if self.right_opt_pressed && !alt_now {
                self.right_opt_pressed = false;
                return Some(DecodedMacEvent {
                    event: RawKeyEvent::TriggerUp {
                        key: TriggerKey::MacRightOption,
                        at_ms,
                    },
                    summary: format!("FlagsChanged kc={keycode} alt=0 → 松开 Right Option"),
                    fn_lock_inverted: self.baseline_secondary_fn,
                });
            }
        }

        // 若在 Option+Space 按下期间提前松开 Option，补发松开防止卡键。
        if self.opt_space_pressed && (flags & MAC_FLAG_ALTERNATE) == 0 {
            self.opt_space_pressed = false;
            return Some(DecodedMacEvent {
                event: RawKeyEvent::TriggerUp {
                    key: TriggerKey::MacOptionSpace,
                    at_ms,
                },
                summary: format!("FlagsChanged kc={keycode} alt=0 → 松开 Option + Space"),
                fn_lock_inverted: self.baseline_secondary_fn,
            });
        }

        None
    }

    fn decode_key_down(
        &mut self,
        keycode: i64,
        flags: u64,
        at_ms: u64,
    ) -> Option<DecodedMacEvent> {
        if keycode == MAC_KEYCODE_ESCAPE {
            return Some(DecodedMacEvent {
                event: RawKeyEvent::CancelDown { at_ms },
                summary: "KeyDown kc=53 → Esc 取消".to_owned(),
                fn_lock_inverted: self.baseline_secondary_fn,
            });
        }
        if self.listens_to(TriggerKey::MacOptionSpace)
            && keycode == MAC_KEYCODE_SPACE
            && (flags & MAC_FLAG_ALTERNATE) != 0
        {
            self.opt_space_pressed = true;
            return Some(DecodedMacEvent {
                event: RawKeyEvent::TriggerDown {
                    key: TriggerKey::MacOptionSpace,
                    at_ms,
                },
                summary: "KeyDown kc=49 alt=1 → 按下 Option + Space".to_owned(),
                fn_lock_inverted: self.baseline_secondary_fn,
            });
        }
        if let Some(f_num) = macos_f_key_number(keycode) {
            return Some(DecodedMacEvent {
                event: RawKeyEvent::FunctionKeyObserved { f_num, at_ms },
                summary: format!("KeyDown kc={keycode} → 观测到 F{f_num}（用于 FnLock 检测）"),
                fn_lock_inverted: self.baseline_secondary_fn,
            });
        }
        None
    }

    fn decode_key_up(&mut self, keycode: i64, at_ms: u64) -> Option<DecodedMacEvent> {
        if self.opt_space_pressed && keycode == MAC_KEYCODE_SPACE {
            self.opt_space_pressed = false;
            return Some(DecodedMacEvent {
                event: RawKeyEvent::TriggerUp {
                    key: TriggerKey::MacOptionSpace,
                    at_ms,
                },
                summary: "KeyUp kc=49 → 松开 Option + Space".to_owned(),
                fn_lock_inverted: self.baseline_secondary_fn,
            });
        }
        None
    }
}
