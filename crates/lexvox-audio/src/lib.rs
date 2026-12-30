//! 音频采集与音频源抽象层（spec §3.2、§3.4、§8.3）。
//!
//! - [`AudioSource`] / [`AudioStream`] 统一抽象实时麦克风采集（[`CpalMicSource`]）与文件/合成音频源
//!   （[`WavFileSource`]、[`MemoryAudioSource`]、[`FailingAudioSource`]），上层管线无需区分来源。
//! - 统一输出 16 kHz、单声道、`f32`（`[-1.0, 1.0]`）、默认 200 样本（12.5 ms）一帧。
//! - macOS CoreAudio / AVFoundation 权限探测严格隔离在 `#[cfg(target_os = "macos")]` 下；
//!   Windows 侧经 `cpal` WASAPI 后端交叉编译。

mod mic;
mod resample;
mod ring;
mod wav;

pub use mic::{
    CpalMicSource, MicHealthStatus, MicLevelMonitor, MicLevelSnapshot, check_microphone_permission,
    classify_mic_health, list_input_devices, request_microphone_permission_blocking, rms_to_dbfs,
};
pub use resample::{MonoResampler, StreamingAgc};
pub use ring::AudioRingBuffer;
pub use wav::{
    FailingAudioSource, MemoryAudioSource, WavFileSource, read_wav_mono_16k, write_pcm16_wav,
};

use std::{error::Error, fmt, io, time::Duration};

/// ASR 统一采样率：16 kHz 单声道。
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// 单帧推送样本数：200 样本 = 12.5 ms @ 16 kHz（spec §3.4）。
pub const FRAME_SAMPLES: usize = 200;

/// 默认环形缓冲保留时长：10 秒（spec §3.2 / §8.3，160,000 样本）。
pub const DEFAULT_RING_SECONDS: usize = 10;

/// 音频源类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSourceKind {
    Microphone,
    WavFile,
    Synthetic,
}

/// 麦克风系统权限状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicPermissionStatus {
    Authorized,
    NotDetermined,
    Denied,
    Restricted,
    Unknown,
}

impl MicPermissionStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Authorized => "已授权",
            Self::NotDetermined => "尚未请求",
            Self::Denied => "已被拒绝",
            Self::Restricted => "受系统限制",
            Self::Unknown => "未知（开流时检测）",
        }
    }
}

/// 系统输入设备描述信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDeviceInfo {
    pub name: String,
    pub is_default: bool,
}

/// 标准化音频帧（16 kHz 单声道 f32）。
#[derive(Clone, Debug, PartialEq)]
pub struct AudioFrame {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub rms: f32,
    pub peak: f32,
    pub seq: u64,
}

impl AudioFrame {
    pub fn new(samples: Vec<f32>, seq: u64) -> Self {
        let (rms, peak) = compute_rms_and_peak(&samples);
        Self {
            samples,
            sample_rate: TARGET_SAMPLE_RATE,
            rms,
            peak,
            seq,
        }
    }

    pub fn duration_ms(&self) -> f64 {
        self.samples.len() as f64 * 1000.0 / f64::from(self.sample_rate.max(1))
    }
}

/// 音频层统一错误，全路径给出可读中文提示，不崩溃、不静默。
#[derive(Debug)]
pub enum AudioError {
    PermissionDenied(String),
    NoInputDevice,
    DeviceUnavailable(String),
    StreamFailed(String),
    InvalidAudioFile(String),
    Io(io::Error),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PermissionDenied(detail) => {
                write!(f, "没有麦克风权限，语音无法输入：{detail}")
            }
            Self::NoInputDevice => {
                write!(f, "未检测到可用麦克风设备，请检查系统声音输入设置。")
            }
            Self::DeviceUnavailable(detail) => {
                write!(f, "麦克风设备不可用或已断开：{detail}")
            }
            Self::StreamFailed(detail) => {
                write!(f, "音频采集流启动或读取失败：{detail}")
            }
            Self::InvalidAudioFile(detail) => {
                write!(f, "音频文件格式无效：{detail}")
            }
            Self::Io(err) => write!(f, "音频文件读写失败：{err}"),
        }
    }
}

impl Error for AudioError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for AudioError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// 可替换音频源抽象（实时麦克风、WAV 文件、合成音频共用同一 trait）。
pub trait AudioSource: Send {
    fn kind(&self) -> AudioSourceKind;
    fn device_name(&self) -> String;
    fn start(&mut self) -> Result<Box<dyn AudioStream>, AudioError>;
}

/// 已启动的音频流句柄，持续产出 16 kHz 单声道 [`AudioFrame`]。
pub trait AudioStream: Send {
    /// 阻塞等待下一帧，超时返回 `Ok(None)`；流正常结束返回 `Ok(None)` 且 `is_eof() == true`。
    fn recv_frame(&mut self, timeout: Duration) -> Result<Option<AudioFrame>, AudioError>;
    /// 非阻塞读取一帧。
    fn try_recv_frame(&mut self) -> Result<Option<AudioFrame>, AudioError>;
    /// 是否已到达自然尾端（仅文件/合成源会为 `true`；麦克风流在停止前为 `false`）。
    fn is_eof(&self) -> bool;
    /// 停止采集并释放设备句柄。
    fn stop(&mut self);
}

/// 计算单帧音频的 RMS 均方根能量与绝对峰值。
pub fn compute_rms_and_peak(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut sum_sq = 0.0_f64;
    let mut peak = 0.0_f32;
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let abs = clamped.abs();
        if abs > peak {
            peak = abs;
        }
        sum_sq += f64::from(clamped) * f64::from(clamped);
    }
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    (rms, peak)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn ring_buffer_preserves_latest_window_without_growth() {
        let mut ring = AudioRingBuffer::new(8);
        ring.push_slice(&[1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(ring.len(), 5);
        assert_eq!(ring.snapshot_last(3), vec![3.0, 4.0, 5.0]);

        ring.push_slice(&[6.0, 7.0, 8.0, 9.0, 10.0]);
        assert_eq!(ring.len(), 8);
        assert_eq!(ring.overwritten_samples(), 2);
        assert_eq!(
            ring.snapshot_last(8),
            vec![3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]
        );
    }

    #[test]
    fn resampler_downmixes_48k_stereo_to_16k_mono_frames() {
        let mut resampler = MonoResampler::new(48_000, 2, TARGET_SAMPLE_RATE, FRAME_SAMPLES);
        // 48 kHz 下 600 帧立体声 = 12.5 ms -> 应产出 1 帧 200 样本 16 kHz 单声道。
        let mut stereo = Vec::with_capacity(600 * 2);
        for i in 0..600 {
            let v = ((i as f32 / 48_000.0) * 440.0 * TAU).sin() * 0.5;
            stereo.push(v);
            stereo.push(v);
        }
        let mut frames = Vec::new();
        resampler.push_interleaved_f32(&stereo, |frame| frames.push(frame));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].len(), FRAME_SAMPLES);
        let (rms, peak) = compute_rms_and_peak(&frames[0]);
        assert!(rms > 0.25 && peak <= 0.55, "rms={rms}, peak={peak}");
    }

    #[test]
    fn wav_file_source_streams_frames_through_unified_trait() {
        let dir = tempfile::tempdir().expect("创建临时目录");
        let wav_path = dir.path().join("tone.wav");
        let samples: Vec<f32> = (0..1600)
            .map(|i| ((i as f32 / 16_000.0) * 500.0 * TAU).sin() * 0.4)
            .collect();
        write_pcm16_wav(&wav_path, &samples, TARGET_SAMPLE_RATE).expect("写入 WAV");

        let mut source: Box<dyn AudioSource> =
            Box::new(WavFileSource::new(&wav_path).with_paced(false));
        assert_eq!(source.kind(), AudioSourceKind::WavFile);
        let mut stream = source.start().expect("启动 WAV 音频源");

        let mut frame_count = 0usize;
        let mut total_samples = 0usize;
        while let Some(frame) = stream
            .recv_frame(Duration::from_millis(50))
            .expect("读取帧成功")
        {
            assert_eq!(frame.sample_rate, TARGET_SAMPLE_RATE);
            assert!(frame.rms > 0.1);
            total_samples += frame.samples.len();
            frame_count += 1;
        }
        assert!(stream.is_eof());
        assert_eq!(frame_count, 8);
        assert_eq!(total_samples, 1600);
    }

    #[test]
    fn failing_audio_source_surfaces_clear_permission_and_device_errors() {
        let mut denied = FailingAudioSource::permission_denied("系统隐私设置中未勾选 LexVox");
        let err = denied
            .start()
            .err()
            .expect("权限被拒必须返回明确错误而非 panic");
        assert!(matches!(err, AudioError::PermissionDenied(_)));
        assert!(err.to_string().contains("麦克风权限"));

        let mut no_dev = FailingAudioSource::no_device();
        let err = no_dev.start().err().expect("无设备必须返回明确错误");
        assert!(matches!(err, AudioError::NoInputDevice));
        assert!(err.to_string().contains("麦克风设备"));
    }

    #[test]
    fn mic_health_distinguishes_permission_no_device_stream_error_and_ready() {
        let dev = vec![InputDeviceInfo {
            name: "MacBook Pro 麦克风".to_owned(),
            is_default: true,
        }];
        assert_eq!(
            classify_mic_health(MicPermissionStatus::NotDetermined, None, &dev, true, None),
            MicHealthStatus::PermissionRequired(MicPermissionStatus::NotDetermined)
        );
        assert_eq!(
            classify_mic_health(MicPermissionStatus::Denied, None, &dev, true, None),
            MicHealthStatus::PermissionRequired(MicPermissionStatus::Denied)
        );
        assert_eq!(
            classify_mic_health(MicPermissionStatus::Authorized, None, &[], true, None),
            MicHealthStatus::NoInputDevice
        );
        assert!(matches!(
            classify_mic_health(
                MicPermissionStatus::Authorized,
                None,
                &dev,
                true,
                Some("CoreAudio busy")
            ),
            MicHealthStatus::StreamFailed(_)
        ));
        assert_eq!(
            classify_mic_health(MicPermissionStatus::Authorized, None, &dev, true, None),
            MicHealthStatus::Ready {
                device_name: "MacBook Pro 麦克风".to_owned()
            }
        );
    }

    #[test]
    fn rms_to_dbfs_maps_silence_and_full_scale_accurately() {
        assert!((rms_to_dbfs(0.0) - (-60.0)).abs() < 0.01);
        assert!((rms_to_dbfs(1.0) - 0.0).abs() < 0.01);
        assert!((rms_to_dbfs(0.1) - (-20.0)).abs() < 0.1);
    }

    #[test]
    fn streaming_agc_boosts_quiet_speech_without_clipping_or_amplifying_silence() {
        // 1. 轻声正弦波（幅值 0.015，类似 -36 dBFS 远场麦克风）应被拉高到可用语音电平且不削波
        let mut agc = StreamingAgc::new();
        let mut quiet: Vec<f32> = (0..1600)
            .map(|i| ((i as f32 / 16_000.0) * 440.0 * TAU).sin() * 0.015 + 0.02)
            .collect();
        agc.process_slice_in_place(&mut quiet);
        let (rms_after, peak_after) = compute_rms_and_peak(&quiet[800..]);
        assert!(
            rms_after > 0.05 && peak_after <= 1.0,
            "轻声经流式 AGC 后应明显抬升且无硬削波：rms={rms_after}, peak={peak_after}"
        );

        // 2. 纯静音输入不得凭空产生噪声
        let mut agc_silent = StreamingAgc::new();
        let mut zeros = vec![0.0f32; 800];
        agc_silent.process_slice_in_place(&mut zeros);
        let (rms_z, peak_z) = compute_rms_and_peak(&zeros);
        assert!(rms_z == 0.0 && peak_z == 0.0);
    }
}
