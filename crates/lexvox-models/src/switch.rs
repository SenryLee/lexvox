use crate::{Package, Reason};
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

pub struct Active<T> {
    pub package: Package,
    pub model: T,
}

/// 切换失败明细：标准原因码 + 可直接展示的中文失败说明（含步骤与文件）。
pub type SwitchError = (Reason, String);
/// 后台切换线程句柄。
pub type SwitchHandle = JoinHandle<Result<(), SwitchError>>;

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
        let handle = self
            .switch_detailed(
                package,
                move |pkg| load(pkg).ok_or_else(|| "引擎加载返回空句柄".to_owned()),
                move |m, lang, silence| {
                    if smoke(m, lang, silence) {
                        Ok(())
                    } else {
                        Err(format!("语种 {lang} 1 秒静音冒烟未通过"))
                    }
                },
            )
            .map_err(|(r, _)| r)?;
        thread::Builder::new()
            .spawn(move || match handle.join() {
                Ok(res) => res.map_err(|(r, _)| r),
                Err(_) => Err(Reason::LoadFailed),
            })
            .map_err(|_| Reason::LoadFailed)
    }

    /// 带详细失败步骤与原因文案的五步切换（重验校验和 → 加载 → 1 秒静音冒烟 → 原子切换 → 释放旧模型）。
    pub fn switch_detailed(
        &self,
        package: &Package,
        load: impl FnOnce(&Package) -> Result<T, String> + Send + 'static,
        smoke: impl FnOnce(&T, &str, &[f32]) -> Result<(), String> + Send + 'static,
    ) -> Result<SwitchHandle, SwitchError> {
        let slot = self.current.clone();
        let chosen = package.clone();
        thread::Builder::new()
            .name("lexvox-model-switch".into())
            .spawn(move || {
                let checked = chosen.location.validate_detailed()?;
                if checked != chosen {
                    return Err((
                        Reason::ManifestInvalid,
                        "启用前重验发现模型清单内容已发生变化，已中止切换。".to_owned(),
                    ));
                }
                let model = load(&checked)
                    .map_err(|detail| (Reason::LoadFailed, format!("模型加载失败：{detail}")))?;
                smoke(&model, &checked.default_lang, &[0.0; 16_000])
                    .map_err(|detail| (Reason::SmokeFailed, format!("1 秒静音冒烟失败：{detail}")))?;
                let active = Arc::new(Active {
                    package: checked,
                    model,
                });
                let old = slot
                    .lock()
                    .map_err(|_| (Reason::LoadFailed, "活动模型锁已被污染".to_owned()))?
                    .replace(active);
                drop(old);
                Ok(())
            })
            .map_err(|e| (Reason::LoadFailed, format!("创建模型加载线程失败：{e}")))
    }
}

impl<T: Send + Sync + 'static> Default for ModelSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}
