use crate::{
    AsrEngine, AsrError, AsrEvent, AsrModel, AsrSession, LoadOptions, ModelFiles, SessionOptions,
    Word,
};
use flate2::read::GzDecoder;
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};

/// TinyASR 引擎实现（锁定 API v10，纯 Rust 直连）。
#[derive(Clone, Copy, Debug, Default)]
pub struct TinyAsrEngine;

impl TinyAsrEngine {
    pub fn new() -> Self {
        Self
    }

    /// 直接加载并返回具体类型 [`TinyAsrModel`]，便于基准与调试访问额外能力。
    pub fn load_typed(
        &self,
        files: &ModelFiles,
        options: &LoadOptions,
    ) -> Result<TinyAsrModel, AsrError> {
        let asr_file = MaterializedPath::open(&files.asr)?;
        let vad_file = MaterializedPath::open(&files.vad)?;
        let mut models = tinyasr::Models::load_file(asr_file.path(), vad_file.path())
            .map_err(|msg| AsrError::LoadFailed(msg.to_owned()))?;
        drop(asr_file);
        drop(vad_file);

        if let Some(para_path) = &files.para {
            let para_bytes = read_maybe_gzip(para_path)?;
            models
                .set_para(Some(&para_bytes))
                .map_err(|msg| AsrError::LoadFailed(format!("tinypar: {msg}")))?;
        }

        if let Some(threads) = options.threads
            && threads > 1
        {
            models.set_threads(threads);
        }

        Ok(TinyAsrModel { inner: models })
    }
}

impl AsrEngine for TinyAsrEngine {
    fn name(&self) -> &'static str {
        "tinyasr"
    }

    fn api_version(&self) -> u32 {
        tinyasr::version()
    }

    fn load(
        &self,
        files: &ModelFiles,
        options: &LoadOptions,
    ) -> Result<Box<dyn AsrModel>, AsrError> {
        let model = self.load_typed(files, options)?;
        Ok(Box::new(model))
    }
}

/// 已加载的 TinyASR 模型实例（只读、可跨线程共享）。
pub struct TinyAsrModel {
    inner: tinyasr::Models,
}

impl TinyAsrModel {
    /// 创建具体类型的 [`TinyAsrSession`]。
    pub fn create_typed_session<'a>(
        &'a self,
        lang: &str,
        options: SessionOptions,
    ) -> Result<TinyAsrSession<'a>, AsrError> {
        let opt = tinyasr::Options {
            clock: options.clock,
            decode_rtf: options.decode_rtf,
            beam: options.beam.max(1),
            low_cpu: options.low_cpu,
        };
        let session =
            tinyasr::Session::new(&self.inner, lang, opt).map_err(AsrError::InvalidLanguage)?;
        Ok(TinyAsrSession { inner: session })
    }

    /// 离线全上下文二遍转写（封装 `tinyasr::Transcription`），用于 V1 基准对比流式与二遍差异。
    pub fn transcribe_full_context(
        &self,
        lang: &str,
        samples: &[f32],
        beam: usize,
    ) -> Result<Vec<Word>, AsrError> {
        let mut tr = tinyasr::Transcription::new(&self.inner, lang, beam.max(1))
            .map_err(AsrError::InvalidLanguage)?;
        tr.push(samples);
        tr.finish();
        let mut out = Vec::new();
        for piece in tr {
            out.extend(piece.into_iter().map(convert_word));
        }
        Ok(out)
    }
}

impl AsrModel for TinyAsrModel {
    fn engine_name(&self) -> &'static str {
        "tinyasr"
    }

    fn languages(&self) -> Vec<String> {
        self.inner.langs().into_iter().map(str::to_owned).collect()
    }

    fn chunk_ms(&self) -> u32 {
        self.inner.chunk_ms()
    }

    fn create_session<'a>(
        &'a self,
        lang: &str,
        options: SessionOptions,
    ) -> Result<Box<dyn AsrSession + 'a>, AsrError> {
        let session = self.create_typed_session(lang, options)?;
        Ok(Box::new(session))
    }
}

/// TinyASR 实时流式会话适配。
pub struct TinyAsrSession<'m> {
    inner: tinyasr::Session<'m>,
}

impl<'m> TinyAsrSession<'m> {
    /// 以带权重的原始文本来源自动抽取偏置短语（封装 `tinyasr::Session::set_context`）。
    pub fn set_context_sources(&mut self, sources: &[(&str, f32)], score: f32) {
        self.inner.set_context(sources, score);
    }
}

impl AsrSession for TinyAsrSession<'_> {
    fn lang(&self) -> &str {
        self.inner.lang()
    }

    fn push(&mut self, samples: &[f32]) -> Vec<AsrEvent> {
        self.inner
            .push(samples)
            .into_iter()
            .map(convert_event)
            .collect()
    }

    fn finish(&mut self) -> Vec<AsrEvent> {
        self.inner.finish().into_iter().map(convert_event).collect()
    }

    fn set_context_phrases(&mut self, phrases: &[&str], score: f32) {
        self.inner.set_context_phrases(phrases, score);
    }
}

fn convert_word(w: tinyasr::Word) -> Word {
    Word {
        text: w.text,
        start: w.start,
        end: w.end,
        join: w.join,
    }
}

fn convert_event(ev: tinyasr::Event) -> AsrEvent {
    match ev {
        tinyasr::Event::Commit(words) => {
            AsrEvent::Commit(words.into_iter().map(convert_word).collect())
        }
        tinyasr::Event::Replace(words) => {
            AsrEvent::Replace(words.into_iter().map(convert_word).collect())
        }
        tinyasr::Event::Partial { open, tail } => AsrEvent::Partial {
            open: open.into_iter().map(convert_word).collect(),
            tail: tail.into_iter().map(convert_word).collect(),
        },
        tinyasr::Event::Eou { at, p } => AsrEvent::Eou { at, p },
    }
}

fn is_gzip_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gz"))
}

/// 将 `.gz` 模型流式解压到临时文件，配合 `Models::load_file` 按张量流式加载，避免整份解压权重常驻堆内存。
enum MaterializedPath {
    Direct(PathBuf),
    Temp(TempPath),
}

impl MaterializedPath {
    fn open(path: &Path) -> Result<Self, AsrError> {
        if !is_gzip_path(path) {
            if !path.is_file() {
                return Err(AsrError::Io {
                    path: path.to_path_buf(),
                    source: io::Error::new(io::ErrorKind::NotFound, "文件不存在"),
                });
            }
            return Ok(Self::Direct(path.to_path_buf()));
        }
        let file = File::open(path).map_err(|source| AsrError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut decoder = GzDecoder::new(BufReader::new(file));
        let tmp = NamedTempFile::new().map_err(|source| AsrError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        {
            let mut writer = BufWriter::new(tmp.as_file());
            io::copy(&mut decoder, &mut writer).map_err(|source| AsrError::Decompress {
                path: path.to_path_buf(),
                source,
            })?;
            io::Write::flush(&mut writer).map_err(|source| AsrError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        }
        // 关闭写句柄后再交给 load_file 只读打开，确保 Windows 与 macOS 均无共享锁冲突。
        Ok(Self::Temp(tmp.into_temp_path()))
    }

    fn path(&self) -> &Path {
        match self {
            Self::Direct(p) => p.as_path(),
            Self::Temp(t) => t.as_ref(),
        }
    }
}

fn read_maybe_gzip(path: &Path) -> Result<Vec<u8>, AsrError> {
    let file = File::open(path).map_err(|source| AsrError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut out = Vec::new();
    if is_gzip_path(path) {
        let mut decoder = GzDecoder::new(BufReader::new(file));
        decoder
            .read_to_end(&mut out)
            .map_err(|source| AsrError::Decompress {
                path: path.to_path_buf(),
                source,
            })?;
    } else {
        let mut reader = BufReader::new(file);
        reader
            .read_to_end(&mut out)
            .map_err(|source| AsrError::Io {
                path: path.to_path_buf(),
                source,
            })?;
    }
    Ok(out)
}
