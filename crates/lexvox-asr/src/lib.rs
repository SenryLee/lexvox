//! LexVox ASR 引擎抽象层与 TinyASR（Rust 直连）适配。
//!
//! - 首版主线引擎：[`TinyAsrEngine`]（锁定上游 rev，API v10，见 `docs/spec.md` §4.2）。
//! - 非 TinyASR 引擎（如 sherpa-onnx / SenseVoice）：仅保留 [`AsrEngine`] trait 与 [`EngineKind`] 隔离位，
//!   首版不实现（见 `docs/spec.md` §4.5.5）。
//! - `Word` 仅透传引擎原始文本、起止时间与拼接标记，不虚构置信度字段。

mod tinyasr_adapter;

pub use tinyasr_adapter::{TinyAsrEngine, TinyAsrModel, TinyAsrSession};

use std::{
    error::Error,
    fmt, io,
    path::{Path, PathBuf},
};

/// 识别音频统一采样率：16 kHz 单声道 f32，范围 `[-1.0, 1.0]`。
pub const SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

/// 全上下文重解码默认 beam 宽度。
pub const DEFAULT_BEAM: usize = tinyasr::DEFAULT_BEAM;

/// 热词上下文偏置默认加分。
pub const DEFAULT_CONTEXT_SCORE: f32 = tinyasr::DEFAULT_CONTEXT_SCORE;

/// `Cargo.toml` 锁定的上游 `dkaraush/tinyasr` 提交哈希。
pub const TINYASR_LOCKED_REV: &str = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84";

/// 当前链接的 TinyASR 库 API 版本号（来自 `tinyasr::version()`）。
pub fn tinyasr_api_version() -> u32 {
    tinyasr::version()
}

/// 引擎标识（对应 `manifest.json` 的 `engine` 字段，见 spec §4.5.3 / §4.5.5）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum EngineKind {
    TinyAsr,
    /// 非 TinyASR 引擎隔离位：允许清单识别但不启用。
    Unsupported(String),
}

impl EngineKind {
    pub fn from_manifest_name(name: &str) -> Self {
        if name == "tinyasr" {
            Self::TinyAsr
        } else {
            Self::Unsupported(name.to_owned())
        }
    }

    pub fn is_supported(&self) -> bool {
        matches!(self, Self::TinyAsr)
    }
}

/// 按引擎名称构造引擎实例；非 `tinyasr` 引擎返回 [`AsrError::UnsupportedEngine`]。
pub fn create_engine(engine_name: &str) -> Result<Box<dyn AsrEngine>, AsrError> {
    match EngineKind::from_manifest_name(engine_name) {
        EngineKind::TinyAsr => Ok(Box::new(TinyAsrEngine::new())),
        EngineKind::Unsupported(other) => Err(AsrError::UnsupportedEngine(other)),
    }
}

/// ASR 层统一错误类型；全路径返回错误而非 panic 崩溃。
#[derive(Debug)]
pub enum AsrError {
    UnsupportedEngine(String),
    MissingModelFile(&'static str),
    Io { path: PathBuf, source: io::Error },
    Decompress { path: PathBuf, source: io::Error },
    LoadFailed(String),
    InvalidLanguage(String),
    SmokeFailed(String),
}

impl fmt::Display for AsrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedEngine(name) => {
                write!(f, "当前版本尚未适配引擎 '{name}'（仅支持 tinyasr）")
            }
            Self::MissingModelFile(kind) => write!(f, "缺少必需的模型文件：{kind}"),
            Self::Io { path, source } => {
                write!(f, "读取模型文件 {} 失败：{source}", path.display())
            }
            Self::Decompress { path, source } => {
                write!(f, "解压模型文件 {} 失败：{source}", path.display())
            }
            Self::LoadFailed(msg) => write!(f, "模型加载失败：{msg}"),
            Self::InvalidLanguage(msg) => write!(f, "语种配置无效：{msg}"),
            Self::SmokeFailed(msg) => write!(f, "模型冒烟推理失败：{msg}"),
        }
    }
}

impl Error for AsrError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } | Self::Decompress { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// 模型文件集合（支持原始格式或 `.gz` 压缩文件）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelFiles {
    /// 主识别模型（`.tzf` 或 `.tzf.gz`）。
    pub asr: PathBuf,
    /// Silero VAD 模型（`.onnx` 或 `.onnx.gz`）。
    pub vad: PathBuf,
    /// 可选段落分行模型（`.tpar` 或 `.tpar.gz`）。
    pub para: Option<PathBuf>,
}

impl ModelFiles {
    /// 从清单解析出的文件路径列表中提取模型文件。
    pub fn from_paths(paths: &[PathBuf]) -> Result<Self, AsrError> {
        let mut asr = None;
        let mut vad = None;
        let mut para = None;
        for path in paths {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if (name.ends_with(".tzf.gz") || name.ends_with(".tzf")) && asr.is_none() {
                asr = Some(path.clone());
            } else if (name.ends_with(".onnx.gz") || name.ends_with(".onnx")) && vad.is_none() {
                vad = Some(path.clone());
            } else if (name.ends_with(".tpar.gz") || name.ends_with(".tpar")) && para.is_none() {
                para = Some(path.clone());
            }
        }
        Ok(Self {
            asr: asr.ok_or(AsrError::MissingModelFile("ASR 识别模型 (.tzf/.tzf.gz)"))?,
            vad: vad.ok_or(AsrError::MissingModelFile("Silero VAD (.onnx/.onnx.gz)"))?,
            para,
        })
    }

    /// 扫描目录一层，按扩展名定位 ASR / VAD / 可选 tinypar 文件。
    pub fn from_dir(dir: &Path) -> Result<Self, AsrError> {
        let mut paths = Vec::new();
        let entries = std::fs::read_dir(dir).map_err(|source| AsrError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| AsrError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            if path.is_file() {
                paths.push(path);
            }
        }
        paths.sort();
        Self::from_paths(&paths)
    }
}

/// 模型加载选项。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadOptions {
    /// 推理线程数；`None` 或 `Some(1)` 仅在调用线程运行，`Some(n)` (`n > 1`) 启用内部线程池。
    pub threads: Option<usize>,
}

/// 流式识别会话选项。
pub struct SessionOptions {
    /// 停顿处全上下文重解码的 beam 宽度（1 为 greedy，默认 [`DEFAULT_BEAM`]）；
    /// 流式增量路径在 TinyASR 内部始终为 greedy。
    pub beam: usize,
    /// 低算力模式：减少 EOU 评估与周期重解码频次。
    pub low_cpu: bool,
    /// 未提供外部时钟时的重解码 RTF 估算值（默认 0.1）。
    pub decode_rtf: f32,
    /// 可选单调时钟（秒），用于控制全上下文重解码节流间隔。
    pub clock: Option<Box<dyn Fn() -> f64>>,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            beam: DEFAULT_BEAM,
            low_cpu: false,
            decode_rtf: 0.1,
            clock: None,
        }
    }
}

impl fmt::Debug for SessionOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionOptions")
            .field("beam", &self.beam)
            .field("low_cpu", &self.low_cpu)
            .field("decode_rtf", &self.decode_rtf)
            .field("has_clock", &self.clock.is_some())
            .finish()
    }
}

/// 识别出的词/字单元。
///
/// 严格透传引擎输出的文本、时间戳与拼接规则，不虚构置信度字段。
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// 相对会话起点的开始时间（秒）。
    pub start: f32,
    /// 相对会话起点的结束时间（秒）。
    pub end: f32,
    /// 为 `true` 时直接紧接前一词，不插入空格（中文逐字为 `true`，英文词间为 `false`）。
    pub join: bool,
}

/// 实时流式识别事件（对应 spec §3.1 与 §7.1）。
#[derive(Clone, Debug, PartialEq)]
pub enum AsrEvent {
    /// 已定格的最终词序列（句末 EOU / 静音 / `finish` 后产出），逐句上屏且不再变更。
    Commit(Vec<Word>),
    /// 整段重排事件（仅在加载 `tinypar` 且调用 `finish` 时产出）。
    Replace(Vec<Word>),
    /// 未定格流式预览（仅悬浮窗展示，绝不直接写入目标应用）：
    /// - `open`：停顿处或周期触发的全上下文重解码结果；
    /// - `tail`：其后由流式增量路径产出的最新尾部词。
    Partial { open: Vec<Word>, tail: Vec<Word> },
    /// 停顿处 EOU（句末）头部输出的诊断概率（时间点秒数与结束概率）。
    Eou { at: f32, p: f32 },
}

/// 按引擎的 `Word::join` 语义拼接词列表为显示文本。
pub fn join_words(words: &[Word]) -> String {
    let mut out = String::new();
    for word in words {
        if word.text.is_empty() {
            continue;
        }
        let needs_space = !out.is_empty()
            && !word.join
            && !out.ends_with(['\n', ' '])
            && !word.text.starts_with(['\n', ' ']);
        if needs_space {
            out.push(' ');
        }
        out.push_str(&word.text);
    }
    out
}

/// ASR 引擎工厂 trait（隔离具体推理实现，见 spec §4.2 / §4.5.5）。
pub trait AsrEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn api_version(&self) -> u32;
    fn load(
        &self,
        files: &ModelFiles,
        options: &LoadOptions,
    ) -> Result<Box<dyn AsrModel>, AsrError>;
}

/// 已加载到内存的只读 ASR 模型句柄（可并发服务或串行创建多个会话）。
pub trait AsrModel: Send + Sync {
    fn engine_name(&self) -> &'static str;
    fn languages(&self) -> Vec<String>;
    fn chunk_ms(&self) -> u32;
    fn create_session<'a>(
        &'a self,
        lang: &str,
        options: SessionOptions,
    ) -> Result<Box<dyn AsrSession + 'a>, AsrError>;

    /// spec §4.5.4 第 3 步冒烟推理：以指定语种开会话，推 1 秒 16kHz 静音并 `finish`。
    fn smoke_test(&self, lang: &str) -> Result<(), AsrError> {
        let mut session = self.create_session(lang, SessionOptions::default())?;
        let silence = vec![0.0_f32; SAMPLE_RATE as usize];
        let _ = session.push(&silence);
        let _ = session.finish();
        Ok(())
    }
}

/// 单个语种的实时流式识别会话（单语种、有状态）。
pub trait AsrSession {
    fn lang(&self) -> &str;
    /// 喂入 16kHz mono f32 音频帧，返回增量预览（`Partial`）、停顿重解码、EOU 与句末 `Commit` 事件。
    fn push(&mut self, samples: &[f32]) -> Vec<AsrEvent>;
    /// 结束本次识别，触发尾句全上下文重解码并输出最终 `Commit`（若有 `tinypar` 可附 `Replace`）。
    fn finish(&mut self) -> Vec<AsrEvent>;
    /// 配置全上下文重解码的热词短语偏置（`score <= 0.0` 使用默认分值；空切片清除）。
    fn set_context_phrases(&mut self, phrases: &[&str], score: f32);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_isolation_rejects_non_tinyasr() {
        assert_eq!(
            EngineKind::from_manifest_name("tinyasr"),
            EngineKind::TinyAsr
        );
        assert!(EngineKind::TinyAsr.is_supported());

        let sherpa = EngineKind::from_manifest_name("sherpa-onnx");
        assert!(!sherpa.is_supported());
        assert!(matches!(
            create_engine("sherpa-onnx"),
            Err(AsrError::UnsupportedEngine(ref name)) if name == "sherpa-onnx"
        ));

        let engine = create_engine("tinyasr").expect("tinyasr 引擎必须可用");
        assert_eq!(engine.name(), "tinyasr");
        assert_eq!(engine.api_version(), 10);
        assert_eq!(tinyasr_api_version(), 10);
    }

    #[test]
    fn join_words_respects_join_flag_for_zh_and_en() {
        let zh = vec![
            Word {
                text: "第".into(),
                start: 0.0,
                end: 0.1,
                join: false,
            },
            Word {
                text: "三".into(),
                start: 0.1,
                end: 0.2,
                join: true,
            },
            Word {
                text: "条。".into(),
                start: 0.2,
                end: 0.3,
                join: true,
            },
        ];
        assert_eq!(join_words(&zh), "第三条。");

        let en = vec![
            Word {
                text: "Hello".into(),
                start: 0.0,
                end: 0.2,
                join: false,
            },
            Word {
                text: "world.".into(),
                start: 0.2,
                end: 0.5,
                join: false,
            },
        ];
        assert_eq!(join_words(&en), "Hello world.");
    }

    #[test]
    fn model_files_from_paths_detects_gz_and_raw() {
        let files = ModelFiles::from_paths(&[
            PathBuf::from("/tmp/zh.tzf.gz"),
            PathBuf::from("/tmp/silero_vad.onnx.gz"),
            PathBuf::from("/tmp/tinypar.tpar.gz"),
        ])
        .expect("应识别完整压缩包路径");
        assert_eq!(files.asr, PathBuf::from("/tmp/zh.tzf.gz"));
        assert_eq!(files.vad, PathBuf::from("/tmp/silero_vad.onnx.gz"));
        assert_eq!(files.para, Some(PathBuf::from("/tmp/tinypar.tpar.gz")));

        let err = ModelFiles::from_paths(&[PathBuf::from("/tmp/zh.tzf.gz")]).unwrap_err();
        assert!(matches!(err, AsrError::MissingModelFile(_)));
    }
}
