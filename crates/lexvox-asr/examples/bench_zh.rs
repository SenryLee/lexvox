//! V1 流式基准与中文法律句冒烟程序。
//!
//! 运行示例：
//! `cargo run --release -p lexvox-asr --example bench_zh`
//!
//! 可选参数：
//! - `--model-dir <PATH>`：指定包含 `zh.tzf.gz` 与 `silero_vad.onnx.gz`（及可选 `tinypar.tpar.gz`）的目录
//! - `--threads <N>`：推理线程数（默认 1，可对比多线程，如 macOS 性能核数 `hw.perflevel0.physicalcpu`）
//! - `--repeats <N>`：每条测试音频的重复测量次数（默认 5）
//! - `--low-cpu`：启用 TinyASR `Options::low_cpu`（拉开流式周期重解码间隔）
//! - `--skip-paced`：跳过实时推送延迟测试（仅测非节流算力 RTF）
//! - `--no-para`：不加载 `tinypar` 段落模型

use lexvox_asr::{
    AsrEvent, AsrModel, AsrSession, DEFAULT_BEAM, LoadOptions, ModelFiles, SAMPLE_RATE,
    SessionOptions, TINYASR_LOCKED_REV, TinyAsrEngine, TinyAsrModel, join_words,
    tinyasr_api_version,
};
use std::{
    env,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const FRAME_SAMPLES: usize = 200; // 12.5 ms @ 16 kHz（spec §3.4）
const TRAILING_SILENCE_MS: usize = 1200;

struct LegalCase {
    id: &'static str,
    text: &'static str,
}

#[cfg(target_os = "macos")]
const LEGAL_CASES: &[LegalCase] = &[
    LegalCase {
        id: "L1",
        text: "根据中华人民共和国民法典第三百五十六条的规定，建设用地使用权转让、互换、出资或者赠与的，附着于该土地上的建筑物应当一并处分。",
    },
    LegalCase {
        id: "L2",
        text: "被告应当于本判决生效之日起十日内，向原告支付违约金人民币五万元整，并承担本案全部诉讼费用。",
    },
    LegalCase {
        id: "L3",
        text: "当事人对已经发生法律效力的判决、裁定，认为有错误的，可以向上一级人民法院申请再审，但不停止判决、裁定的执行。",
    },
    LegalCase {
        id: "L4",
        text: "原告提交的证据不足以证明双方存在书面借款合同关系，依照民事诉讼法的相关规定，驳回原告的诉讼请求。",
    },
];

struct Config {
    model_dir: PathBuf,
    threads: usize,
    repeats: usize,
    low_cpu: bool,
    run_paced: bool,
    with_para: bool,
}

struct StreamRunStats {
    first_word_wall_ms: Option<f64>,
    first_word_audio_ms: Option<f64>,
    cpu_decode_ms: f64,
    partial_events: usize,
    open_redecode_events: usize,
    eou_events: usize,
    commit_events: usize,
    replace_events: usize,
    first_partial_text: String,
    final_text: String,
}

fn main() {
    let cfg = parse_args();
    println!("=== LexVox V1 TinyASR 中文流式基准 ===");
    println!(
        "锁定 tinyasr rev: {TINYASR_LOCKED_REV} (API v{})",
        tinyasr_api_version()
    );
    println!("模型目录: {}", cfg.model_dir.display());
    println!(
        "配置: threads={}, repeats={}, frame={} samples (12.5ms), beam={DEFAULT_BEAM}, low_cpu={}, tinypar={}",
        cfg.threads, cfg.repeats, FRAME_SAMPLES, cfg.low_cpu, cfg.with_para
    );

    let rss_before = sample_rss_kib();
    print_rss("模型加载前（空进程）", rss_before);

    let mut files = ModelFiles::from_dir(&cfg.model_dir).unwrap_or_else(|e| {
        eprintln!("错误: {e}");
        std::process::exit(1);
    });
    if !cfg.with_para {
        files.para = None;
    }

    let load_start = Instant::now();
    let model = TinyAsrEngine::new()
        .load_typed(
            &files,
            &LoadOptions {
                threads: Some(cfg.threads),
            },
        )
        .unwrap_or_else(|e| {
            eprintln!("加载模型失败: {e}");
            std::process::exit(1);
        });
    let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "模型加载耗时: {:.1} ms | langs={:?} | chunk_ms={} ms",
        load_ms,
        model.languages(),
        model.chunk_ms()
    );

    let rss_after_load = sample_rss_kib();
    print_rss("模型加载后（驻留未推理）", rss_after_load);

    // 预热：1 秒静音冒烟（spec §3.4）
    let warmup_start = Instant::now();
    model.smoke_test("zh-Hans").expect("zh-Hans 静音预热失败");
    println!(
        "静音预热耗时: {:.1} ms",
        warmup_start.elapsed().as_secs_f64() * 1000.0
    );

    // 生成测试音频（macOS `say`）
    let audio_cases = prepare_audio_cases();
    println!(
        "\n已准备 {} 条 macOS say 普通话法律句（16kHz mono PCM16，去前导静音）：",
        audio_cases.len()
    );
    for (case, pcm, lead_trimmed_ms) in &audio_cases {
        println!(
            "  - {}: 音频时长 {:.2}s（裁去前导静音 {:.0}ms）",
            case.id,
            pcm.len() as f64 / f64::from(SAMPLE_RATE),
            lead_trimmed_ms
        );
    }

    // 1. 算力基准（非节流，测纯解码耗时与 RTF，重复 repeats 次）
    println!(
        "\n--- [1] 非节流流式算力基准（RTF 与纯解码首字耗时，重复 {} 次） ---",
        cfg.repeats
    );
    let mut all_unpaced_first_ms = Vec::new();
    let mut all_audio_pos_first_ms = Vec::new();
    let mut total_audio_s = 0.0_f64;
    let mut total_proc_s = 0.0_f64;
    let mut total_offline_proc_s = 0.0_f64;
    let mut total_offline_audio_s = 0.0_f64;

    for (case, pcm, _) in &audio_cases {
        let audio_s = pcm.len() as f64 / f64::from(SAMPLE_RATE);
        let mut case_rtfs = Vec::new();
        let mut case_first_ms = Vec::new();
        let mut last_run: Option<StreamRunStats> = None;

        for _ in 0..cfg.repeats {
            let stats = run_streaming(&model, pcm, false, cfg.low_cpu);
            let proc_s = stats.cpu_decode_ms / 1000.0;
            let rtf = proc_s / audio_s;
            case_rtfs.push(rtf);
            total_audio_s += audio_s;
            total_proc_s += proc_s;
            if let Some(ms) = stats.first_word_wall_ms {
                case_first_ms.push(ms);
                all_unpaced_first_ms.push(ms);
            }
            if let Some(ams) = stats.first_word_audio_ms {
                all_audio_pos_first_ms.push(ams);
            }
            last_run = Some(stats);
        }

        let rtf_mean = mean(&case_rtfs);
        let rtf_p50 = percentile(&case_rtfs, 50.0);
        let rtf_p95 = percentile(&case_rtfs, 95.0);
        let speedup = 1.0 / rtf_mean;
        let run = last_run.unwrap();
        let off_t0 = Instant::now();
        let offline_words = model
            .transcribe_full_context("zh-Hans", pcm, DEFAULT_BEAM)
            .expect("二遍转写失败");
        let off_s = off_t0.elapsed().as_secs_f64();
        total_offline_proc_s += off_s;
        total_offline_audio_s += audio_s;
        let offline_text = join_words(&offline_words);

        println!(
            "{}: audio={:.2}s | 流式 RTF(proc/audio) mean={:.4} p50={:.4} p95={:.4} ({:.1}x 实时) | 离线二遍 RTF={:.4} ({:.1}x) | 非节流首字={:.1}ms | 首字音频位置={:.0}ms",
            case.id,
            audio_s,
            rtf_mean,
            rtf_p50,
            rtf_p95,
            speedup,
            off_s / audio_s,
            audio_s / off_s,
            mean(&case_first_ms),
            run.first_word_audio_ms.unwrap_or(-1.0),
        );
        println!(
            "    事件计数: partial={} (含停顿重解 open={}), eou={}, commit={}, replace={}",
            run.partial_events,
            run.open_redecode_events,
            run.eou_events,
            run.commit_events,
            run.replace_events
        );
        println!("    原文:     {}", case.text);
        println!("    流式首批: {}", run.first_partial_text);
        println!("    流式定稿: {}", run.final_text);
        println!("    离线二遍: {}", offline_text);
    }

    let overall_rtf = total_proc_s / total_audio_s;
    let offline_rtf = total_offline_proc_s / total_offline_audio_s;
    println!(
        "\n汇总流式 RTF（按 spec §13 定义 处理耗时/音频时长）: {:.4}（倒数 音频/耗时 = {:.1}x 实时；总音频 {:.2}s，总解码 {:.2}s）",
        overall_rtf,
        1.0 / overall_rtf,
        total_audio_s,
        total_proc_s
    );
    println!(
        "汇总离线全上下文二遍 RTF: {:.4}（{:.1}x 实时；总音频 {:.2}s，总解码 {:.2}s）",
        offline_rtf,
        1.0 / offline_rtf,
        total_offline_audio_s,
        total_offline_proc_s
    );
    println!(
        "汇总非节流首字解码耗时: P50={:.1}ms, P95={:.1}ms, min={:.1}ms, max={:.1}ms (n={})",
        percentile(&all_unpaced_first_ms, 50.0),
        percentile(&all_unpaced_first_ms, 95.0),
        min_val(&all_unpaced_first_ms),
        max_val(&all_unpaced_first_ms),
        all_unpaced_first_ms.len()
    );
    println!(
        "汇总首字出现时已喂入音频时长: P50={:.0}ms, P95={:.0}ms",
        percentile(&all_audio_pos_first_ms, 50.0),
        percentile(&all_audio_pos_first_ms, 95.0),
    );

    // 2. 实时节流模拟（每 12.5ms 推送 200 样本，模拟真实麦克风到达节奏，测真实 L1 首字延迟与实时 CPU RTF）
    if cfg.run_paced {
        let paced_repeats = cfg.repeats.min(3);
        println!(
            "\n--- [2] 实时推送 L1 首字延迟与实时态 RTF 基准（12.5ms/帧单调时钟节流，每句 {} 次，共 {} 次） ---",
            paced_repeats,
            paced_repeats * audio_cases.len()
        );
        let mut paced_first_ms = Vec::new();
        let mut paced_cpu_s = 0.0_f64;
        let mut paced_audio_s = 0.0_f64;
        for (case, pcm, _) in &audio_cases {
            let audio_s = pcm.len() as f64 / f64::from(SAMPLE_RATE);
            let mut per_case = Vec::new();
            let mut per_case_rtf = Vec::new();
            for _ in 0..paced_repeats {
                let stats = run_streaming(&model, pcm, true, cfg.low_cpu);
                let cpu_s = stats.cpu_decode_ms / 1000.0;
                paced_cpu_s += cpu_s;
                paced_audio_s += audio_s;
                per_case_rtf.push(cpu_s / audio_s);
                if let Some(ms) = stats.first_word_wall_ms {
                    per_case.push(ms);
                    paced_first_ms.push(ms);
                }
            }
            println!(
                "  {}: 实时 L1 首字 P50={:.1}ms, max={:.1}ms | 实时态纯解码 RTF={:.4} ({:.1}x) | 样本: {:?}",
                case.id,
                percentile(&per_case, 50.0),
                max_val(&per_case),
                mean(&per_case_rtf),
                1.0 / mean(&per_case_rtf),
                per_case
                    .iter()
                    .map(|v| format!("{v:.1}ms"))
                    .collect::<Vec<_>>()
            );
        }
        let paced_rtf = paced_cpu_s / paced_audio_s;
        println!(
            "汇总实时 L1 首字延迟: P50={:.1}ms, P95={:.1}ms, min={:.1}ms, max={:.1}ms (n={})",
            percentile(&paced_first_ms, 50.0),
            percentile(&paced_first_ms, 95.0),
            min_val(&paced_first_ms),
            max_val(&paced_first_ms),
            paced_first_ms.len()
        );
        println!(
            "汇总实时态纯解码 RTF（扣除节流 sleep）: {:.4}（{:.1}x 实时）",
            paced_rtf,
            1.0 / paced_rtf
        );
    }

    // 3. 稳态内存采样（模型驻留 + 推理完成后，每秒 1 次共 5 次）
    println!("\n--- [3] 稳态内存采样（模型驻留且完成流式推理后，每秒 1 次共 5 次） ---");
    let mut rss_samples = Vec::new();
    for i in 0..5 {
        if i > 0 {
            thread::sleep(Duration::from_secs(1));
        }
        if let Some(kib) = sample_rss_kib() {
            rss_samples.push(kib as f64);
            print_rss(&format!("稳态采样 #{}/5", i + 1), Some(kib));
        }
    }
    if !rss_samples.is_empty() {
        let med_kib = percentile(&rss_samples, 50.0);
        let max_kib = max_val(&rss_samples);
        println!(
            "稳态 RSS 汇总: 中位 {:.2} MB ({:.2} MiB) | 峰值 {:.2} MB ({:.2} MiB)",
            kib_to_mb(med_kib),
            med_kib / 1024.0,
            kib_to_mb(max_kib),
            max_kib / 1024.0,
        );
    }
    print_footprint_if_available();
}

fn run_streaming(
    model: &TinyAsrModel,
    speech_pcm: &[f32],
    paced: bool,
    low_cpu: bool,
) -> StreamRunStats {
    let mut audio =
        Vec::with_capacity(speech_pcm.len() + (SAMPLE_RATE as usize * TRAILING_SILENCE_MS / 1000));
    audio.extend_from_slice(speech_pcm);
    audio.resize(
        speech_pcm.len() + (SAMPLE_RATE as usize * TRAILING_SILENCE_MS / 1000),
        0.0,
    );

    let mut session = model
        .create_typed_session(
            "zh-Hans",
            SessionOptions {
                low_cpu,
                ..SessionOptions::default()
            },
        )
        .expect("创建 zh-Hans 会话失败");

    let t0 = Instant::now();
    let mut cpu_decode_ns = 0_u128;
    let mut samples_fed = 0usize;
    let mut first_word_wall_ms = None;
    let mut first_word_audio_ms = None;
    let mut partial_events = 0usize;
    let mut open_redecode_events = 0usize;
    let mut eou_events = 0usize;
    let mut commit_events = 0usize;
    let mut replace_events = 0usize;
    let mut first_partial_text = String::new();
    let mut committed = Vec::new();

    for frame in audio.chunks(FRAME_SAMPLES) {
        samples_fed += frame.len();
        if paced {
            let target = Duration::from_secs_f64(samples_fed as f64 / f64::from(SAMPLE_RATE));
            if let Some(wait) = target.checked_sub(t0.elapsed()) {
                thread::sleep(wait);
            }
        }
        let step_t0 = Instant::now();
        let events = session.push(frame);
        cpu_decode_ns += step_t0.elapsed().as_nanos();
        for ev in events {
            match ev {
                AsrEvent::Partial { open, tail } => {
                    partial_events += 1;
                    if !open.is_empty() {
                        open_redecode_events += 1;
                    }
                    let has_words = !open.is_empty() || !tail.is_empty();
                    if has_words && first_word_wall_ms.is_none() {
                        first_word_wall_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
                        first_word_audio_ms =
                            Some(samples_fed as f64 * 1000.0 / f64::from(SAMPLE_RATE));
                        let combined: Vec<_> = open.into_iter().chain(tail).collect();
                        first_partial_text = join_words(&combined);
                    }
                }
                AsrEvent::Commit(words) => {
                    commit_events += 1;
                    if !words.is_empty() && first_word_wall_ms.is_none() {
                        first_word_wall_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
                        first_word_audio_ms =
                            Some(samples_fed as f64 * 1000.0 / f64::from(SAMPLE_RATE));
                        first_partial_text = join_words(&words);
                    }
                    committed.extend(words);
                }
                AsrEvent::Replace(words) => {
                    replace_events += 1;
                    committed = words;
                }
                AsrEvent::Eou { .. } => {
                    eou_events += 1;
                }
            }
        }
    }

    let fin_t0 = Instant::now();
    let fin_events = session.finish();
    cpu_decode_ns += fin_t0.elapsed().as_nanos();
    for ev in fin_events {
        match ev {
            AsrEvent::Commit(words) => {
                commit_events += 1;
                if !words.is_empty() && first_word_wall_ms.is_none() {
                    first_word_wall_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
                    first_word_audio_ms =
                        Some(samples_fed as f64 * 1000.0 / f64::from(SAMPLE_RATE));
                }
                committed.extend(words);
            }
            AsrEvent::Replace(words) => {
                replace_events += 1;
                committed = words;
            }
            AsrEvent::Eou { .. } => eou_events += 1,
            AsrEvent::Partial { .. } => partial_events += 1,
        }
    }

    StreamRunStats {
        first_word_wall_ms,
        first_word_audio_ms,
        cpu_decode_ms: cpu_decode_ns as f64 / 1_000_000.0,
        partial_events,
        open_redecode_events,
        eou_events,
        commit_events,
        replace_events,
        first_partial_text,
        final_text: join_words(&committed),
    }
}

#[cfg(target_os = "macos")]
fn prepare_audio_cases() -> Vec<(&'static LegalCase, Vec<f32>, f64)> {
    use std::process::Command;

    let tmp = tempfile::tempdir().expect("创建临时音频目录");
    let mut cases = Vec::new();
    for case in LEGAL_CASES {
        let aiff = tmp.path().join(format!("{}.aiff", case.id));
        let wav = tmp.path().join(format!("{}.wav", case.id));
        let st1 = Command::new("say")
            .args(["-v", "Tingting", "-o"])
            .arg(&aiff)
            .arg(case.text)
            .status()
            .expect("调用 macOS say 失败");
        assert!(st1.success(), "say 生成 {} 失败", case.id);
        let st2 = Command::new("afconvert")
            .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
            .arg(&aiff)
            .arg(&wav)
            .status()
            .expect("调用 afconvert 失败");
        assert!(st2.success(), "afconvert 转换 {} 失败", case.id);
        let raw = read_pcm16_wav(&wav).expect("读取 wav 失败");
        let (trimmed, lead_ms) = trim_leading_silence(&raw, 0.01);
        cases.push((case, trimmed, lead_ms));
    }
    cases
}

#[cfg(not(target_os = "macos"))]
fn prepare_audio_cases() -> Vec<(&'static LegalCase, Vec<f32>, f64)> {
    eprintln!("当前基准示例依赖 macOS `say` 生成中文测试音频，非 macOS 平台请传入自定义 wav。");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn trim_leading_silence(samples: &[f32], threshold: f32) -> (Vec<f32>, f64) {
    let first = samples
        .iter()
        .position(|s| s.abs() >= threshold)
        .unwrap_or(0);
    // 保留发声前 20ms 过渡，避免切掉辅音起音
    let keep_from = first.saturating_sub(320);
    let trimmed_ms = keep_from as f64 * 1000.0 / f64::from(SAMPLE_RATE);
    (samples[keep_from..].to_vec(), trimmed_ms)
}

#[cfg(target_os = "macos")]
fn read_pcm16_wav(path: &std::path::Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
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

fn parse_args() -> Config {
    let mut model_dir = env::var_os("LEXVOX_MODEL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(default_model_dir);
    let mut threads = 1usize;
    let mut repeats = 5usize;
    let mut low_cpu = false;
    let mut run_paced = true;
    let mut with_para = true;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model-dir" => {
                model_dir = PathBuf::from(args.next().expect("--model-dir 需要路径参数"));
            }
            "--threads" => {
                threads = args
                    .next()
                    .expect("--threads 需要正整数")
                    .parse()
                    .expect("--threads 解析失败");
            }
            "--repeats" => {
                repeats = args
                    .next()
                    .expect("--repeats 需要正整数")
                    .parse()
                    .expect("--repeats 解析失败");
            }
            "--low-cpu" => low_cpu = true,
            "--skip-paced" => run_paced = false,
            "--no-para" => with_para = false,
            other => {
                eprintln!("未知参数: {other}");
                std::process::exit(2);
            }
        }
    }
    Config {
        model_dir,
        threads: threads.max(1),
        repeats: repeats.max(1),
        low_cpu,
        run_paced,
        with_para,
    }
}

fn default_model_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::home_dir() {
            let p = home.join("Library/Application Support/LexVox/models/tinyasr-zh");
            if p.is_dir() {
                return p;
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            let p = PathBuf::from(local).join("LexVox/models/tinyasr-zh");
            if p.is_dir() {
                return p;
            }
        }
    }
    PathBuf::from("resources/models/zh")
}

#[cfg(target_os = "macos")]
fn sample_rss_kib() -> Option<u64> {
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("/bin/ps")
        .args(["-p", &pid, "-o", "rss="])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

#[cfg(not(target_os = "macos"))]
fn sample_rss_kib() -> Option<u64> {
    None
}

#[cfg(target_os = "macos")]
fn print_footprint_if_available() {
    let pid = std::process::id().to_string();
    if let Ok(out) = std::process::Command::new("/usr/bin/footprint")
        .args(["-p", &pid, "-f", "bytes"])
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if line.contains("phys_footprint") {
                println!("macOS footprint 交叉校验: {}", line.trim());
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn print_footprint_if_available() {}

fn print_rss(label: &str, kib: Option<u64>) {
    if let Some(k) = kib {
        println!(
            "RSS [{label}]: {k} KiB = {:.2} MB ({:.2} MiB)",
            kib_to_mb(k as f64),
            k as f64 / 1024.0
        );
    } else {
        println!("RSS [{label}]: 当前平台未采集");
    }
}

fn kib_to_mb(kib: f64) -> f64 {
    kib * 1024.0 / 1_000_000.0
}

fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    xs.iter().sum::<f64>() / xs.len() as f64
}

fn percentile(xs: &[f64], p: f64) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    let mut sorted = xs.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let idx = ((p / 100.0) * (sorted.len().saturating_sub(1) as f64)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn min_val(xs: &[f64]) -> f64 {
    xs.iter().copied().fold(f64::INFINITY, f64::min)
}

fn max_val(xs: &[f64]) -> f64 {
    xs.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}
