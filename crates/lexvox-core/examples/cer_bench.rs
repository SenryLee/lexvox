use lexvox_asr::{AsrEngine, AsrModel, LoadOptions, ModelFiles, TinyAsrEngine};
use lexvox_audio::{AudioFrame, FRAME_SAMPLES, MonoResampler, TARGET_SAMPLE_RATE, read_wav_mono_16k};
use lexvox_core::{DictationCoordinator, FinalizeReason, PipelineConfig, VadConfig};
use lexvox_lexicon::{LegalLexicon, PostProcessor};
use lexvox_store::{BiasStrength, LexiconConfig, NumberNormMode, UserLexiconEntry};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Debug)]
struct Sample {
    id: String,
    category: String,
    voice: String,
    _rate: u32,
    wav48: PathBuf,
    wav16: PathBuf,
    reference: String,
}

#[derive(Clone, Copy, Debug)]
enum FrontendMode {
    Linear48,
    Linear48Norm,
    SincFir48,
    Afconvert16,
    Linear48Quiet,
    Linear48QuietNorm,
    SincFir48QuietNorm,
}

#[derive(Clone, Debug)]
struct RunSpec {
    name: String,
    beam: usize,
    low_cpu: bool,
    silence_endpoint_ms: u64,
    speech_rms_threshold: f32,
    pre_roll_ms: u64,
    gate_initial_silence: bool,
    frontend: FrontendMode,
    bias_strength: BiasStrength,
    use_post_processor: bool,
    curated_core_bias: bool,
    inject_mid_pause_ms: u64,
    disable_energy_endpoint: bool,
}

impl Default for RunSpec {
    fn default() -> Self {
        Self {
            name: "baseline".into(),
            beam: 4,
            low_cpu: true,
            silence_endpoint_ms: 1600,
            speech_rms_threshold: 0.012,
            pre_roll_ms: 240,
            gate_initial_silence: false,
            frontend: FrontendMode::Linear48,
            bias_strength: BiasStrength::Standard,
            use_post_processor: true,
            curated_core_bias: false,
            inject_mid_pause_ms: 0,
            disable_energy_endpoint: false,
        }
    }
}

#[derive(Default, Debug)]
struct ErrorCounts {
    homophone: usize,
    truncation_del: usize,
    number_form: usize,
    punctuation: usize,
    proper_noun: usize,
    other: usize,
}

#[derive(Default, Debug)]
struct BenchSummary {
    total_ref_chars_full: usize,
    total_edits_full: usize,
    total_ref_chars_nopunct: usize,
    total_edits_nopunct: usize,
    total_audio_secs: f64,
    total_proc_secs: f64,
    total_partial_updates: u64,
    first_partial_audio_ms_sum: f64,
    first_partial_count: usize,
    errors: ErrorCounts,
    sample_outputs: Vec<(String, String, String, f64)>,
}

impl BenchSummary {
    fn cer_full(&self) -> f64 {
        if self.total_ref_chars_full == 0 {
            0.0
        } else {
            self.total_edits_full as f64 / self.total_ref_chars_full as f64 * 100.0
        }
    }

    fn cer_nopunct(&self) -> f64 {
        if self.total_ref_chars_nopunct == 0 {
            0.0
        } else {
            self.total_edits_nopunct as f64 / self.total_ref_chars_nopunct as f64 * 100.0
        }
    }

    fn rtf(&self) -> f64 {
        if self.total_audio_secs <= 0.0 {
            0.0
        } else {
            self.total_proc_secs / self.total_audio_secs
        }
    }

    fn avg_first_partial_ms(&self) -> f64 {
        if self.first_partial_count == 0 {
            0.0
        } else {
            self.first_partial_audio_ms_sum / self.first_partial_count as f64
        }
    }
}

fn load_samples(tsv_path: &Path) -> Vec<Sample> {
    let raw = fs::read_to_string(tsv_path).expect("读取测试集 TSV 失败");
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split('\t').collect();
        if cols.len() < 7 {
            continue;
        }
        out.push(Sample {
            id: cols[0].to_owned(),
            category: cols[1].to_owned(),
            voice: cols[2].to_owned(),
            _rate: cols[3].parse().unwrap_or(190),
            wav48: PathBuf::from(cols[4]),
            wav16: PathBuf::from(cols[5]),
            reference: cols[6].to_owned(),
        });
    }
    out
}

/// 读取 48kHz WAV 原始浮点样本（混单但不降采样），用于前端重采样与增益消融对比。
fn read_wav_raw_mono(path: &Path) -> (Vec<f32>, u32) {
    let bytes = fs::read(path).expect("读取 wav 失败");
    let mut pos = 12usize;
    let mut ch = 1usize;
    let mut sr = 48000u32;
    let mut raw: &[u8] = &[];
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if pos + len > bytes.len() {
            break;
        }
        let body = &bytes[pos..pos + len];
        if id == b"fmt " && body.len() >= 16 {
            ch = u16::from_le_bytes([body[2], body[3]]) as usize;
            sr = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
        } else if id == b"data" {
            raw = body;
        }
        pos += len + (len & 1);
    }
    let samples: Vec<f32> = raw
        .chunks_exact(2)
        .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32768.0)
        .collect();
    if ch <= 1 {
        return (samples, sr);
    }
    let inv = 1.0 / ch as f32;
    let mono: Vec<f32> = samples
        .chunks_exact(ch)
        .map(|f| (f.iter().copied().sum::<f32>() * inv).clamp(-1.0, 1.0))
        .collect();
    (mono, sr)
}

/// 33 阶 Hann 窗低通 Sinc 抗混叠重采样器（截止频率 0.45 * out_rate ≈ 7.2 kHz）。
fn resample_sinc_fir(mono: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if in_rate == out_rate {
        return mono.to_vec();
    }
    let ratio = f64::from(in_rate) / f64::from(out_rate);
    let cutoff = (0.45 / ratio).min(0.45);
    let half_taps: isize = 16;
    let taps_len = (half_taps * 2 + 1) as usize;
    let mut kernel = vec![0.0_f64; taps_len];
    let mut sum = 0.0_f64;
    for i in -half_taps..=half_taps {
        let idx = (i + half_taps) as usize;
        let x = i as f64;
        let sinc = if i == 0 {
            2.0 * cutoff
        } else {
            let arg = std::f64::consts::PI * x;
            (2.0 * cutoff * arg).sin() / arg
        };
        let win = 0.54
            - 0.46
                * (2.0 * std::f64::consts::PI * idx as f64 / (taps_len - 1) as f64).cos();
        let v = sinc * win;
        kernel[idx] = v;
        sum += v;
    }
    for k in &mut kernel {
        *k /= sum;
    }

    let out_len = ((mono.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for o in 0..out_len {
        let center = o as f64 * ratio;
        let c_idx = center.floor() as isize;
        let frac = center - c_idx as f64;
        // 对齐相邻两点线性插值 + 低通滤波核
        let mut acc0 = 0.0_f64;
        let mut acc1 = 0.0_f64;
        for t in -half_taps..=half_taps {
            let k = kernel[(t + half_taps) as usize];
            let p0 = (c_idx + t).clamp(0, mono.len() as isize - 1) as usize;
            let p1 = (c_idx + 1 + t).clamp(0, mono.len() as isize - 1) as usize;
            acc0 += f64::from(mono[p0]) * k;
            acc1 += f64::from(mono[p1]) * k;
        }
        let val = acc0 + (acc1 - acc0) * frac;
        out.push((val as f32).clamp(-1.0, 1.0));
    }
    out
}

/// 实时流式兼容的软限幅 AGC + 去直流偏置（将轻声麦克风拉回 -18 dBFS 附近，防过爆削波）。
fn normalize_streaming_agc(samples: &[f32]) -> Vec<f32> {
    if samples.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(samples.len());
    let mut dc = 0.0_f32;
    let mut env = 0.02_f32;
    let target_rms = 0.14_f32;
    let max_gain = 10.0_f32;
    let min_gain = 1.0_f32;

    for &raw in samples {
        // 一阶高通去直流 (~15 Hz @ 16 kHz)
        dc = 0.995 * dc + 0.005 * raw;
        let x = raw - dc;
        let abs_x = x.abs();
        // 快速起音、慢速释放包络（仅对高于底噪的语音段跟踪）
        if abs_x > env {
            env = 0.96 * env + 0.04 * abs_x;
        } else if abs_x > 0.004 {
            env = 0.9992 * env + 0.0008 * abs_x;
        }
        let gain = (target_rms / env.max(0.015)).clamp(min_gain, max_gain);
        // 软限幅防削波失真
        let y = (x * gain).tanh();
        out.push(y);
    }
    out
}

fn prepare_audio(sample: &Sample, frontend: FrontendMode, inject_mid_pause_ms: u64) -> Vec<f32> {
    let mut pcm = match frontend {
        FrontendMode::Afconvert16 => read_wav_mono_16k(&sample.wav16).expect("读 16k wav 失败"),
        FrontendMode::Linear48 => {
            let (mono, sr) = read_wav_raw_mono(&sample.wav48);
            let mut resampler = MonoResampler::new(sr, 1, TARGET_SAMPLE_RATE, FRAME_SAMPLES);
            let mut out = Vec::new();
            resampler.push_interleaved_f32(&mono, |f| out.extend_from_slice(&f));
            if let Some(rem) = resampler.flush_remainder() {
                out.extend_from_slice(&rem);
            }
            out
        }
        FrontendMode::Linear48Norm => {
            let (mono, sr) = read_wav_raw_mono(&sample.wav48);
            let mut resampler =
                MonoResampler::new(sr, 1, TARGET_SAMPLE_RATE, FRAME_SAMPLES).with_agc(true);
            let mut out = Vec::new();
            resampler.push_interleaved_f32(&mono, |f| out.extend_from_slice(&f));
            if let Some(rem) = resampler.flush_remainder() {
                out.extend_from_slice(&rem);
            }
            out
        }
        FrontendMode::SincFir48 => {
            let (mono, sr) = read_wav_raw_mono(&sample.wav48);
            resample_sinc_fir(&mono, sr, TARGET_SAMPLE_RATE)
        }
        FrontendMode::Linear48Quiet => {
            let (mut mono, sr) = read_wav_raw_mono(&sample.wav48);
            // 模拟笔记本麦克风轻声 -20 dB (×0.10) + 微弱静室底噪
            for (i, s) in mono.iter_mut().enumerate() {
                let noise = (i as f32 * 0.37).sin() * 0.0012;
                *s = (*s * 0.10 + noise).clamp(-1.0, 1.0);
            }
            let mut resampler = MonoResampler::new(sr, 1, TARGET_SAMPLE_RATE, FRAME_SAMPLES);
            let mut out = Vec::new();
            resampler.push_interleaved_f32(&mono, |f| out.extend_from_slice(&f));
            if let Some(rem) = resampler.flush_remainder() {
                out.extend_from_slice(&rem);
            }
            out
        }
        FrontendMode::Linear48QuietNorm => {
            let pcm = prepare_audio(sample, FrontendMode::Linear48Quiet, 0);
            normalize_streaming_agc(&pcm)
        }
        FrontendMode::SincFir48QuietNorm => {
            let (mut mono, sr) = read_wav_raw_mono(&sample.wav48);
            for (i, s) in mono.iter_mut().enumerate() {
                let noise = (i as f32 * 0.37).sin() * 0.0012;
                *s = (*s * 0.10 + noise).clamp(-1.0, 1.0);
            }
            let resampled = resample_sinc_fir(&mono, sr, TARGET_SAMPLE_RATE);
            normalize_streaming_agc(&resampled)
        }
    };

    // 模拟真实口述中的思考停顿（在中段附近寻找能量谷点插入静音）
    if inject_mid_pause_ms > 0 && pcm.len() > 16000 * 3 {
        let mid = pcm.len() / 2;
        let search_lo = mid.saturating_sub(8000);
        let search_hi = (mid + 8000).min(pcm.len() - 400);
        let mut best_pos = mid;
        let mut best_e = f32::MAX;
        for pos in (search_lo..search_hi).step_by(200) {
            let e: f32 = pcm[pos..pos + 320].iter().map(|s| s * s).sum();
            if e < best_e {
                best_e = e;
                best_pos = pos + 160;
            }
        }
        let pause_samples = (TARGET_SAMPLE_RATE as u64 * inject_mid_pause_ms / 1000) as usize;
        let mut spliced = Vec::with_capacity(pcm.len() + pause_samples);
        spliced.extend_from_slice(&pcm[..best_pos]);
        spliced.resize(spliced.len() + pause_samples, 0.0);
        spliced.extend_from_slice(&pcm[best_pos..]);
        pcm = spliced;
    }

    // 末尾补 1.2s 静音模拟说话结束
    pcm.resize(pcm.len() + 19_200, 0.0);
    pcm
}

fn strip_punct(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '，' | '。' | '、' | '；' | '：' | '？' | '！' | '《' | '》' | '（' | '）'
                        | '“' | '”' | '‘' | '’' | ',' | '.' | ';' | ':' | '?' | '!' | '(' | ')'
                        | '"' | '\'' | '—' | '-' | '…'
                )
        })
        .collect()
}

fn is_punct(c: char) -> bool {
    matches!(
        c,
        '，' | '。' | '、' | '；' | '：' | '？' | '！' | '《' | '》' | '（' | '）' | '“' | '”'
            | '‘' | '’' | ',' | '.' | ';' | ':' | '?' | '!' | '(' | ')' | '"' | '\'' | '—' | '-'
            | '…' | ' '
    )
}

fn levenshtein_chars(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    let m = av.len();
    let n = bv.len();
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut cur = vec![0usize; n + 1];
    for i in 1..=m {
        cur[0] = i;
        for j in 1..=n {
            let cost = usize::from(av[i - 1] != bv[j - 1]);
            cur[j] = (prev[j] + 1)
                .min(cur[j - 1] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[n]
}

fn is_num_char(c: char) -> bool {
    c.is_ascii_digit()
        || matches!(
            c,
            '零' | '〇' | '一' | '二' | '两' | '三' | '四' | '五' | '六' | '七' | '八' | '九'
                | '十' | '百' | '千' | '万' | '亿' | '点' | '.' | '%' | '％'
        )
}

fn classify_errors(ref_s: &str, hyp_s: &str, category: &str, counts: &mut ErrorCounts) {
    let av: Vec<char> = ref_s.chars().collect();
    let bv: Vec<char> = hyp_s.chars().collect();
    let m = av.len();
    let n = bv.len();
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in dp.iter_mut().enumerate().take(m + 1) {
        row[0] = i;
    }
    for (j, cell) in dp[0].iter_mut().enumerate().take(n + 1) {
        *cell = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(av[i - 1] != bv[j - 1]);
            dp[i][j] = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
        }
    }

    let mut i = m;
    let mut j = n;
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && av[i - 1] == bv[j - 1] {
            i -= 1;
            j -= 1;
        } else if i > 0 && j > 0 && dp[i][j] == dp[i - 1][j - 1] + 1 {
            let rc = av[i - 1];
            let hc = bv[j - 1];
            if is_punct(rc) || is_punct(hc) {
                counts.punctuation += 1;
            } else if is_num_char(rc) || is_num_char(hc) {
                counts.number_form += 1;
            } else if category == "专名" {
                counts.proper_noun += 1;
            } else {
                counts.homophone += 1;
            }
            i -= 1;
            j -= 1;
        } else if i > 0 && dp[i][j] == dp[i - 1][j] + 1 {
            let rc = av[i - 1];
            if is_punct(rc) {
                counts.punctuation += 1;
            } else if is_num_char(rc) {
                counts.number_form += 1;
            } else {
                counts.truncation_del += 1;
            }
            i -= 1;
        } else {
            let hc = bv[j - 1];
            if is_punct(hc) {
                counts.punctuation += 1;
            } else if is_num_char(hc) {
                counts.number_form += 1;
            } else {
                counts.other += 1;
            }
            j -= 1;
        }
    }
}

fn build_curated_core_entries() -> Vec<UserLexiconEntry> {
    // 通用高频法律核心词（不针对任何样本人名或机构名，纯法律高频基础术语）
    const CORE: &[&str] = &[
        "民法典", "民事诉讼法", "劳动合同法", "违约金", "诉讼时效", "善意取得", "表见代理",
        "不可抗力", "不当得利", "连带责任", "法定代表人", "财产保全", "举证责任", "撤销权",
        "建设用地使用权", "民间借贷", "仲裁委员会", "知识产权", "股权转让", "恶意串通",
        "限制消费令", "格式条款", "动产抵押权", "过户登记", "申请再审", "诉讼请求", "驳回",
        "违约责任", "经济补偿", "判决生效", "执行通知书", "受理费",
    ];
    CORE.iter()
        .map(|&t| UserLexiconEntry::new_term(t).with_weight(2.0))
        .collect()
}

fn run_experiment(model: &dyn AsrModel, samples: &[Sample], spec: &RunSpec) -> BenchSummary {
    let lex_cfg = LexiconConfig {
        bias_strength: spec.bias_strength,
        homophone_correction_enabled: spec.use_post_processor,
        alias_correction_enabled: spec.use_post_processor,
        number_mode: if spec.use_post_processor {
            NumberNormMode::PreserveLegal
        } else {
            NumberNormMode::Off
        },
        ..LexiconConfig::default()
    };

    let user_entries = if spec.curated_core_bias {
        build_curated_core_entries()
    } else {
        Vec::new()
    };
    let processor = Arc::new(PostProcessor::new(
        LegalLexicon::load_builtin(),
        user_entries,
        Vec::new(),
        lex_cfg,
    ));

    let mut summary = BenchSummary::default();

    for sample in samples {
        let pcm = prepare_audio(sample, spec.frontend, spec.inject_mid_pause_ms);
        summary.total_audio_secs += pcm.len() as f64 / f64::from(TARGET_SAMPLE_RATE);

        let vad = VadConfig {
            silence_endpoint_ms: if spec.disable_energy_endpoint {
                3_600_000
            } else {
                spec.silence_endpoint_ms
            },
            speech_rms_threshold: spec.speech_rms_threshold,
            pre_roll_ms: spec.pre_roll_ms,
            ..VadConfig::default()
        };

        let pcfg = PipelineConfig {
            lang: "zh-Hans".into(),
            beam: spec.beam,
            low_cpu: spec.low_cpu,
            vad,
            gate_initial_silence: spec.gate_initial_silence,
            ..PipelineConfig::default()
        };

        let mut coord = DictationCoordinator::new(Some(model), pcfg);
        if spec.use_post_processor || spec.bias_strength != BiasStrength::Off {
            coord = coord.with_post_processor(Arc::clone(&processor));
        }

        let t0 = Instant::now();
        coord.start_listening(0).expect("start_listening 失败");
        let mut seq = 0u64;
        for chunk in pcm.chunks(FRAME_SAMPLES) {
            seq += 1;
            let now_ms = seq * 12;
            let frame = AudioFrame::new(chunk.to_vec(), seq);
            let _ = coord.push_frame(&frame, now_ms);
        }
        coord.stop_listening(FinalizeReason::ManualStop, seq * 12 + 50);
        summary.total_proc_secs += t0.elapsed().as_secs_f64();

        let snap = coord.snapshot();
        summary.total_partial_updates += snap.partial_updates;
        if let Some(a_ms) = snap.first_partial_audio_ms {
            summary.first_partial_audio_ms_sum += a_ms;
            summary.first_partial_count += 1;
        }

        let hyp = snap.all_committed_text;
        let ref_full = &sample.reference;
        let ed_full = levenshtein_chars(ref_full, &hyp);
        let ref_np = strip_punct(ref_full);
        let hyp_np = strip_punct(&hyp);
        let ed_np = levenshtein_chars(&ref_np, &hyp_np);

        summary.total_ref_chars_full += ref_full.chars().count();
        summary.total_edits_full += ed_full;
        summary.total_ref_chars_nopunct += ref_np.chars().count();
        summary.total_edits_nopunct += ed_np;
        classify_errors(ref_full, &hyp, &sample.category, &mut summary.errors);

        let sample_cer = if ref_np.is_empty() {
            0.0
        } else {
            ed_np as f64 / ref_np.chars().count() as f64 * 100.0
        };
        summary
            .sample_outputs
            .push((sample.id.clone(), ref_full.clone(), hyp, sample_cer));
    }

    summary
}

fn eval_false_positive_rate(processor: &PostProcessor) -> (usize, usize, Vec<(String, String)>) {
    // 60 条干净合法句（日常句 + 合法同音词 + 日期/金额/案号/非法律条数）
    let guard_sentences: &[&str] = &[
        "老朋友把这本珍藏的诗集赠予了我。",
        "公民依法享有民事权利，任何单位不得滥用行政权力。",
        "我们需要寻找解决这个问题的有效方法。",
        "前面第3条路正在施工，请绕行。",
        "这篇文章下面的第2条评论写得很有道理。",
        "我昨天在手机上收到了第5条短信通知。",
        "合同落款日期为2026年12月30日。",
        "本案案号为(2026)京01民初123号。",
        "借款金额共计人民币50000元整。",
        "年化利率为3.5%，逾期按15%计息。",
        "请核对第01条编号和第02条编号。",
        "今天天气很好，大家一起去公园散步吧。",
        "明天上午九点在会议室讨论项目进度。",
        "这个方案的成本和收益还需要进一步分析。",
        "我把文件发到你邮箱了，有空帮我看一下。",
        "电脑系统更新以后运行速度快了不少。",
        "他们公司在上海和北京都有分支机构。",
        "学校图书馆周末正常开放，可以去自习。",
        "医生建议每天保持八小时充足睡眠。",
        "银行客服说转账一般两小时内到账。",
        "这条路线避开了早高峰最拥堵的路段。",
        "我们在餐厅点了几道招牌菜和一壶茶。",
        "电影散场后外面下起了小雨。",
        "孩子今年上小学三年级，喜欢画画和音乐。",
        "他把多年的工作经验整理成了一本笔记。",
        "新买的耳机降噪效果比想象中好很多。",
        "这次出差行程比较紧凑，周四晚上回来。",
        "大家对设计稿的整体配色比较满意。",
        "楼下咖啡馆新推出的拿铁味道不错。",
        "请确认收货地址和联系电话是否准确。",
        "扣德克斯。",
        "阿扣德克斯山脉的日出非常壮观。",
        "用克劳德帮我看一下这段代码的逻辑。",
        "双方在平等自愿的基础上达成一致意见。",
        "甲方应按期向乙方支付服务费用。",
        "请保留好购物发票作为保修凭证。",
        "他以个人名义向母校捐赠了一批图书。",
        "我们在讨论中提出了三个不同的备选思路。",
        "这次活动的预算控制在两万元以内。",
        "照片和视频已经备份到移动硬盘里了。",
        "如果遇到突发状况，请第一时间联系值班人员。",
        "他解释了为什么延迟交付的具体原因。",
        "软件界面简洁明了，新手也能很快上手。",
        "我们需要评估这个决策可能带来的长远影响。",
        "这批货物的质量检验报告已经出来了。",
        "市场部正在准备下个季度的推广计划。",
        "她把这份礼物转赠予了远道而来的客人。",
        "权利与义务在多数情况下是相辅相成的。",
        "权力必须受到制度的监督和制约。",
        "我们应该尊重每个人的合法选择。",
        "这件事的结果比大家预料的要顺利得多。",
        "他习惯在每天早晨列出当天的工作清单。",
        "网络信号不稳定导致刚才的通话断了一下。",
        "请将附件中的表格填写完毕后统一提交。",
        "该地区近年来基础设施建设发展迅速。",
        "两位专家从不同角度分享了各自的观点。",
        "会议纪要会在今天下班前发送给各位同事。",
        "这个工具大大提高了团队日常协作效率。",
        "我们在周末约了几个老同学一起聚餐。",
        "非常感谢您一直以来的信任与大力支持。",
    ];

    let mut changed = Vec::new();
    for &sent in guard_sentences {
        let res = processor.process(sent);
        if res.after_polish != sent {
            changed.push((sent.to_owned(), res.after_polish));
        }
    }
    (changed.len(), guard_sentences.len(), changed)
}

fn main() {
    let manifest_path = env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/lexvox-cer-bench/manifest.tsv".to_owned());
    let model_dir = env::args().nth(2).unwrap_or_else(|| {
        let home = env::var("HOME").unwrap();
        format!("{home}/Library/Application Support/LexVox/models/tinyasr-zh")
    });
    let dump_errors = env::args().any(|a| a == "--dump-errors");
    let v014_only = env::args().any(|a| a == "--v014-only");

    let samples = load_samples(Path::new(&manifest_path));
    println!(
        "Loaded {} samples from {}, model_dir={}",
        samples.len(),
        manifest_path,
        model_dir
    );

    let files = ModelFiles::from_dir(Path::new(&model_dir)).expect("加载模型目录失败");
    let model = TinyAsrEngine::new()
        .load(&files, &LoadOptions { threads: Some(4) })
        .expect("加载 TinyASR 模型失败");

    let specs = vec![
        // 0. Raw baseline (no bias, no post-process)
        RunSpec {
            name: "0. 基线-纯引擎原始(v0.1.3配置,关偏置/关纠错)".into(),
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        // 1. Full v0.1.3 baseline
        RunSpec {
            name: "1. 基线-v0.1.3默认(beam=4,low_cpu=true,1.6s,linear48,词表+纠错)".into(),
            ..RunSpec::default()
        },
        // Ablation A: Beam vs Greedy
        RunSpec {
            name: "A1. 解码 beam=1 (greedy, low_cpu=true)".into(),
            beam: 1,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "A2. 解码 beam=2 (low_cpu=true)".into(),
            beam: 2,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "A3. 解码 beam=8 (low_cpu=true)".into(),
            beam: 8,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "A4. 解码 beam=12 (low_cpu=true)".into(),
            beam: 12,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        // Ablation B: low_cpu switch
        RunSpec {
            name: "B1. low_cpu=false (beam=4, 原始)".into(),
            low_cpu: false,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "B2. low_cpu=false (beam=8, 原始)".into(),
            low_cpu: false,
            beam: 8,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        // Ablation C: Endpoint silence threshold & VAD (normal + 1.2s mid-pause)
        RunSpec {
            name: "C1. 端点 800ms (正常语流, 原始)".into(),
            silence_endpoint_ms: 800,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "C2. 端点 1200ms (含句中1.3s停顿, 原始)".into(),
            silence_endpoint_ms: 1200,
            inject_mid_pause_ms: 1300,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "C3. 端点 1600ms (含句中1.3s停顿, 原始)".into(),
            silence_endpoint_ms: 1600,
            inject_mid_pause_ms: 1300,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "C4. 端点 2400ms (含句中1.3s停顿, 原始)".into(),
            silence_endpoint_ms: 2400,
            inject_mid_pause_ms: 1300,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "C5. 仅引擎Silero VAD不断流 (含句中1.3s停顿, 原始)".into(),
            disable_energy_endpoint: true,
            inject_mid_pause_ms: 1300,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "C6. 启用起音预卷门控 pre_roll=240ms rms=0.012 (原始)".into(),
            gate_initial_silence: true,
            pre_roll_ms: 240,
            speech_rms_threshold: 0.012,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "C7. 启用起音预卷门控 pre_roll=400ms rms=0.005 (原始)".into(),
            gate_initial_silence: true,
            pre_roll_ms: 400,
            speech_rms_threshold: 0.005,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        // Ablation D: Audio Frontend (48k->16k resampler & quiet mic AGC)
        RunSpec {
            name: "D1. 前端 Sinc-FIR 抗混叠48k->16k (原始)".into(),
            frontend: FrontendMode::SincFir48,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "D2. 前端 CoreAudio HQ 16k 参考上限 (原始)".into(),
            frontend: FrontendMode::Afconvert16,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "D3. 轻声-20dB 线性48k->16k 无归一化 (原始)".into(),
            frontend: FrontendMode::Linear48Quiet,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "D4. 轻声-20dB 线性48k->16k + 流式AGC归一化 (原始)".into(),
            frontend: FrontendMode::Linear48QuietNorm,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "D5. 轻声-20dB Sinc-FIR + 流式AGC归一化 (原始)".into(),
            frontend: FrontendMode::SincFir48QuietNorm,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        // Ablation E: Lexicon bias & post-processor standalone
        RunSpec {
            name: "E1. 仅32偏置(v0.1.3默认选词, score=1.3, 关后处理)".into(),
            bias_strength: BiasStrength::Standard,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "E2. 仅32偏置(强档 score=1.7, 关后处理)".into(),
            bias_strength: BiasStrength::Strong,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "E3. 仅32偏置(高频法律核心词32条, score=1.3, 关后处理)".into(),
            bias_strength: BiasStrength::Standard,
            curated_core_bias: true,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "E4. 关偏置 + 仅开后处理(法律词表纠错+条号还原)".into(),
            bias_strength: BiasStrength::Off,
            use_post_processor: true,
            ..RunSpec::default()
        },
        RunSpec {
            name: "E5. 综合候选(Sinc-FIR + beam=8 + 核心32偏置 + 纠错)".into(),
            frontend: FrontendMode::SincFir48,
            beam: 8,
            bias_strength: BiasStrength::Standard,
            curated_core_bias: true,
            use_post_processor: true,
            ..RunSpec::default()
        },
        RunSpec {
            name: "F0. 正常音量 + 流式AGC归一化 (beam=4, 原始)".into(),
            frontend: FrontendMode::Linear48Norm,
            beam: 4,
            bias_strength: BiasStrength::Off,
            use_post_processor: false,
            ..RunSpec::default()
        },
        RunSpec {
            name: "F1. v0.1.4落地组合(正常音量: beam=8+流式AGC+偏置+纠错)".into(),
            frontend: FrontendMode::Linear48Norm,
            beam: 8,
            bias_strength: BiasStrength::Standard,
            use_post_processor: true,
            ..RunSpec::default()
        },
        RunSpec {
            name: "F2. v0.1.3对比(轻声-20dB: beam=4+无AGC+偏置+纠错)".into(),
            frontend: FrontendMode::Linear48Quiet,
            beam: 4,
            bias_strength: BiasStrength::Standard,
            use_post_processor: true,
            ..RunSpec::default()
        },
        RunSpec {
            name: "F3. v0.1.4落地组合(轻声-20dB: beam=8+流式AGC+偏置+纠错)".into(),
            frontend: FrontendMode::Linear48QuietNorm,
            beam: 8,
            bias_strength: BiasStrength::Standard,
            use_post_processor: true,
            ..RunSpec::default()
        },
    ];

    let specs: Vec<RunSpec> = if v014_only {
        specs
            .into_iter()
            .filter(|s| {
                s.name.starts_with("0.")
                    || s.name.starts_with("1.")
                    || s.name.starts_with("F0.")
                    || s.name.starts_with("F1.")
                    || s.name.starts_with("F2.")
                    || s.name.starts_with("F3.")
            })
            .collect()
    } else {
        specs
    };

    let tingting_samples: Vec<Sample> = samples
        .iter()
        .filter(|s| s.voice.contains("Tingting"))
        .cloned()
        .collect();
    let legacy_samples: Vec<Sample> = samples
        .iter()
        .filter(|s| !s.voice.contains("Tingting"))
        .cloned()
        .collect();

    println!(
        "\n{:<54} | {:>7} | {:>8} | {:>6} | {:>7} | {:>6} | 同音/吞字/数字/标点/专名/他",
        "实验组", "含标CER", "去标CER", "RTF", "首字ms", "部分数"
    );
    println!("{}", "-".repeat(132));

    for (idx, spec) in specs.iter().enumerate() {
        let sum = run_experiment(model.as_ref(), &samples, spec);
        println!(
            "{:<54} | {:>6.2}% | {:>7.2}% | {:>6.3} | {:>7.1} | {:>6} | {}/{}/{}/{}/{}/{}",
            spec.name,
            sum.cer_full(),
            sum.cer_nopunct(),
            sum.rtf(),
            sum.avg_first_partial_ms(),
            sum.total_partial_updates,
            sum.errors.homophone,
            sum.errors.truncation_del,
            sum.errors.number_form,
            sum.errors.punctuation,
            sum.errors.proper_noun,
            sum.errors.other,
        );
        if dump_errors && (idx == 0 || idx == 1 || idx == specs.len() - 1) {
            println!("--- 详细错误样例 ({}) ---", spec.name);
            for (id, r, h, cer) in &sum.sample_outputs {
                if *cer > 0.0 || r != h {
                    println!("  [{id}] cer_np={cer:.2}%\n    REF: {r}\n    HYP: {h}");
                }
            }
        }
    }

    if !tingting_samples.is_empty() && !legacy_samples.is_empty() {
        println!("\n=== 分音色分层 CER 复核（神经普通话 Tingting={} 句 vs 传统共振峰合成音={} 句）===", tingting_samples.len(), legacy_samples.len());
        let check_specs = [
            RunSpec {
                name: "v0.1.3默认(beam=4,无AGC,偏置+纠错)".into(),
                ..RunSpec::default()
            },
            RunSpec {
                name: "v0.1.4落地(beam=8,流式AGC,偏置+v0.1.4纠错)".into(),
                frontend: FrontendMode::Linear48Norm,
                beam: 8,
                ..RunSpec::default()
            },
            RunSpec {
                name: "v0.1.3轻声-20dB(beam=4,无AGC,偏置+纠错)".into(),
                frontend: FrontendMode::Linear48Quiet,
                ..RunSpec::default()
            },
            RunSpec {
                name: "v0.1.4轻声-20dB(beam=8,流式AGC,偏置+v0.1.4纠错)".into(),
                frontend: FrontendMode::Linear48QuietNorm,
                beam: 8,
                ..RunSpec::default()
            },
        ];
        for sp in &check_specs {
            let tt = run_experiment(model.as_ref(), &tingting_samples, sp);
            let lg = run_experiment(model.as_ref(), &legacy_samples, sp);
            println!(
                "  {:<46} | Tingting 含标/去标: {:>5.2}%/{:>5.2}% | 传统音色 含标/去标: {:>5.2}%/{:>5.2}%",
                sp.name,
                tt.cer_full(),
                tt.cer_nopunct(),
                lg.cer_full(),
                lg.cer_nopunct()
            );
        }
    }

    let fp_proc = PostProcessor::with_builtin(Vec::new(), Vec::new(), LexiconConfig::default());
    let (fp_changed, fp_total, fp_list) = eval_false_positive_rate(&fp_proc);
    println!(
        "\n=== 误改率测试（干净合法句）: {fp_changed}/{fp_total} ({:.2}%) ===",
        fp_changed as f64 / fp_total as f64 * 100.0
    );
    for (src, dst) in fp_list {
        println!("  误改: {src} -> {dst}");
    }
}
