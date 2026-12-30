use crate::{
    AudioError, AudioFrame, AudioSource, AudioSourceKind, AudioStream, FRAME_SAMPLES,
    MonoResampler, TARGET_SAMPLE_RATE,
};
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

/// 读取 RIFF/WAVE 文件并标准化为 16 kHz 单声道 `f32`（支持 PCM16 / PCM32 / IEEE Float32、任意声道与采样率）。
pub fn read_wav_mono_16k(path: &Path) -> Result<Vec<f32>, AudioError> {
    let bytes = fs::read(path)?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(AudioError::InvalidAudioFile(format!(
            "{} 不是有效的 RIFF/WAVE 文件",
            path.display()
        )));
    }
    let mut pos = 12usize;
    let mut audio_format: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(
            bytes[pos + 4..pos + 8]
                .try_into()
                .map_err(|_| AudioError::InvalidAudioFile("WAV 块长度损坏".into()))?,
        ) as usize;
        pos += 8;
        if pos.saturating_add(len) > bytes.len() {
            break;
        }
        let body = &bytes[pos..pos + len];
        if id == b"fmt " && body.len() >= 16 {
            audio_format = Some(u16::from_le_bytes([body[0], body[1]]));
            channels = Some(u16::from_le_bytes([body[2], body[3]]));
            sample_rate = Some(u32::from_le_bytes([body[4], body[5], body[6], body[7]]));
            bits_per_sample = Some(u16::from_le_bytes([body[14], body[15]]));
        } else if id == b"data" {
            data_slice = Some(body);
        }
        pos += len + (len & 1);
    }

    let fmt = audio_format.ok_or_else(|| AudioError::InvalidAudioFile("缺少 fmt 块".into()))?;
    let ch = channels
        .filter(|&c| c >= 1)
        .ok_or_else(|| AudioError::InvalidAudioFile("声道数无效".into()))? as usize;
    let sr = sample_rate
        .filter(|&r| r >= 1)
        .ok_or_else(|| AudioError::InvalidAudioFile("采样率无效".into()))?;
    let bits = bits_per_sample.ok_or_else(|| AudioError::InvalidAudioFile("位深无效".into()))?;
    let raw = data_slice.ok_or_else(|| AudioError::InvalidAudioFile("缺少 data 块".into()))?;

    let interleaved: Vec<f32> = match (fmt, bits) {
        (1, 16) => raw
            .chunks_exact(2)
            .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32768.0)
            .collect(),
        (1, 32) => raw
            .chunks_exact(4)
            .map(|c| (i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64 / 2_147_483_648.0) as f32)
            .collect(),
        (3, 32) => raw
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]).clamp(-1.0, 1.0))
            .collect(),
        _ => {
            return Err(AudioError::InvalidAudioFile(format!(
                "不支持的 WAV 编码 format={fmt}, bits={bits}（支持 PCM16/PCM32/Float32）"
            )));
        }
    };

    if sr == TARGET_SAMPLE_RATE && ch == 1 {
        return Ok(interleaved);
    }

    let mut resampler = MonoResampler::new(sr, ch, TARGET_SAMPLE_RATE, FRAME_SAMPLES);
    let mut out = Vec::new();
    resampler.push_interleaved_f32(&interleaved, |frame| out.extend_from_slice(&frame));
    if let Some(rem) = resampler.flush_remainder() {
        out.extend_from_slice(&rem);
    }
    Ok(out)
}

/// 将单声道 `f32` 样本写入 16-bit PCM WAV 文件（供测试与合成样本复用）。
pub fn write_pcm16_wav(path: &Path, samples: &[f32], sample_rate: u32) -> Result<(), AudioError> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let byte_rate = sample_rate.saturating_mul(2);
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&clamped.to_le_bytes());
    }
    fs::write(path, out)?;
    Ok(())
}

/// 从 WAV 文件逐帧喂入的音频源（用于自动化测试与无麦克风环境验证）。
#[derive(Clone, Debug)]
pub struct WavFileSource {
    path: PathBuf,
    frame_samples: usize,
    paced: bool,
    trailing_silence_ms: u64,
    trim_leading_silence: bool,
}

impl WavFileSource {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            frame_samples: FRAME_SAMPLES,
            paced: true,
            trailing_silence_ms: 0,
            trim_leading_silence: false,
        }
    }

    pub fn with_paced(mut self, paced: bool) -> Self {
        self.paced = paced;
        self
    }

    pub fn with_frame_samples(mut self, frame_samples: usize) -> Self {
        self.frame_samples = frame_samples.max(1);
        self
    }

    pub fn with_trailing_silence_ms(mut self, ms: u64) -> Self {
        self.trailing_silence_ms = ms;
        self
    }

    pub fn with_trim_leading_silence(mut self, trim: bool) -> Self {
        self.trim_leading_silence = trim;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl AudioSource for WavFileSource {
    fn kind(&self) -> AudioSourceKind {
        AudioSourceKind::WavFile
    }

    fn device_name(&self) -> String {
        format!(
            "文件音频源 ({})",
            self.path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("wav")
        )
    }

    fn start(&mut self) -> Result<Box<dyn AudioStream>, AudioError> {
        let mut samples = read_wav_mono_16k(&self.path)?;
        if self.trim_leading_silence {
            let first = samples.iter().position(|s| s.abs() >= 0.01).unwrap_or(0);
            let keep_from = first.saturating_sub(320); // 保留 20ms 起音过渡
            if keep_from > 0 {
                samples.drain(..keep_from);
            }
        }
        if self.trailing_silence_ms > 0 {
            let extra = (TARGET_SAMPLE_RATE as u64 * self.trailing_silence_ms / 1000) as usize;
            samples.resize(samples.len() + extra, 0.0);
        }
        Ok(Box::new(SliceAudioStream::new(
            samples,
            self.frame_samples,
            self.paced,
        )))
    }
}

/// 内存合成音频源（纯内存 PCM 样本逐帧喂入，用于快速确定性测试）。
#[derive(Clone, Debug)]
pub struct MemoryAudioSource {
    name: String,
    samples: Vec<f32>,
    frame_samples: usize,
    paced: bool,
}

impl MemoryAudioSource {
    pub fn new(name: impl Into<String>, samples: Vec<f32>) -> Self {
        Self {
            name: name.into(),
            samples,
            frame_samples: FRAME_SAMPLES,
            paced: false,
        }
    }

    pub fn with_paced(mut self, paced: bool) -> Self {
        self.paced = paced;
        self
    }

    pub fn with_frame_samples(mut self, frame_samples: usize) -> Self {
        self.frame_samples = frame_samples.max(1);
        self
    }
}

impl AudioSource for MemoryAudioSource {
    fn kind(&self) -> AudioSourceKind {
        AudioSourceKind::Synthetic
    }

    fn device_name(&self) -> String {
        self.name.clone()
    }

    fn start(&mut self) -> Result<Box<dyn AudioStream>, AudioError> {
        Ok(Box::new(SliceAudioStream::new(
            self.samples.clone(),
            self.frame_samples,
            self.paced,
        )))
    }
}

struct SliceAudioStream {
    samples: Vec<f32>,
    cursor: usize,
    frame_samples: usize,
    paced: bool,
    started_at: Instant,
    seq: u64,
    stopped: bool,
}

impl SliceAudioStream {
    fn new(samples: Vec<f32>, frame_samples: usize, paced: bool) -> Self {
        Self {
            samples,
            cursor: 0,
            frame_samples: frame_samples.max(1),
            paced,
            started_at: Instant::now(),
            seq: 0,
            stopped: false,
        }
    }

    fn next_frame_internal(&mut self, allow_sleep: bool, max_wait: Duration) -> Option<AudioFrame> {
        if self.stopped || self.cursor >= self.samples.len() {
            return None;
        }
        let end = (self.cursor + self.frame_samples).min(self.samples.len());
        if self.paced {
            let target = Duration::from_secs_f64(end as f64 / f64::from(TARGET_SAMPLE_RATE));
            let elapsed = self.started_at.elapsed();
            if let Some(wait) = target.checked_sub(elapsed) {
                if !allow_sleep {
                    return None;
                }
                if wait > max_wait {
                    thread::sleep(max_wait);
                    return None;
                }
                thread::sleep(wait);
            }
        }
        let chunk = self.samples[self.cursor..end].to_vec();
        self.cursor = end;
        self.seq += 1;
        Some(AudioFrame::new(chunk, self.seq))
    }
}

impl AudioStream for SliceAudioStream {
    fn recv_frame(&mut self, timeout: Duration) -> Result<Option<AudioFrame>, AudioError> {
        Ok(self.next_frame_internal(true, timeout))
    }

    fn try_recv_frame(&mut self) -> Result<Option<AudioFrame>, AudioError> {
        Ok(self.next_frame_internal(false, Duration::ZERO))
    }

    fn is_eof(&self) -> bool {
        self.stopped || self.cursor >= self.samples.len()
    }

    fn stop(&mut self) {
        self.stopped = true;
    }
}

/// 故障注入音频源：用于在测试中确定性触发无权限、无设备、采集失败等状态。
#[derive(Clone, Debug)]
pub struct FailingAudioSource {
    kind: FailingKind,
}

#[derive(Clone, Debug)]
enum FailingKind {
    PermissionDenied(String),
    NoInputDevice,
    DeviceUnavailable(String),
}

impl FailingAudioSource {
    pub fn permission_denied(detail: impl Into<String>) -> Self {
        Self {
            kind: FailingKind::PermissionDenied(detail.into()),
        }
    }

    pub fn no_device() -> Self {
        Self {
            kind: FailingKind::NoInputDevice,
        }
    }

    pub fn device_unavailable(detail: impl Into<String>) -> Self {
        Self {
            kind: FailingKind::DeviceUnavailable(detail.into()),
        }
    }
}

impl AudioSource for FailingAudioSource {
    fn kind(&self) -> AudioSourceKind {
        AudioSourceKind::Synthetic
    }

    fn device_name(&self) -> String {
        "故障注入音频源".into()
    }

    fn start(&mut self) -> Result<Box<dyn AudioStream>, AudioError> {
        match &self.kind {
            FailingKind::PermissionDenied(detail) => {
                Err(AudioError::PermissionDenied(detail.clone()))
            }
            FailingKind::NoInputDevice => Err(AudioError::NoInputDevice),
            FailingKind::DeviceUnavailable(detail) => {
                Err(AudioError::DeviceUnavailable(detail.clone()))
            }
        }
    }
}
