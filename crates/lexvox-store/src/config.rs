use crate::{StoreError, write_atomic};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 上屏方式选型（spec §11.3 / §10.2「输入与上屏」）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InjectionMode {
    /// 默认：逐句键入模拟（macOS CGEventPost Unicode / Windows SendInput KEYEVENTF_UNICODE）。
    #[default]
    Keystroke,
    /// 备选：写剪贴板 -> Cmd+V / Ctrl+V -> 恢复原剪贴板。
    ClipboardPaste,
}

/// 上屏内部配置（V3 落到内部配置结构，V4 接入设置页 UI）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InjectionConfig {
    pub mode: InjectionMode,
    /// 剪贴板粘贴模式下是否保存并恢复用户原剪贴板内容（默认开，spec §11.1/§11.3）。
    pub restore_clipboard: bool,
    /// macOS 缺少辅助功能权限时，是否按 spec §2.4 降级写入剪贴板并给出明确提示（绝不静默成功）。
    pub fallback_to_clipboard_on_no_permission: bool,
}

impl Default for InjectionConfig {
    fn default() -> Self {
        Self {
            mode: InjectionMode::Keystroke,
            restore_clipboard: true,
            fallback_to_clipboard_on_no_permission: true,
        }
    }
}

/// TinyASR 解码偏置强度三档（spec §6.4 / §10.2）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BiasStrength {
    Off,
    #[default]
    Standard,
    Strong,
}

impl BiasStrength {
    pub fn default_score(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Standard => 1.3,
            Self::Strong => 1.7,
        }
    }
}

/// 数字处理口径（spec §5.3 / §7.3 / §16 D5）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberNormMode {
    /// 默认：保文书原貌（中文数字不转阿拉伯数字；且在法律条号语境把 TinyASR 输出的「第356条」还原为「第三百五十六条」）。
    #[default]
    PreserveLegal,
    /// 完全直通，不做任何数字改写。
    Off,
    /// 可选开关：将中文数字归一为阿拉伯数字（spec §7.3，默认关）。
    ArabicDigits,
}

/// 法律词表、偏置与纠错润色配置（spec §6 / §7）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LexiconConfig {
    /// 当前参与 32 短语解码偏置与上下文加权的常用板块（spec §6.4：默认选 1–3 个常用板块）。
    pub enabled_sectors: Vec<String>,
    pub bias_strength: BiasStrength,
    /// 高级设置：手动覆盖解码偏置分数（None 时使用 `bias_strength.default_score()`）。
    pub bias_score_override: Option<f32>,
    pub homophone_correction_enabled: bool,
    pub alias_correction_enabled: bool,
    /// 短词保护（spec §6.5：≤2 字且为常见日常词默认不纠）。
    pub short_word_protection: bool,
    pub number_mode: NumberNormMode,
    /// 口头语删除（spec §7.3，默认关）。
    pub filler_removal_enabled: bool,
}

impl Default for LexiconConfig {
    fn default() -> Self {
        Self {
            enabled_sectors: vec![
                "民法".to_owned(),
                "民事诉讼法".to_owned(),
                "刑法".to_owned(),
            ],
            bias_strength: BiasStrength::Standard,
            bias_score_override: None,
            homophone_correction_enabled: true,
            alias_correction_enabled: true,
            short_word_protection: true,
            number_mode: NumberNormMode::PreserveLegal,
            filler_removal_enabled: false,
        }
    }
}

impl LexiconConfig {
    pub fn effective_bias_score(&self) -> f32 {
        if self.bias_strength == BiasStrength::Off {
            return 0.0;
        }
        self.bias_score_override
            .filter(|s| *s > 0.0)
            .unwrap_or_else(|| self.bias_strength.default_score())
    }
}

/// 应用本地持久化配置根对象。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub injection: InjectionConfig,
    pub lexicon: LexiconConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            injection: InjectionConfig::default(),
            lexicon: LexiconConfig::default(),
        }
    }
}

/// JSON 配置文件读写器。
#[derive(Clone, Debug)]
pub struct ConfigStore {
    path: PathBuf,
    config: AppConfig,
}

impl ConfigStore {
    pub fn load_or_default(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        if !path.is_file() {
            return Ok(Self {
                path,
                config: AppConfig::default(),
            });
        }
        let raw = fs::read_to_string(&path).map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })?;
        let config: AppConfig = serde_json::from_str(&raw).map_err(|source| StoreError::Json {
            path: Some(path.clone()),
            source,
        })?;
        Ok(Self { path, config })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self) -> &AppConfig {
        &self.config
    }

    pub fn get_mut(&mut self) -> &mut AppConfig {
        &mut self.config
    }

    pub fn save(&self) -> Result<(), StoreError> {
        let content =
            serde_json::to_string_pretty(&self.config).map_err(|source| StoreError::Json {
                path: Some(self.path.clone()),
                source,
            })?;
        write_atomic(&self.path, &(content + "\n"))
    }
}
