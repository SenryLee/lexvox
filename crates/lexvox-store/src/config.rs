use crate::{StoreError, now_unix_ms, write_atomic};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// 当前配置 schema 版本（V3 为 1，V4 扩展九页全配置升级为 2，通过 `#[serde(default)]` 无损迁移）。
pub const CURRENT_CONFIG_SCHEMA_VERSION: u32 = 2;

/// 平台触发键持久化标识（spec §2.1–§2.3，与 `lexvox_hotkey::TriggerKey` 严格一一对应）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKeySetting {
    MacFn,
    MacOptionSpace,
    MacRightOption,
    WinRightCtrl,
    WinCtrlSpace,
}

impl TriggerKeySetting {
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
}

impl Default for TriggerKeySetting {
    fn default() -> Self {
        Self::platform_default()
    }
}

/// 激活方式持久化枚举（spec §2.3 第 3 点）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationModeSetting {
    PushToTalk,
    Toggle,
    #[default]
    HoldOrToggle,
}

/// 悬浮窗显示模式（spec §10.2「聆听」）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloatingDisplayMode {
    /// 默认：波形 + 实时流式文字预览。
    #[default]
    WaveAndText,
    /// 精简：仅显示状态、波形与计时（出错时仍保留错误条以便重试）。
    WaveOnly,
}

/// 诊断日志级别（spec §10.2「高级」/ §12.3）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
}

impl LogLevel {
    pub const ALL: [Self; 4] = [Self::Error, Self::Warn, Self::Info, Self::Debug];

    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

/// 设置窗口持久化的屏幕几何位置与尺寸（逻辑像素，启动时夹取至当前屏幕可见区，P2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// 通用页配置（spec §10.2「通用」）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// 开机启动（默认关，macOS 对应 LaunchAgent，Windows 对应 HKCU Run 注册表项）。
    pub launch_at_login: bool,
    /// 设置窗口上次位置与尺寸记忆（P2）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_window_geometry: Option<WindowGeometry>,
}

/// 聆听与触发键配置（spec §2.3 / §10.2「聆听」）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListenConfig {
    pub primary_key: TriggerKeySetting,
    pub fallback_key: TriggerKeySetting,
    pub activation_mode: ActivationModeSetting,
    /// Hold-or-Toggle 长按判定阈值（ms，默认 300，范围 100..=1500）。
    pub hold_threshold_ms: u64,
    /// 指定麦克风设备名（`None` 表示跟随系统默认）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mic_device: Option<String>,
    /// 开始与停止录音提示音（默认关）。
    pub chime_enabled: bool,
    pub floating_display_mode: FloatingDisplayMode,
    /// 是否已通过首次启动键盘事件检测。
    pub keyboard_tested: bool,
}

impl Default for ListenConfig {
    fn default() -> Self {
        Self {
            primary_key: TriggerKeySetting::platform_default(),
            fallback_key: TriggerKeySetting::platform_fallback(),
            activation_mode: ActivationModeSetting::HoldOrToggle,
            hold_threshold_ms: 300,
            mic_device: None,
            chime_enabled: false,
            floating_display_mode: FloatingDisplayMode::WaveAndText,
            keyboard_tested: false,
        }
    }
}

/// 识别与模型配置（spec §4.5 / §5.2 / §10.2「识别与模型」）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    /// 默认识别语种（固定单语种会话保首字延迟，默认 `zh-Hans`）。
    pub default_lang: String,
    /// 用户上次成功启用的模型 ID（`None` 时自动优先 `tinyasr-zh`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model_id: Option<String>,
    /// 偏好内置模型还是用户目录同 ID 模型（`Some(true)` 为内置，`Some(false)` 为用户目录）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model_builtin: Option<bool>,
    /// 是否启用 `tinypar` 自动分段加载（默认开）。
    pub auto_paragraph: bool,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            default_lang: "zh-Hans".to_owned(),
            active_model_id: None,
            active_model_builtin: None,
            auto_paragraph: true,
        }
    }
}

/// 录音时长与静音处理配置（spec §0.1 / §8 / §10.2「录音时长」）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DurationConfig {
    /// 单段时长软上限（秒，默认 120，范围 10..=600）。
    pub soft_limit_secs: u64,
    /// 达软上限后行为：`true` 自动续段（默认），`false` 停止录音。
    pub auto_continue: bool,
    /// 无声自动停录开关（默认关，防口述思考误停）。
    pub auto_stop_on_silence: bool,
    /// 连续静音停录时长（秒，默认 10，范围 5..=30）。
    pub auto_stop_silence_secs: u64,
}

impl Default for DurationConfig {
    fn default() -> Self {
        Self {
            soft_limit_secs: 120,
            auto_continue: true,
            auto_stop_on_silence: false,
            auto_stop_silence_secs: 10,
        }
    }
}

/// 录音缓存配置（spec §9.2 / §10.2「缓存与历史」；默认关，五维清理同时生效取最严）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheConfig {
    /// 录音缓存总开关（spec D7：默认关，音频仅驻留内存环形缓冲）。
    pub enabled: bool,
    /// 用户自定义缓存目录（`None` 使用 `<StoreDirs.root>/cache`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_dir: Option<PathBuf>,
    /// 保留天数（默认 3 天，1..=90；`None` 表示不限天数）。
    pub retention_days: Option<u32>,
    /// 总大小上限（MB，默认 200）。
    pub max_size_mb: u64,
    /// 最大缓存条数（默认 100）。
    pub max_entries: usize,
    /// 退出时清除全部录音缓存（默认关）。
    pub clear_on_exit: bool,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            custom_dir: None,
            retention_days: Some(3),
            max_size_mb: 200,
            max_entries: 100,
            clear_on_exit: false,
        }
    }
}

/// 文字历史配置（spec §9.3 / §10.2「缓存与历史」）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryConfig {
    /// 是否保存本地审计四文本历史（默认开）。
    pub enabled: bool,
    /// 滚动保留上限（默认 5000 条）。
    pub max_entries: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_entries: crate::DEFAULT_HISTORY_LIMIT,
        }
    }
}

/// 推理引擎性能配置（spec §10.2「高级」/ V1 基准口径）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    /// 低功耗模式（默认开：V1 实测保 RTF ~0.12 与 L1 ~657ms；关闭可压低部分首字但长句 RTF 升高）。
    pub low_cpu: bool,
    /// 识别线程数（`0` 表示自动，优先使用性能核上限 4；可选 1/2/4/8）。
    pub threads: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            low_cpu: true,
            threads: 0,
        }
    }
}

/// 高级诊断与本地转写脚本配置（spec §7.4 / §10.2「高级」/ §12.3）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdvancedConfig {
    pub log_level: LogLevel,
    /// 本地转写脚本（transcription hook，默认关；启用后文本经 stdin 传入外部脚本）。
    pub hook_enabled: bool,
    pub hook_path: String,
}

impl Default for AdvancedConfig {
    fn default() -> Self {
        Self {
            log_level: LogLevel::Info,
            hook_enabled: false,
            hook_path: String::new(),
        }
    }
}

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

/// 上屏配置（spec §10.2「输入与上屏」/ §11.3）。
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

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Standard => "标准",
            Self::Strong => "强",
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

/// 口语整理强度（P6 增强：保守型填充词清理、口吃叠字轻度去重与重复短语合并）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpokenPolishStrength {
    /// 关闭：完全保留原始口语词。
    Off,
    /// 轻度（默认推荐）：清理句首/句中带停顿填充词、明显单字口吃与相邻重复短语，法律句误改率接近 0%。
    #[default]
    Light,
    /// 标准：在轻度基础上进一步清理句中无标点口语拐杖词（如「就是说」「然后呢」「怎么说呢」「那个+代词」）。
    Standard,
}

impl SpokenPolishStrength {
    pub const ALL: [Self; 3] = [Self::Off, Self::Light, Self::Standard];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭",
            Self::Light => "轻度（推荐）",
            Self::Standard => "标准",
        }
    }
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
    /// 兼容旧版口头语删除布尔开关（与 `spoken_polish_strength` 保持向后兼容）。
    pub filler_removal_enabled: bool,
    /// 保守型口语整理强度（关 / 轻度推荐 / 标准，P6）。
    pub spoken_polish_strength: SpokenPolishStrength,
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
            spoken_polish_strength: SpokenPolishStrength::Light,
        }
    }
}

impl LexiconConfig {
    pub fn effective_spoken_polish(&self) -> SpokenPolishStrength {
        if self.spoken_polish_strength != SpokenPolishStrength::Off {
            self.spoken_polish_strength
        } else if self.filler_removal_enabled {
            SpokenPolishStrength::Standard
        } else {
            SpokenPolishStrength::Off
        }
    }

    pub fn effective_bias_score(&self) -> f32 {
        if self.bias_strength == BiasStrength::Off {
            return 0.0;
        }
        self.bias_score_override
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or_else(|| self.bias_strength.default_score())
    }
}

/// 应用本地持久化配置根对象（覆盖设置窗全部九页配置）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub general: GeneralConfig,
    pub listen: ListenConfig,
    pub models: ModelConfig,
    pub injection: InjectionConfig,
    pub lexicon: LexiconConfig,
    pub duration: DurationConfig,
    pub cache: CacheConfig,
    pub history: HistoryConfig,
    pub engine: EngineConfig,
    pub advanced: AdvancedConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_CONFIG_SCHEMA_VERSION,
            general: GeneralConfig::default(),
            listen: ListenConfig::default(),
            models: ModelConfig::default(),
            injection: InjectionConfig::default(),
            lexicon: LexiconConfig::default(),
            duration: DurationConfig::default(),
            cache: CacheConfig::default(),
            history: HistoryConfig::default(),
            engine: EngineConfig::default(),
            advanced: AdvancedConfig::default(),
        }
    }
}

impl AppConfig {
    /// 约束所有数值字段在 spec 规定的安全范围内，并升级旧版 schema 版本号。
    pub fn sanitize_and_migrate(&mut self) {
        if self.schema_version < CURRENT_CONFIG_SCHEMA_VERSION {
            self.schema_version = CURRENT_CONFIG_SCHEMA_VERSION;
        }
        self.listen.hold_threshold_ms = self.listen.hold_threshold_ms.clamp(100, 1500);
        if self.models.default_lang.trim().is_empty() {
            self.models.default_lang = "zh-Hans".to_owned();
        }
        self.duration.soft_limit_secs = self.duration.soft_limit_secs.clamp(10, 600);
        self.duration.auto_stop_silence_secs = self.duration.auto_stop_silence_secs.clamp(5, 30);
        self.cache.retention_days = self.cache.retention_days.map(|d| d.clamp(1, 90));
        self.cache.max_size_mb = self.cache.max_size_mb.max(1);
        self.cache.max_entries = self.cache.max_entries.max(1);
        self.history.max_entries = self.history.max_entries.clamp(10, 100_000);
        if self.engine.threads > 32 {
            self.engine.threads = 32;
        }
        if let Some(score) = self.lexicon.bias_score_override {
            if !score.is_finite() || score <= 0.0 {
                self.lexicon.bias_score_override = None;
            } else {
                self.lexicon.bias_score_override = Some(score.clamp(0.1, 5.0));
            }
        }
    }
}

/// JSON 配置文件读写器（支持旧版本迁移与损坏文件自动备份回落默认值）。
#[derive(Clone, Debug)]
pub struct ConfigStore {
    path: PathBuf,
    config: AppConfig,
}

impl ConfigStore {
    /// 加载配置；文件不存在时返回默认值；文件存在但损坏时返回错误（严格模式）。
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
        let mut config: AppConfig =
            serde_json::from_str(&raw).map_err(|source| StoreError::Json {
                path: Some(path.clone()),
                source,
            })?;
        config.sanitize_and_migrate();
        Ok(Self { path, config })
    }

    /// 生产容错入口：若配置文件损坏，备份坏文件并回落默认值（绝不触碰独立存放的词表与历史文件）。
    ///
    /// 返回 `(ConfigStore, Option<警告说明>)`。
    pub fn load_or_recover(path: impl Into<PathBuf>) -> (Self, Option<String>) {
        let path = path.into();
        match Self::load_or_default(&path) {
            Ok(store) => (store, None),
            Err(err) => {
                let mut notice = format!("配置文件损坏，已恢复默认设置（自定义词表与历史未受影响）：{err}");
                if path.is_file() {
                    let backup = path.with_file_name(format!(
                        "config.json.corrupt.{}",
                        now_unix_ms()
                    ));
                    if fs::rename(&path, &backup).is_ok() {
                        notice = format!(
                            "配置文件损坏，已备份至 {} 并恢复默认设置（自定义词表与历史未受影响）。",
                            backup.file_name().and_then(|n| n.to_str()).unwrap_or("config.json.corrupt")
                        );
                    }
                }
                let store = Self {
                    path,
                    config: AppConfig::default(),
                };
                let _ = store.save();
                (store, Some(notice))
            }
        }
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
        let mut sanitized = self.config.clone();
        sanitized.sanitize_and_migrate();
        let content =
            serde_json::to_string_pretty(&sanitized).map_err(|source| StoreError::Json {
                path: Some(self.path.clone()),
                source,
            })?;
        write_atomic(&self.path, &(content + "\n"))
    }
}
