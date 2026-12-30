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

/// 主动向操作系统请求麦克风权限（阻塞等待用户响应或立即返回既有结论，应在后台线程调用）。
///
/// - macOS：当状态为 `NotDetermined` 时调用官方 `+[AVCaptureDevice requestAccessForMediaType:@"soun" completionHandler:]`
///   触发系统授权弹窗并登记到「系统设置 → 隐私与安全性 → 麦克风」；非 `NotDetermined` 时直接返回实时状态。
/// - 其他平台：返回 [`MicPermissionStatus::Unknown`]。
pub fn request_microphone_permission_blocking() -> MicPermissionStatus {
    #[cfg(target_os = "macos")]
    {
        macos_permission::request_blocking()
    }
    #[cfg(not(target_os = "macos"))]
    {
        MicPermissionStatus::Unknown
    }
}

/// 将线性 RMS（0.0..=1.0）换算为 dBFS（下限钳制在 -60.0 dBFS 便于电平表显示）。
pub fn rms_to_dbfs(rms: f32) -> f32 {
    if !rms.is_finite() || rms <= 1e-6 {
        return -60.0;
    }
    (20.0 * rms.min(1.0).log10()).clamp(-60.0, 0.0)
}

/// 麦克风链路健康分类（UI 上显式区分：无权限 / 无设备 / 启动失败 / 就绪）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicHealthStatus {
    PermissionRequired(MicPermissionStatus),
    NoInputDevice,
    StreamFailed(String),
    Ready { device_name: String },
}

impl MicHealthStatus {
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::PermissionRequired(MicPermissionStatus::NotDetermined) => "尚未请求权限",
            Self::PermissionRequired(MicPermissionStatus::Denied) => "权限已被拒绝",
            Self::PermissionRequired(MicPermissionStatus::Restricted) => "权限受系统限制",
            Self::PermissionRequired(_) => "需麦克风权限",
            Self::NoInputDevice => "无可用设备",
            Self::StreamFailed(_) => "设备启动失败",
            Self::Ready { .. } => "设备就绪",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::PermissionRequired(MicPermissionStatus::NotDetermined) => {
                "尚未向系统申请麦克风权限，请点击「请求授权」触发系统弹窗。".to_owned()
            }
            Self::PermissionRequired(MicPermissionStatus::Denied) => {
                "麦克风权限已被拒绝，请打开「系统设置 → 隐私与安全性 → 麦克风」允许 LexVox。"
                    .to_owned()
            }
            Self::PermissionRequired(MicPermissionStatus::Restricted) => {
                "当前系统策略限制访问麦克风。".to_owned()
            }
            Self::PermissionRequired(st) => format!("麦克风权限状态：{}", st.label()),
            Self::NoInputDevice => "未检测到可用麦克风输入设备，请检查系统声音输入设置。".to_owned(),
            Self::StreamFailed(err) => format!("麦克风流启动失败：{err}"),
            Self::Ready { device_name } => format!("当前输入设备：{device_name}"),
        }
    }
}

/// 根据权限、设备列表、偏好设备名与最近流错误，确定性地分类麦克风健康状态（纯逻辑可单测）。
pub fn classify_mic_health(
    permission: MicPermissionStatus,
    preferred_device: Option<&str>,
    devices: &[InputDeviceInfo],
    devices_enumerated: bool,
    last_stream_error: Option<&str>,
) -> MicHealthStatus {
    match permission {
        MicPermissionStatus::NotDetermined
        | MicPermissionStatus::Denied
        | MicPermissionStatus::Restricted => {
            return MicHealthStatus::PermissionRequired(permission);
        }
        MicPermissionStatus::Authorized | MicPermissionStatus::Unknown => {}
    }

    if let Some(err) = last_stream_error.filter(|s| !s.trim().is_empty()) {
        return MicHealthStatus::StreamFailed(err.to_owned());
    }

    if devices_enumerated && devices.is_empty() {
        return MicHealthStatus::NoInputDevice;
    }

    if let Some(pref) = preferred_device {
        if devices_enumerated && !devices.iter().any(|d| d.name == pref) {
            return MicHealthStatus::StreamFailed(format!("找不到指定麦克风设备「{pref}」"));
        }
        return MicHealthStatus::Ready {
            device_name: pref.to_owned(),
        };
    }

    let name = devices
        .iter()
        .find(|d| d.is_default)
        .or_else(|| devices.first())
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "系统默认麦克风".to_owned());
    MicHealthStatus::Ready { device_name: name }
}

/// 设置页与诊断面板实时麦克风电平快照（绝不含原始音频样本）。
#[derive(Clone, Debug, PartialEq)]
pub struct MicLevelSnapshot {
    pub running: bool,
    pub device_name: String,
    pub rms: f32,
    pub peak: f32,
    pub db_fs: f32,
    pub frames_received: u64,
    pub non_zero_frames: u64,
    pub last_error: Option<String>,
}

impl Default for MicLevelSnapshot {
    fn default() -> Self {
        Self {
            running: false,
            device_name: String::new(),
            rms: 0.0,
            peak: 0.0,
            db_fs: -60.0,
            frames_received: 0,
            non_zero_frames: 0,
            last_error: None,
        }
    }
}

/// 设置页实时电平监测器：独占轻量线程读取 `CpalMicSource` 帧并更新 RMS/Peak/dBFS（不送入 ASR、不落盘）。
pub struct MicLevelMonitor {
    stop: Arc<AtomicBool>,
    snapshot: Arc<Mutex<MicLevelSnapshot>>,
    handle: Option<JoinHandle<()>>,
}

impl MicLevelMonitor {
    pub fn start(preferred_device: Option<String>) -> Result<Self, AudioError> {
        let mut src = match preferred_device {
            Some(name) => CpalMicSource::with_device_name(name),
            None => CpalMicSource::system_default(),
        };
        let device_name = src.device_name();
        let mut stream = src.start()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let snapshot = Arc::new(Mutex::new(MicLevelSnapshot {
            running: true,
            device_name,
            ..MicLevelSnapshot::default()
        }));
        let snap_bg = Arc::clone(&snapshot);

        let handle = thread::Builder::new()
            .name("lexvox-mic-monitor".into())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match stream.recv_frame(Duration::from_millis(30)) {
                        Ok(Some(frame)) => {
                            if let Ok(mut g) = snap_bg.lock() {
                                g.rms = frame.rms;
                                g.peak = frame.peak;
                                g.db_fs = rms_to_dbfs(frame.rms);
                                g.frames_received = g.frames_received.saturating_add(1);
                                if frame.peak > 1e-6 || frame.rms > 1e-6 {
                                    g.non_zero_frames = g.non_zero_frames.saturating_add(1);
                                }
                                g.last_error = None;
                            }
                        }
                        Ok(None) => {
                            if stream.is_eof() {
                                break;
                            }
                        }
                        Err(err) => {
                            if let Ok(mut g) = snap_bg.lock() {
                                g.last_error = Some(err.to_string());
                                g.running = false;
                            }
                            break;
                        }
                    }
                }
                stream.stop();
                if let Ok(mut g) = snap_bg.lock() {
                    g.running = false;
                }
            })
            .map_err(|e| AudioError::StreamFailed(format!("创建电平监测线程失败：{e}")))?;

        Ok(Self {
            stop,
            snapshot,
            handle: Some(handle),
        })
    }

    pub fn snapshot(&self) -> MicLevelSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        if let Ok(mut g) = self.snapshot.lock() {
            g.running = false;
        }
    }
}

impl Drop for MicLevelMonitor {
    fn drop(&mut self) {
        self.stop();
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
            MicPermissionStatus::NotDetermined => {
                return Err(AudioError::PermissionDenied(
                    "尚未授予麦克风权限，请在系统授权弹窗或「系统设置 → 隐私与安全性 → 麦克风」中允许 LexVox。".into(),
                ));
            }
            MicPermissionStatus::Denied => {
                return Err(AudioError::PermissionDenied(
                    "麦克风权限已被拒绝，请在「系统设置 → 隐私与安全性 → 麦克风」中允许 LexVox。".into(),
                ));
            }
            MicPermissionStatus::Restricted => {
                return Err(AudioError::PermissionDenied(
                    "当前系统策略限制访问麦克风。".into(),
                ));
            }
            MicPermissionStatus::Authorized | MicPermissionStatus::Unknown => {}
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
                    MonoResampler::new(in_rate, channels, TARGET_SAMPLE_RATE, FRAME_SAMPLES)
                        .with_agc(true);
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
    use std::{
        ffi::{c_char, c_void},
        sync::{Mutex, OnceLock, mpsc},
        time::Duration,
    };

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

    unsafe extern "C" {
        static _NSConcreteGlobalBlock: c_void;
    }

    /// Clang Block ABI（BLOCK_IS_GLOBAL = 1 << 28），供 AVFoundation 异步回调复用静态块，
    /// Block_copy/Block_release 均为空操作，跨队列回调零悬垂风险。
    #[repr(C)]
    struct BlockDescriptor {
        reserved: usize,
        size: usize,
    }

    #[repr(C)]
    struct GlobalBoolBlock {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: unsafe extern "C" fn(*mut c_void, bool),
        descriptor: *const BlockDescriptor,
    }

    // SAFETY: GlobalBoolBlock 仅包含静态只读元数据与无状态函数指针。
    unsafe impl Send for GlobalBoolBlock {}
    unsafe impl Sync for GlobalBoolBlock {}

    const BLOCK_IS_GLOBAL: i32 = 1 << 28;
    static BLOCK_DESC: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<GlobalBoolBlock>(),
    };
    static MIC_BLOCK: OnceLock<GlobalBoolBlock> = OnceLock::new();
    static MIC_WAITERS: OnceLock<Mutex<Vec<mpsc::Sender<bool>>>> = OnceLock::new();

    unsafe extern "C" fn on_mic_request_complete(_block: *mut c_void, granted: bool) {
        if let Some(waiters) = MIC_WAITERS.get()
            && let Ok(mut list) = waiters.lock()
        {
            for tx in list.drain(..) {
                let _ = tx.send(granted);
            }
        }
    }

    fn global_completion_block() -> *const GlobalBoolBlock {
        let block = MIC_BLOCK.get_or_init(|| GlobalBoolBlock {
            isa: &raw const _NSConcreteGlobalBlock,
            flags: BLOCK_IS_GLOBAL,
            reserved: 0,
            invoke: on_mic_request_complete,
            descriptor: &raw const BLOCK_DESC,
        });
        block as *const GlobalBoolBlock
    }

    pub fn query() -> MicPermissionStatus {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let status = query_inner();
            objc_autoreleasePoolPop(pool);
            status
        }
    }

    pub fn request_blocking() -> MicPermissionStatus {
        let current = query();
        if current != MicPermissionStatus::NotDetermined {
            return current;
        }
        let (tx, rx) = mpsc::channel();
        {
            let waiters = MIC_WAITERS.get_or_init(|| Mutex::new(Vec::new()));
            if let Ok(mut list) = waiters.lock() {
                list.push(tx);
            }
        }
        unsafe {
            let pool = objc_autoreleasePoolPush();
            trigger_request_inner();
            objc_autoreleasePoolPop(pool);
        }
        // 等待用户在系统弹窗中做出选择（超时后仍回读实时授权状态）
        let _ = rx.recv_timeout(Duration::from_secs(120));
        query()
    }

    unsafe fn trigger_request_inner() {
        let av_cls = unsafe { objc_getClass(c"AVCaptureDevice".as_ptr()) };
        let ns_str_cls = unsafe { objc_getClass(c"NSString".as_ptr()) };
        if av_cls.is_null() || ns_str_cls.is_null() {
            return;
        }
        let sel_str = unsafe { sel_registerName(c"stringWithUTF8String:".as_ptr()) };
        let sel_req = unsafe {
            sel_registerName(c"requestAccessForMediaType:completionHandler:".as_ptr())
        };

        let msg_str: unsafe extern "C" fn(
            *const c_void,
            *const c_void,
            *const c_char,
        ) -> *const c_void = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        let msg_req: unsafe extern "C" fn(
            *const c_void,
            *const c_void,
            *const c_void,
            *const c_void,
        ) = unsafe { std::mem::transmute(objc_msgSend as *const ()) };

        let media_type = unsafe { msg_str(ns_str_cls, sel_str, c"soun".as_ptr()) };
        if media_type.is_null() {
            return;
        }
        let block_ptr = global_completion_block() as *const c_void;
        unsafe { msg_req(av_cls, sel_req, media_type, block_ptr) };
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
