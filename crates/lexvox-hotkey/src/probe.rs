use crate::{RawKeyEvent, TriggerKey};

/// 首次启动键盘事件检测结论（spec §2.3 第 2 点；检测引导 UI 归 V4，本棒先落地检测接口）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeVerdict {
    /// 检测进行中，仍在等待按键事件。
    Pending,
    /// 收到目标触发键事件，检测通过。
    Passed { key: TriggerKey },
    /// 检测到 F1–F12 功能键事件但未收到 Fn，疑似开启了 Fn 锁定。
    FnLockSuspected { fallback: TriggerKey },
    /// 超时未收到目标触发键事件（常见于第三方键盘固件截留 Fn），建议改用平台备用键。
    NoEventFallbackRecommended {
        fallback: TriggerKey,
        reason: String,
    },
}

/// 键盘事件探测器（供 V4 首次启动「测试触发键」引导页直接调用）。
#[derive(Clone, Debug)]
pub struct KeyboardProbe {
    target: TriggerKey,
    fallback: TriggerKey,
    started_at_ms: u64,
    timeout_ms: u64,
    observed_target: bool,
    observed_fn_lock: bool,
}

impl KeyboardProbe {
    pub fn new(
        target: TriggerKey,
        fallback: TriggerKey,
        started_at_ms: u64,
        timeout_ms: u64,
    ) -> Self {
        Self {
            target,
            fallback,
            started_at_ms,
            timeout_ms: timeout_ms.max(500),
            observed_target: false,
            observed_fn_lock: false,
        }
    }

    pub fn feed(&mut self, event: &RawKeyEvent) {
        match event {
            RawKeyEvent::TriggerDown { key, .. } if *key == self.target => {
                self.observed_target = true;
            }
            RawKeyEvent::FunctionKeyObserved { .. } if self.target == TriggerKey::MacFn => {
                self.observed_fn_lock = true;
            }
            _ => {}
        }
    }

    pub fn evaluate(&self, now_ms: u64) -> ProbeVerdict {
        if self.observed_target {
            return ProbeVerdict::Passed { key: self.target };
        }
        if self.observed_fn_lock {
            return ProbeVerdict::FnLockSuspected {
                fallback: self.fallback,
            };
        }
        if now_ms.saturating_sub(self.started_at_ms) >= self.timeout_ms {
            return ProbeVerdict::NoEventFallbackRecommended {
                fallback: self.fallback,
                reason: format!(
                    "未检测到 {} 事件（第三方键盘或部分笔记本 Fn 由固件拦截），建议切换为 {}。",
                    self.target.label(),
                    self.fallback.label()
                ),
            };
        }
        ProbeVerdict::Pending
    }
}
