//! LexVox 本地存储层（spec §6.2、§6.6、§7.5、§9、§12.1）。
//!
//! 职责：
//! - 统一应用数据目录（macOS `~/Library/Application Support/LexVox/`、Windows `%LOCALAPPDATA%\LexVox\`），
//!   Unix 下以 `0700` 权限创建；
//! - 应用内部配置（[`AppConfig`] / [`ConfigStore`]，含上屏模式与词表开关，V4 接设置页）；
//! - 自定义词表（[`UserLexiconStore`]，JSONL 持久化，支持增删改、启停、优先级、JSON/TXT 导入导出）；
//! - 纠错黑名单（[`BlacklistStore`]，JSONL 持久化，支撑 §6.5/§6.6 误纠反馈闭环）；
//! - 审计四文本历史（[`AuditHistoryStore`]，JSONL 持久化，按 §7.5/§9.3 保留四份文本与 5000 条滚动上限）。

pub mod audit;
pub mod cache;
pub mod config;
pub mod diag;
pub mod lexicon;

pub use audit::{AuditEdit, AuditHistoryStore, AuditRecord, DEFAULT_HISTORY_LIMIT, EditKind};
pub use cache::{
    AudioCacheStore, CacheEntry, CacheUsage, CleanupReport, format_bytes, resolve_cache_dir,
    validate_writable_dir,
};
pub use config::{
    ActivationModeSetting, AdvancedConfig, AppConfig, BiasStrength, CURRENT_CONFIG_SCHEMA_VERSION,
    CacheConfig, ConfigStore, DurationConfig, EngineConfig, FloatingDisplayMode, GeneralConfig,
    HistoryConfig, InjectionConfig, InjectionMode, LexiconConfig, ListenConfig, LogLevel,
    ModelConfig, NumberNormMode, SpokenPolishStrength, TriggerKeySetting, WindowGeometry,
};
pub use diag::{DiagnosticLogger, redact_user_paths};
pub use lexicon::{
    BlacklistEntry, BlacklistStore, ImportMode, ImportReport, LexiconScope, UserLexiconEntry,
    UserLexiconStore,
};

use std::{
    env,
    error::Error,
    fmt, fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// 统一存储错误类型。
#[derive(Debug)]
pub enum StoreError {
    Io { path: PathBuf, source: io::Error },
    Json { path: Option<PathBuf>, source: serde_json::Error },
    InvalidData(String),
    NotFound(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "读写存储文件 {} 失败：{source}", path.display()),
            Self::Json {
                path: Some(path),
                source,
            } => write!(f, "解析存储文件 {} 失败：{source}", path.display()),
            Self::Json { path: None, source } => write!(f, "解析 JSON 数据失败：{source}"),
            Self::InvalidData(msg) => write!(f, "存储数据无效：{msg}"),
            Self::NotFound(id) => write!(f, "未找到词条或记录：{id}"),
        }
    }
}

impl Error for StoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// 应用本地数据目录布局（与 `lexvox-models::ModelDirs` 共享同一根路径，spec §4.5.1 / §9.2 / §12.3）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreDirs {
    pub root: PathBuf,
}

impl StoreDirs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn platform() -> io::Result<Self> {
        #[cfg(target_os = "macos")]
        {
            let home = env::home_dir().ok_or_else(|| io::Error::other("无法定位用户目录"))?;
            Ok(Self {
                root: home.join("Library/Application Support/LexVox"),
            })
        }
        #[cfg(windows)]
        {
            let local = env::var_os("LOCALAPPDATA")
                .filter(|p| !p.is_empty())
                .ok_or_else(|| io::Error::other("无法定位 LOCALAPPDATA"))?;
            Ok(Self {
                root: PathBuf::from(local).join("LexVox"),
            })
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let home = env::home_dir().ok_or_else(|| io::Error::other("无法定位用户目录"))?;
            Ok(Self {
                root: home.join(".local/share/LexVox"),
            })
        }
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub fn lexicon_dir(&self) -> PathBuf {
        self.root.join("lexicon")
    }

    pub fn user_lexicon_path(&self) -> PathBuf {
        self.lexicon_dir().join("user-lexicon.jsonl")
    }

    pub fn blacklist_path(&self) -> PathBuf {
        self.lexicon_dir().join("blacklist.jsonl")
    }

    pub fn history_dir(&self) -> PathBuf {
        self.root.join("history")
    }

    pub fn audit_history_path(&self) -> PathBuf {
        self.history_dir().join("audit-history.jsonl")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn diagnostic_log_path(&self) -> PathBuf {
        self.logs_dir().join("lexvox.log")
    }

    pub fn ensure_all(&self) -> Result<(), StoreError> {
        ensure_private_dir(&self.root)?;
        ensure_private_dir(&self.lexicon_dir())?;
        ensure_private_dir(&self.history_dir())?;
        ensure_private_dir(&self.logs_dir())?;
        Ok(())
    }
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), StoreError> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir).map_err(|source| StoreError::Io {
        path: dir.to_path_buf(),
        source,
    })
}

/// 原子写文件（同目录临时文件写入后重命名），防止中途崩溃导致词表/配置损坏。
pub(crate) fn write_atomic(path: &Path, content: &str) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("lexvox"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, content).map_err(|source| StoreError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp_path, path).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
