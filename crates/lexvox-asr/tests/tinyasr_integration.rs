use lexvox_asr::{
    AsrEngine, AsrError, AsrEvent, AsrModel, LoadOptions, ModelFiles, SAMPLE_RATE, SessionOptions,
    TinyAsrEngine, join_words,
};
use lexvox_models::{ModelDirs, ModelSlot, Scanner, Status};
use std::{env, fs, path::PathBuf, time::Instant};

fn find_zh_model_dir() -> Option<PathBuf> {
    if let Ok(dir) = env::var("LEXVOX_MODEL_DIR") {
        let p = PathBuf::from(dir);
        if p.is_dir() && ModelFiles::from_dir(&p).is_ok() {
            return Some(p);
        }
        return None;
    }
    if let Ok(dirs) = ModelDirs::platform() {
        let candidate = dirs.user.join("tinyasr-zh");
        if candidate.is_dir() && ModelFiles::from_dir(&candidate).is_ok() {
            return Some(candidate);
        }
    }
    let repo_candidate =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/models/zh");
    if repo_candidate.is_dir() && ModelFiles::from_dir(&repo_candidate).is_ok() {
        return Some(repo_candidate);
    }
    None
}

#[test]
fn corrupt_model_files_fail_without_panic() {
    let dir = tempfile::tempdir().expect("创建临时目录");
    let bad_asr = dir.path().join("bad.tzf.gz");
    let bad_vad = dir.path().join("silero_vad.onnx.gz");
    fs::write(&bad_asr, b"not a gzip stream").unwrap();
    fs::write(&bad_vad, b"not a gzip stream").unwrap();

    let engine = TinyAsrEngine::new();
    let files = ModelFiles {
        asr: bad_asr,
        vad: bad_vad,
        para: None,
    };
    let err = engine
        .load(&files, &LoadOptions::default())
        .err()
        .expect("坏 gzip 应报错");
    assert!(
        matches!(err, AsrError::Decompress { .. }),
        "实际错误: {err}"
    );

    let raw_asr = dir.path().join("bad.tzf");
    let raw_vad = dir.path().join("silero_vad.onnx");
    fs::write(&raw_asr, b"NOT_TZF_MAGIC_1234567890").unwrap();
    fs::write(&raw_vad, b"NOT_ONNX").unwrap();
    let raw_files = ModelFiles {
        asr: raw_asr,
        vad: raw_vad,
        para: None,
    };
    let err = engine
        .load(&raw_files, &LoadOptions::default())
        .err()
        .expect("非法 TZF 应报错");
    assert!(matches!(err, AsrError::LoadFailed(_)), "实际错误: {err}");
}

#[test]
fn real_zh_model_load_metadata_and_smoke() {
    let Some(dir) = find_zh_model_dir() else {
        eprintln!("[SKIP] 未找到 zh 模型目录（可通过 LEXVOX_MODEL_DIR 指定），跳过真实加载测试");
        return;
    };
    let files = ModelFiles::from_dir(&dir).expect("定位 zh 模型文件");
    let engine = TinyAsrEngine::new();
    let model = engine
        .load(&files, &LoadOptions::default())
        .expect("加载真实 zh 模型");

    assert_eq!(model.engine_name(), "tinyasr");
    assert_eq!(model.chunk_ms(), 640, "zh 包官方 chunk=32 -> 640ms");
    let langs = model.languages();
    assert!(
        langs.iter().any(|l| l == "zh-Hans"),
        "应包含 zh-Hans，实际: {langs:?}"
    );
    assert!(
        langs.iter().any(|l| l == "zh-Hant"),
        "应包含 zh-Hant，实际: {langs:?}"
    );

    // 一次一语种约束（spec §5.1）
    assert!(matches!(
        model.create_session("", SessionOptions::default()),
        Err(AsrError::InvalidLanguage(_))
    ));
    assert!(matches!(
        model.create_session("zh-Hans,en", SessionOptions::default()),
        Err(AsrError::InvalidLanguage(_))
    ));
    assert!(matches!(
        model.create_session("en", SessionOptions::default()),
        Err(AsrError::InvalidLanguage(_))
    ));

    // spec §4.5.4 冒烟推理：1 秒 16kHz 静音 + finish
    model.smoke_test("zh-Hans").expect("zh-Hans 冒烟推理应通过");
    model.smoke_test("zh-Hant").expect("zh-Hant 冒烟推理应通过");
}

#[test]
fn real_zh_model_streaming_pause_and_finish() {
    let Some(dir) = find_zh_model_dir() else {
        eprintln!("[SKIP] 未找到 zh 模型目录，跳过真实流式管线测试");
        return;
    };
    let Some(samples) = synthesize_smoke_wav_if_available() else {
        eprintln!("[SKIP] 当前环境无法通过 macOS say 生成中文测试音频，跳过流式语音测试");
        return;
    };

    let files = ModelFiles::from_dir(&dir).expect("定位 zh 模型文件");
    let engine = TinyAsrEngine::new();
    let model = engine
        .load(&files, &LoadOptions::default())
        .expect("加载真实 zh 模型");
    let mut session = model
        .create_session("zh-Hans", SessionOptions::default())
        .expect("创建 zh-Hans 会话");
    assert_eq!(session.lang(), "zh-Hans");

    let mut saw_partial = false;
    let mut saw_open_redecode = false;
    let mut committed = Vec::new();
    let mut all_words = Vec::new();

    // 按 spec §3.4 的 12.5ms（200 样本）小帧流式推入，并在语音后补 1.2s 静音触发停顿重解码。
    let mut stream_audio = samples;
    stream_audio.resize(stream_audio.len() + (SAMPLE_RATE as usize * 12 / 10), 0.0);

    for frame in stream_audio.chunks(200) {
        for ev in session.push(frame) {
            match ev {
                AsrEvent::Partial { open, tail } => {
                    if !open.is_empty() || !tail.is_empty() {
                        saw_partial = true;
                    }
                    if !open.is_empty() {
                        saw_open_redecode = true;
                    }
                    for w in open.iter().chain(tail.iter()) {
                        assert!(w.start >= 0.0 && w.end >= w.start, "时间戳异常: {w:?}");
                    }
                }
                AsrEvent::Commit(words) => {
                    for w in &words {
                        assert!(w.start >= 0.0 && w.end >= w.start, "时间戳异常: {w:?}");
                    }
                    all_words.extend(words.clone());
                    committed.extend(words);
                }
                AsrEvent::Replace(words) => {
                    committed = words;
                }
                AsrEvent::Eou { at, p } => {
                    assert!(
                        at >= 0.0 && (0.0..=1.0).contains(&p),
                        "EOU 范围异常: at={at}, p={p}"
                    );
                }
            }
        }
    }

    for ev in session.finish() {
        match ev {
            AsrEvent::Commit(words) => {
                for w in &words {
                    assert!(w.start >= 0.0 && w.end >= w.start, "时间戳异常: {w:?}");
                }
                all_words.extend(words.clone());
                committed.extend(words);
            }
            AsrEvent::Replace(words) => {
                committed = words;
            }
            _ => {}
        }
    }

    let text = join_words(&committed);
    assert!(saw_partial, "流式 push 应产生 Partial 增量输出");
    assert!(
        saw_open_redecode,
        "停顿处应触发全上下文重解码（Partial.open 非空）"
    );
    assert!(!text.trim().is_empty(), "finish 定稿输出不应为空");
    assert!(!all_words.is_empty(), "应产出带时间戳的 Word");
}

#[test]
fn real_zh_model_works_with_lexvox_models_slot() {
    let Some(dir) = find_zh_model_dir() else {
        eprintln!("[SKIP] 未找到 zh 模型目录，跳过 lexvox-models 联调测试");
        return;
    };
    if !dir.join("manifest.json").is_file() {
        eprintln!("[SKIP] zh 模型目录未含 manifest.json，跳过 lexvox-models 联调测试");
        return;
    }
    let Some(parent) = dir.parent() else {
        return;
    };
    let empty_builtin = tempfile::tempdir().expect("创建空内置目录");
    let dirs = ModelDirs {
        builtin: empty_builtin.path().to_path_buf(),
        user: parent.to_path_buf(),
    };
    let mut scanner = Scanner::new(dirs);
    let rows = scanner.rescan();
    let pkg = rows
        .into_iter()
        .find_map(|row| match row.status {
            Status::Ready(pkg) if pkg.id == "tinyasr-zh" => Some(pkg),
            _ => None,
        })
        .expect("Scanner 应校验通过 tinyasr-zh 清单");

    let slot: ModelSlot<Box<dyn AsrModel>> = ModelSlot::new();
    let handle = slot
        .switch(
            &pkg,
            |p| {
                let files = ModelFiles::from_paths(&p.files).ok()?;
                TinyAsrEngine::new()
                    .load(&files, &LoadOptions::default())
                    .ok()
            },
            |model, lang, silence| {
                let Ok(mut session) = model.create_session(lang, SessionOptions::default()) else {
                    return false;
                };
                let _ = session.push(silence);
                let _ = session.finish();
                true
            },
        )
        .expect("发起切换线程");
    let started = Instant::now();
    handle
        .join()
        .expect("切换线程不 panic")
        .expect("切换应成功");
    let active = slot.current().expect("活动模型已就位");
    assert_eq!(active.package.id, "tinyasr-zh");
    assert_eq!(active.model.chunk_ms(), 640);
    assert!(started.elapsed().as_secs() < 60);
}

#[cfg(target_os = "macos")]
fn synthesize_smoke_wav_if_available() -> Option<Vec<f32>> {
    use std::process::Command;

    let tmp = tempfile::tempdir().ok()?;
    let aiff = tmp.path().join("smoke.aiff");
    let wav = tmp.path().join("smoke.wav");
    let st1 = Command::new("say")
        .args(["-v", "Tingting", "-o"])
        .arg(&aiff)
        .arg("根据民法典第三百五十六条规定，违约金五万元整。")
        .status()
        .ok()?;
    if !st1.success() {
        return None;
    }
    let st2 = Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
        .arg(&aiff)
        .arg(&wav)
        .status()
        .ok()?;
    if !st2.success() {
        return None;
    }
    read_pcm16_wav(&wav).ok()
}

#[cfg(not(target_os = "macos"))]
fn synthesize_smoke_wav_if_available() -> Option<Vec<f32>> {
    None
}

#[cfg(target_os = "macos")]
fn read_pcm16_wav(path: &std::path::Path) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("非 RIFF/WAVE 文件".into());
    }
    let mut pos = 12usize;
    let mut data_slice: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if pos + len > bytes.len() {
            break;
        }
        if id == b"data" {
            data_slice = Some(&bytes[pos..pos + len]);
            break;
        }
        pos += len + (len & 1);
    }
    let pcm = data_slice.ok_or("未找到 data 块")?;
    let mut out = Vec::with_capacity(pcm.len() / 2);
    for chunk in pcm.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]);
        out.push(f32::from(s) / 32768.0);
    }
    Ok(out)
}
