use crate::{
    AudioError, AudioFrame, AudioSource, AudioSourceKind, AudioStream, FRAME_SAMPLES,
    InputDeviceInfo, MicPermissionStatus, MonoResampler, TARGET_SAMPLE_RATE,
};
use cpal::{
    SampleFormat, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// 探测系统麦克风权限状态。
///
/// - macOS：通过 `AVFoundation` 的 `AVCaptureDevice.authorizationStatusForMediaType:` 检查（仅在 `target_os = "macos"` 下链接）。
/// - Windows / 其他平台：返回 [`MicPermissionStatus::Unknown`]，实际权限/占用在 WASAPI 开流时反馈。
pub fn check_microphone_permission() -> MicPermissionStatus {
    #[cfg(target_os = "macos")]
    {
        macos_permission::query()
    }
    #[cfg(not(target_os = "macos"))]
    {
        MicPermissionStatus::Unknown
    }
}

/// 枚举当前系统可用音频输入设备（供设置页与诊断使用）。
pub fn list_input_devices() -> Vec<InputDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dev in devices {
        if let Ok(name) = dev.name() {
            let is_default = !default_name.is_empty() && name == default_name;
            out.push(InputDeviceInfo { name, is_default });
        }
    }
    out
}

/// 基于 `cpal` 的系统默认/指定麦克风采集源（CoreAudio / WASAPI）。
#[derive(Clone, Debug, Default)]
pub struct CpalMicSource {
    preferred_device: Option<String>,
}

impl CpalMicSource {
    pub fn system_default() -> Self {
        Self {
            preferred_device: None,
        }
    }

    pub fn with_device_name(name: impl Into<String>) -> Self {
        Self {
            preferred_device: Some(name.into()),
        }
    }
}

fn resolve_device(preferred: Option<&str>) -> Result<cpal::Device, AudioError> {
    let host = cpal::default_host();
    if let Some(target) = preferred {
        if let Ok(devices) = host.input_devices() {
            for dev in devices {
                if dev.name().ok().as_deref() == Some(target) {
                    return Ok(dev);
                }
            }
        }
        return Err(AudioError::DeviceUnavailable(format!(
            "找不到指定麦克风设备「{target}」"
        )));
    }
    host.default_input_device().ok_or(AudioError::NoInputDevice)
}

impl AudioSource for CpalMicSource {
    fn kind(&self) -> AudioSourceKind {
        AudioSourceKind::Microphone
    }

    fn device_name(&self) -> String {
        if let Some(name) = &self.preferred_device {
            return name.clone();
        }
        cpal::default_host()
            .default_input_device()
            .and_then(|d| d.name().ok())
            .unwrap_or_else(|| "系统默认麦克风（未检测到）".into())
    }

    fn start(&mut self) -> Result<Box<dyn AudioStream>, AudioError> {
        match check_microphone_permission() {
            MicPermissionStatus::Denied => {
                return Err(AudioError::PermissionDenied(
                    "请在系统设置 → 隐私与安全性 → 麦克风 中允许 LexVox。".into(),
                ));
            }
            MicPermissionStatus::Restricted => {
                return Err(AudioError::PermissionDenied(
                    "当前系统策略限制访问麦克风。".into(),
                ));
            }
            _ => {}
        }

        let preferred = self.preferred_device.clone();
        // 有界通道（128 帧 ≈ 1.6s），音频回调仅 try_send 不阻塞实时线程。
        let (frame_tx, frame_rx) = mpsc::sync_channel::<AudioFrame>(128);
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), AudioError>>(1);
        let (stop_tx, stop_rx) = mpsc::sync_channel::<()>(1);
        let err_slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let err_slot_thread = Arc::clone(&err_slot);
        let stopped = Arc::new(AtomicBool::new(false));
        let stopped_thread = Arc::clone(&stopped);

        // `cpal::Stream` 在 CoreAudio / WASAPI 上非 Send，由专用采集宿主线程创建并持有直到 stop。
        let owner = thread::Builder::new()
            .name("lexvox-cpal-host".into())
            .spawn(move || {
                let device = match resolve_device(preferred.as_deref()) {
                    Ok(dev) => dev,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
                let default_cfg = match device.default_input_config() {
                    Ok(cfg) => cfg,
                    Err(e) => {
                        let _ = init_tx.send(Err(AudioError::DeviceUnavailable(format!(
                            "读取默认输入配置失败：{e}"
                        ))));
                        return;
                    }
                };

                let sample_format = default_cfg.sample_format();
                let stream_cfg: StreamConfig = default_cfg.into();
                let in_rate = stream_cfg.sample_rate.0;
                let channels = usize::from(stream_cfg.channels);

                let dropped = Arc::new(AtomicU64::new(0));
                let seq = Arc::new(AtomicU64::new(0));
                let err_cb_slot = Arc::clone(&err_slot_thread);
                let err_fn = move |err: cpal::StreamError| {
                    if let Ok(mut guard) = err_cb_slot.lock() {
                        *guard = Some(err.to_string());
                    }
                };

                let mut resampler =
                    MonoResampler::new(in_rate, channels, TARGET_SAMPLE_RATE, FRAME_SAMPLES);
                let seq_cb = Arc::clone(&seq);
                let dropped_cb = Arc::clone(&dropped);
                let stopped_cb = Arc::clone(&stopped_thread);
                let tx_cb = frame_tx;

                let emit = move |frame_samples: Vec<f32>| {
                    if stopped_cb.load(Ordering::Relaxed) {
                        return;
                    }
                    let next_seq = seq_cb.fetch_add(1, Ordering::Relaxed) + 1;
                    let frame = AudioFrame::new(frame_samples, next_seq);
                    if tx_cb.try_send(frame).is_err() {
                        dropped_cb.fetch_add(1, Ordering::Relaxed);
                    }
                };

                let build_res = match sample_format {
                    SampleFormat::F32 => {
                        let mut emit = emit;
                        device.build_input_stream(
                            &stream_cfg,
                            move |data: &[f32], _| resampler.push_interleaved_f32(data, &mut emit),
                            err_fn,
                            None,
                        )
                    }
                    SampleFormat::I16 => {
                        let mut emit = emit;
                        device.build_input_stream(
                            &stream_cfg,
                            move |data: &[i16], _| resampler.push_interleaved_i16(data, &mut emit),
                            err_fn,
                            None,
                        )
                    }
                    SampleFormat::U16 => {
                        let mut emit = emit;
                        device.build_input_stream(
                            &stream_cfg,
                            move |data: &[u16], _| resampler.push_interleaved_u16(data, &mut emit),
                            err_fn,
                            None,
                        )
                    }
                    SampleFormat::I32 => {
                        let mut emit = emit;
                        device.build_input_stream(
                            &stream_cfg,
                            move |data: &[i32], _| resampler.push_interleaved_i32(data, &mut emit),
                            err_fn,
                            None,
                        )
                    }
                    other => {
                        let _ = init_tx.send(Err(AudioError::StreamFailed(format!(
                            "不支持的麦克风采样格式：{other:?}"
                        ))));
                        return;
                    }
                };

                let stream = match build_res {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = init_tx.send(Err(map_build_error(e.to_string())));
                        return;
                    }
                };

                if let Err(e) = stream.play() {
                    let _ = init_tx.send(Err(AudioError::StreamFailed(format!(
                        "启动麦克风采集失败：{e}"
                    ))));
                    return;
                }

                let _ = init_tx.send(Ok(()));
                let _ = stop_rx.recv();
                drop(stream);
            })
            .map_err(|e| AudioError::StreamFailed(format!("创建音频采集线程失败：{e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Box::new(CpalAudioStream {
                rx: frame_rx,
                stop_tx: Some(stop_tx),
                owner: Some(owner),
                err_slot,
                stopped,
            })),
            Ok(Err(err)) => {
                let _ = owner.join();
                Err(err)
            }
            Err(_) => {
                let _ = owner.join();
                Err(AudioError::StreamFailed("音频采集线程异常退出".into()))
            }
        }
    }
}

fn map_build_error(msg: String) -> AudioError {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("permission") || lower.contains("denied") || lower.contains("access") {
        AudioError::PermissionDenied(msg)
    } else if lower.contains("not found") || lower.contains("no device") {
        AudioError::NoInputDevice
    } else {
        AudioError::StreamFailed(msg)
    }
}

struct CpalAudioStream {
    rx: mpsc::Receiver<AudioFrame>,
    stop_tx: Option<mpsc::SyncSender<()>>,
    owner: Option<JoinHandle<()>>,
    err_slot: Arc<Mutex<Option<String>>>,
    stopped: Arc<AtomicBool>,
}

impl CpalAudioStream {
    fn take_error(&self) -> Option<AudioError> {
        self.err_slot
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .map(AudioError::DeviceUnavailable)
    }
}

impl AudioStream for CpalAudioStream {
    fn recv_frame(&mut self, timeout: Duration) -> Result<Option<AudioFrame>, AudioError> {
        if let Some(err) = self.take_error() {
            return Err(err);
        }
        match self.rx.recv_timeout(timeout) {
            Ok(frame) => Ok(Some(frame)),
            Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(err) = self.take_error() {
                    Err(err)
                } else {
                    Ok(None)
                }
            }
        }
    }

    fn try_recv_frame(&mut self) -> Result<Option<AudioFrame>, AudioError> {
        if let Some(err) = self.take_error() {
            return Err(err);
        }
        match self.rx.try_recv() {
            Ok(frame) => Ok(Some(frame)),
            Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected) => Ok(None),
        }
    }

    fn is_eof(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    fn stop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.try_send(());
        }
        if let Some(handle) = self.owner.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CpalAudioStream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "macos")]
mod macos_permission {
    use crate::MicPermissionStatus;
    use std::ffi::{c_char, c_void};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *const c_void;
        fn sel_registerName(name: *const c_char) -> *const c_void;
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
        fn objc_msgSend();
    }

    pub fn query() -> MicPermissionStatus {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let status = query_inner();
            objc_autoreleasePoolPop(pool);
            status
        }
    }

    unsafe fn query_inner() -> MicPermissionStatus {
        let av_cls = unsafe { objc_getClass(c"AVCaptureDevice".as_ptr()) };
        let ns_str_cls = unsafe { objc_getClass(c"NSString".as_ptr()) };
        if av_cls.is_null() || ns_str_cls.is_null() {
            return MicPermissionStatus::Unknown;
        }
        let sel_str = unsafe { sel_registerName(c"stringWithUTF8String:".as_ptr()) };
        let sel_auth = unsafe { sel_registerName(c"authorizationStatusForMediaType:".as_ptr()) };

        let msg_str: unsafe extern "C" fn(
            *const c_void,
            *const c_void,
            *const c_char,
        ) -> *const c_void = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let msg_auth: unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) -> isize =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };

        // AVMediaTypeAudio 对应 FourCC 常量字符串 "soun"。
        let media_type = unsafe { msg_str(ns_str_cls, sel_str, c"soun".as_ptr()) };
        if media_type.is_null() {
            return MicPermissionStatus::Unknown;
        }
        match unsafe { msg_auth(av_cls, sel_auth, media_type) } {
            0 => MicPermissionStatus::NotDetermined,
            1 => MicPermissionStatus::Restricted,
            2 => MicPermissionStatus::Denied,
            3 => MicPermissionStatus::Authorized,
            _ => MicPermissionStatus::Unknown,
        }
    }
}
