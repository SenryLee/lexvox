use crate::{Package, Reason};
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

pub struct Active<T> {
    pub package: Package,
    pub model: T,
}

/// V3 的录音状态机只在 Idle 时串行发起切换。会话持有旧句柄直到自身结束。
pub struct ModelSlot<T> {
    current: Arc<Mutex<Option<Arc<Active<T>>>>>,
}

impl<T: Send + Sync + 'static> ModelSlot<T> {
    pub fn new() -> Self {
        Self {
            current: Arc::new(Mutex::new(None)),
        }
    }

    pub fn current(&self) -> Option<Arc<Active<T>>> {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 夹具注入加载和冒烟操作。V1 适配器须检查 finish、错误事件和 VAD。
    pub fn switch(
        &self,
        package: &Package,
        load: impl FnOnce(&Package) -> Option<T> + Send + 'static,
        smoke: impl FnOnce(&T, &str, &[f32]) -> bool + Send + 'static,
    ) -> Result<JoinHandle<Result<(), Reason>>, Reason> {
        let slot = self.current.clone();
        let chosen = package.clone();
        thread::Builder::new()
            .spawn(move || {
                let checked = chosen.location.validate()?;
                if checked != chosen {
                    return Err(Reason::ManifestInvalid);
                }
                let model = load(&checked).ok_or(Reason::LoadFailed)?;
                if !smoke(&model, &checked.default_lang, &[0.0; 16_000]) {
                    return Err(Reason::SmokeFailed);
                }
                let active = Arc::new(Active {
                    package: checked,
                    model,
                });
                let old = slot.lock().map_err(|_| Reason::LoadFailed)?.replace(active);
                drop(old);
                Ok(())
            })
            .map_err(|_| Reason::LoadFailed)
    }
}

impl<T: Send + Sync + 'static> Default for ModelSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}
