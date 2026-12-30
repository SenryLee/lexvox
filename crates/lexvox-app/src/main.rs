#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod floating;
mod platform;
mod settings;
mod theme;
mod voice_icon;

use assets::BrandTextures;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, ViewportBuilder, ViewportCommand};
use floating::FloatingPermissionWarning;
use lexvox_asr::{
    AsrEngine, AsrModel, LoadOptions, ModelFiles, TINYASR_LOCKED_REV, TinyAsrEngine,
    tinyasr_api_version,
};
use lexvox_audio::{
    AudioSource, CpalMicSource, InputDeviceInfo, MicHealthStatus, MicLevelMonitor,
    MicLevelSnapshot, MicPermissionStatus, WavFileSource, check_microphone_permission,
    classify_mic_health, list_input_devices, request_microphone_permission_blocking, rms_to_dbfs,
};
use lexvox_core::{
    AudioSourceFactory, PipelineConfig, PipelineHandle, PipelinePhase, PipelineRuntime,
    PipelineSnapshot, PreviewDisplayMode, RuntimeServices, VadConfig,
};
use lexvox_hotkey::{
    ActivationMode, HotkeyController, HotkeyDiagnostics, ProbeVerdict, TriggerConfig,
    platform_input_monitoring_trusted, request_input_monitoring_permission,
};
use lexvox_inject::{
    InjectionMode, PermissionStatus, PlatformInjector, TextInjector, query_frontmost_target,
    request_accessibility_permission,
};
use lexvox_lexicon::{LEXICON_SOURCE_COMMIT, LegalLexicon, LexiconStats, PostProcessor};
use lexvox_models::{ModelDirs, ModelSlot, Package, Row, Scanner, Status};
use lexvox_store::{
    ActivationModeSetting, AppConfig, AudioCacheStore, AuditHistoryStore, AuditRecord,
    BlacklistStore, CacheEntry, CacheUsage, ConfigStore, DiagnosticLogger, LogLevel, StoreDirs,
    UserLexiconStore, WindowGeometry, format_bytes, now_unix_ms, redact_user_paths,
    resolve_cache_dir, validate_writable_dir,
};
use platform::{FilePickKind, SystemSettingsPane};
use settings::{SettingAction, SettingsModel, SettingsUiState, Tab, from_hotkey_key, to_hotkey_key};
use std::{
    collections::HashSet,
    env,
    error::Error,
    fs, io,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};
#[cfg(target_os = "macos")]
use std::path::Path;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
use voice_icon::{VoiceAnimConfig, VoiceState};

const APP_BUNDLE_ID: &str = "com.lexvox.app";

#[derive(Clone, Debug)]
struct LaunchArgs {
    audio_file: Option<PathBuf>,
    paced: bool,
    trailing_silence_ms: u64,
    auto_trigger: bool,
    no_settings: bool,
    initial_tab: Option<Tab>,
    low_cpu: Option<bool>,
    threads: Option<usize>,
    simulated_hotkey: bool,
    no_permission_prompt: bool,
    self_test: bool,
    mic_probe_ms: Option<u64>,
    exit_after_ms: Option<u64>,
    exit_after_done_ms: Option<u64>,
    pause_after_partial_ms: Option<u64>,
    data_dir: Option<PathBuf>,
    inject_mode: Option<InjectionMode>,
    smoke_textbox: bool,
    demo_done_sequence: bool,
}

impl Default for LaunchArgs {
    fn default() -> Self {
        Self {
            audio_file: None,
            paced: true,
            trailing_silence_ms: 1_200,
            auto_trigger: false,
            no_settings: false,
            initial_tab: None,
            low_cpu: None,
            threads: None,
            simulated_hotkey: false,
            no_permission_prompt: false,
            self_test: false,
            mic_probe_ms: None,
            exit_after_ms: None,
            exit_after_done_ms: None,
            pause_after_partial_ms: None,
            data_dir: None,
            inject_mode: None,
            smoke_textbox: false,
            demo_done_sequence: false,
        }
    }
}

/// 根据当前三项权限与热键 Tap 状态，决定悬浮窗是否显示显式告警与深链接（纯函数可单测）。
fn compute_floating_permission_warning(
    mic_permission: MicPermissionStatus,
    input_monitoring_trusted: bool,
    accessibility_granted: bool,
    hotkey_diag: &HotkeyDiagnostics,
    audio_file_mode: bool,
) -> Option<FloatingPermissionWarning> {
    if !audio_file_mode
        && matches!(
            mic_permission,
            MicPermissionStatus::NotDetermined
                | MicPermissionStatus::Denied
                | MicPermissionStatus::Restricted
        )
    {
        return Some(FloatingPermissionWarning {
            badge: "需麦克风权限".to_owned(),
            message: format!(
                "麦克风权限{}，按触发键无法采集语音。请点击右侧打开系统设置允许 LexVox。",
                mic_permission.label()
            ),
            target_pane: SystemSettingsPane::Microphone,
            button_label: "打开麦克风设置".to_owned(),
        });
    }

    if !(hotkey_diag.simulated_only || hotkey_diag.is_effectively_active()) {
        let (target_pane, btn) = if !input_monitoring_trusted {
            (SystemSettingsPane::InputMonitoring, "打开输入监控设置")
        } else {
            (SystemSettingsPane::Accessibility, "打开辅助功能设置")
        };
        let msg = hotkey_diag.last_error.clone().unwrap_or_else(|| {
            "全局热键监听（CGEventTap）未激活，按 Fn 键暂时无响应，请授予输入监控/辅助功能权限。"
                .to_owned()
        });
        return Some(FloatingPermissionWarning {
            badge: "热键未就绪".to_owned(),
            message: msg,
            target_pane,
            button_label: btn.to_owned(),
        });
    }

    if !cfg!(windows) && !accessibility_granted {
        return Some(FloatingPermissionWarning {
            badge: "上屏需授权".to_owned(),
            message: "未授予「辅助功能」权限，录音定稿后将降级暂存剪贴板；请开启辅助功能以直接键入上屏。"
                .to_owned(),
            target_pane: SystemSettingsPane::Accessibility,
            button_label: "打开辅助功能设置".to_owned(),
        });
    }

    None
}

fn default_asr_threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4))
        .unwrap_or(4)
}

fn effective_threads(cfg_threads: usize) -> usize {
    if cfg_threads == 0 {
        default_asr_threads()
    } else {
        cfg_threads.clamp(1, 32)
    }
}

fn can_switch_model_in_phase(phase: PipelinePhase, model_loading: bool) -> Result<(), &'static str> {
    if matches!(phase, PipelinePhase::Listening | PipelinePhase::Processing) {
        return Err("录音或识别进行中禁止切换模型，请先停录后再切换。");
    }
    if model_loading {
        return Err("已有模型正在加载中，请稍候。");
    }
    Ok(())
}

fn build_trigger_config(cfg: &AppConfig) -> TriggerConfig {
    let mode = match cfg.listen.activation_mode {
        ActivationModeSetting::PushToTalk => ActivationMode::PushToTalk,
        ActivationModeSetting::Toggle => ActivationMode::Toggle,
        ActivationModeSetting::HoldOrToggle => ActivationMode::HoldOrToggle {
            hold_threshold_ms: cfg.listen.hold_threshold_ms.clamp(100, 1500),
        },
    };
    TriggerConfig {
        mode,
        ..TriggerConfig::default()
    }
}

fn build_pipeline_config(cfg: &AppConfig) -> PipelineConfig {
    let vad = VadConfig {
        auto_stop_on_silence: cfg.duration.auto_stop_on_silence,
        auto_stop_silence_ms: cfg.duration.auto_stop_silence_secs.clamp(5, 30) * 1000,
        ..VadConfig::default()
    };
    PipelineConfig {
        lang: cfg.models.default_lang.clone(),
        low_cpu: cfg.engine.low_cpu,
        soft_limit_ms: cfg.duration.soft_limit_secs.clamp(10, 600) * 1000,
        auto_continue_on_soft_limit: cfg.duration.auto_continue,
        vad,
        ..PipelineConfig::default()
    }
}

fn parse_launch_args() -> LaunchArgs {
    let mut cfg = LaunchArgs::default();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--audio-file" => {
                if let Some(p) = args.next() {
                    cfg.audio_file = Some(PathBuf::from(p));
                }
            }
            "--unpaced" => cfg.paced = false,
            "--trailing-silence-ms" => {
                if let Some(v) = args.next()
                    && let Ok(ms) = v.parse()
                {
                    cfg.trailing_silence_ms = ms;
                }
            }
            "--auto-trigger" => cfg.auto_trigger = true,
            "--no-settings" => cfg.no_settings = true,
            "--tab" => {
                if let Some(v) = args.next() {
                    cfg.initial_tab = Tab::from_cli_name(&v);
                }
            }
            "--low-cpu" => {
                if let Some(v) = args.next() {
                    cfg.low_cpu = Some(matches!(v.as_str(), "1" | "true" | "yes"));
                }
            }
            "--threads" => {
                if let Some(v) = args.next()
                    && let Ok(n) = v.parse::<usize>()
                {
                    cfg.threads = Some(n.max(1));
                }
            }
            "--simulated-hotkey" => cfg.simulated_hotkey = true,
            "--no-permission-prompt" => cfg.no_permission_prompt = true,
            "--self-test" => cfg.self_test = true,
            "--mic-probe-ms" => {
                if let Some(v) = args.next()
                    && let Ok(ms) = v.parse()
                {
                    cfg.mic_probe_ms = Some(ms);
                }
            }
            "--exit-after-ms" => {
                if let Some(v) = args.next()
                    && let Ok(ms) = v.parse()
                {
                    cfg.exit_after_ms = Some(ms);
                }
            }
            "--exit-after-done-ms" => {
                if let Some(v) = args.next()
                    && let Ok(ms) = v.parse()
                {
                    cfg.exit_after_done_ms = Some(ms);
                }
            }
            "--pause-after-partial-ms" => {
                if let Some(v) = args.next()
                    && let Ok(ms) = v.parse()
                {
                    cfg.pause_after_partial_ms = Some(ms);
                }
            }
            "--data-dir" => {
                if let Some(p) = args.next() {
                    cfg.data_dir = Some(PathBuf::from(p));
                }
            }
            "--inject-mode" => {
                if let Some(v) = args.next() {
                    cfg.inject_mode = match v.as_str() {
                        "keystroke" => Some(InjectionMode::Keystroke),
                        "clipboard" | "clipboard_paste" => Some(InjectionMode::ClipboardPaste),
                        _ => None,
                    };
                }
            }
            "--smoke-textbox" => cfg.smoke_textbox = true,
            "--demo-done-sequence" => cfg.demo_done_sequence = true,
            _ => {}
        }
    }
    cfg
}

fn main() -> eframe::Result {
    let launch = parse_launch_args();
    // 预创建底部居中定位但初始隐藏的机器人指示窗：空闲时完全不可见、按键瞬间零建窗延迟弹出
    let init_display = platform::active_display_bounds(None);
    let init_pos = floating::compute_bottom_center_anchor(floating::FLOATING_SIZE, init_display);
    let viewport = ViewportBuilder::default()
        .with_icon(assets::app_window_icon())
        .with_inner_size(floating::FLOATING_SIZE)
        .with_position(init_pos)
        .with_visible(false)
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(true)
        .with_always_on_top();
    eframe::run_native(
        "LexVox",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(Shell::new(&cc.egui_ctx, launch)?))),
    )
}

struct FontFaceSpec {
    bytes: &'static [u8],
    index: u32,
}

struct SystemFonts {
    regular: FontFaceSpec,
    medium: FontFaceSpec,
    semibold: FontFaceSpec,
    mono: Option<FontFaceSpec>,
}

/// 从 OpenType TTC 字体集合中按 PostScript 名称定位目标字重索引（零外部依赖，兼容不同 macOS 版本）。
#[cfg(target_os = "macos")]
fn find_ttc_face_index(data: &[u8], targets: &[&str]) -> Option<u32> {
    if data.len() < 12 || &data[0..4] != b"ttcf" {
        return None;
    }
    let count = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
    let offsets_end = 12usize.checked_add(count.checked_mul(4)?)?;
    if offsets_end > data.len() {
        return None;
    }
    for i in 0..count {
        let off_pos = 12 + i * 4;
        let sfnt = u32::from_be_bytes(data[off_pos..off_pos + 4].try_into().ok()?) as usize;
        if let Some(ps_name) = read_sfnt_postscript_name(data, sfnt)
            && targets.iter().any(|t| *t == ps_name)
        {
            return Some(i as u32);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn read_sfnt_postscript_name(data: &[u8], sfnt: usize) -> Option<String> {
    if sfnt.checked_add(12)? > data.len() {
        return None;
    }
    let num_tables = u16::from_be_bytes(data[sfnt + 4..sfnt + 6].try_into().ok()?) as usize;
    let mut name_table = None;
    for t in 0..num_tables {
        let rec = sfnt + 12 + t * 16;
        if rec + 16 > data.len() {
            return None;
        }
        if &data[rec..rec + 4] == b"name" {
            let tbl_off = u32::from_be_bytes(data[rec + 8..rec + 12].try_into().ok()?) as usize;
            let tbl_len = u32::from_be_bytes(data[rec + 12..rec + 16].try_into().ok()?) as usize;
            name_table = Some((tbl_off, tbl_len));
            break;
        }
    }
    let (tbl_off, tbl_len) = name_table?;
    if tbl_off.checked_add(tbl_len)? > data.len() || tbl_len < 6 {
        return None;
    }
    let count = u16::from_be_bytes(data[tbl_off + 2..tbl_off + 4].try_into().ok()?) as usize;
    let storage_off =
        tbl_off + u16::from_be_bytes(data[tbl_off + 4..tbl_off + 6].try_into().ok()?) as usize;
    for i in 0..count {
        let rec = tbl_off + 6 + i * 12;
        if rec + 12 > data.len() {
            break;
        }
        let platform_id = u16::from_be_bytes(data[rec..rec + 2].try_into().ok()?);
        let name_id = u16::from_be_bytes(data[rec + 6..rec + 8].try_into().ok()?);
        if name_id != 6 {
            continue;
        }
        let len = u16::from_be_bytes(data[rec + 8..rec + 10].try_into().ok()?) as usize;
        let str_off =
            storage_off + u16::from_be_bytes(data[rec + 10..rec + 12].try_into().ok()?) as usize;
        if str_off.checked_add(len)? > data.len() {
            continue;
        }
        let raw = &data[str_off..str_off + len];
        if platform_id == 1 {
            return Some(String::from_utf8_lossy(raw).into_owned());
        }
        if platform_id == 3 && len.is_multiple_of(2) {
            let u16s: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16(&u16s).ok();
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn find_pingfang_path() -> Option<PathBuf> {
    let direct = PathBuf::from("/System/Library/Fonts/PingFang.ttc");
    if direct.is_file() {
        return Some(direct);
    }
    let assets_root = Path::new("/System/Library/AssetsV2");
    let entries = fs::read_dir(assets_root).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name
            .to_string_lossy()
            .starts_with("com_apple_MobileAsset_Font")
        {
            continue;
        }
        if let Ok(sub) = fs::read_dir(entry.path()) {
            for asset in sub.flatten() {
                let candidate = asset.path().join("AssetData/PingFang.ttc");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn load_system_fonts() -> io::Result<SystemFonts> {
    static CJK_MMAP: OnceLock<memmap2::Mmap> = OnceLock::new();
    static MONO_MMAP: OnceLock<Option<memmap2::Mmap>> = OnceLock::new();

    let (cjk_bytes, is_pingfang) = if let Some(path) = find_pingfang_path()
        && let Ok(file) = fs::File::open(&path)
        // SAFETY: 仅映射 macOS 系统只读卷/资产目录中的字库，运行期间不会被改写或截断。
        && let Ok(map) = unsafe { memmap2::Mmap::map(&file) }
    {
        (CJK_MMAP.get_or_init(|| map).as_ref(), true)
    } else {
        let file = fs::File::open("/System/Library/Fonts/Hiragino Sans GB.ttc")
            .or_else(|_| fs::File::open("/System/Library/Fonts/STHeiti Light.ttc"))?;
        // SAFETY: 仅映射 macOS 只读系统卷上的字库，运行期间不会被改写或截断。
        let map = unsafe { memmap2::Mmap::map(&file)? };
        (CJK_MMAP.get_or_init(|| map).as_ref(), false)
    };

    let (regular_idx, medium_idx, semibold_idx) = if is_pingfang {
        let reg = find_ttc_face_index(cjk_bytes, &["PingFangSC-Regular"]).unwrap_or(0);
        let med = find_ttc_face_index(cjk_bytes, &["PingFangSC-Medium"]).unwrap_or(reg);
        let semi = find_ttc_face_index(cjk_bytes, &["PingFangSC-Semibold"]).unwrap_or(med);
        (reg, med, semi)
    } else {
        let reg = find_ttc_face_index(cjk_bytes, &["HiraginoSansGB-W3"]).unwrap_or(0);
        let bold = find_ttc_face_index(cjk_bytes, &["HiraginoSansGB-W6"]).unwrap_or(reg);
        (reg, bold, bold)
    };

    let mono_bytes = MONO_MMAP
        .get_or_init(|| {
            let file = fs::File::open("/System/Library/Fonts/Menlo.ttc").ok()?;
            // SAFETY: 仅映射 macOS 只读系统卷上的 Menlo 字库。
            unsafe { memmap2::Mmap::map(&file).ok() }
        })
        .as_deref();

    let mono = mono_bytes.map(|bytes| FontFaceSpec {
        bytes,
        index: find_ttc_face_index(bytes, &["Menlo-Regular"]).unwrap_or(0),
    });

    Ok(SystemFonts {
        regular: FontFaceSpec {
            bytes: cjk_bytes,
            index: regular_idx,
        },
        medium: FontFaceSpec {
            bytes: cjk_bytes,
            index: medium_idx,
        },
        semibold: FontFaceSpec {
            bytes: cjk_bytes,
            index: semibold_idx,
        },
        mono,
    })
}

#[cfg(windows)]
fn load_system_fonts() -> io::Result<SystemFonts> {
    static REGULAR: OnceLock<Vec<u8>> = OnceLock::new();
    static BOLD: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static MONO: OnceLock<Option<Vec<u8>>> = OnceLock::new();

    let fonts_dir = PathBuf::from(
        std::env::var_os("WINDIR").ok_or_else(|| io::Error::other("找不到 Windows 字体目录"))?,
    )
    .join("Fonts");
    let reg_data = fs::read(fonts_dir.join("msyh.ttc"))?;
    let reg_bytes = REGULAR.get_or_init(|| reg_data).as_slice();
    let bold_bytes = BOLD
        .get_or_init(|| fs::read(fonts_dir.join("msyhbd.ttc")).ok())
        .as_deref()
        .unwrap_or(reg_bytes);
    let mono_bytes = MONO
        .get_or_init(|| fs::read(fonts_dir.join("consola.ttf")).ok())
        .as_deref();

    Ok(SystemFonts {
        regular: FontFaceSpec {
            bytes: reg_bytes,
            index: 0,
        },
        medium: FontFaceSpec {
            bytes: bold_bytes,
            index: 0,
        },
        semibold: FontFaceSpec {
            bytes: bold_bytes,
            index: 0,
        },
        mono: mono_bytes.map(|bytes| FontFaceSpec { bytes, index: 0 }),
    })
}

fn configure_fonts(ctx: &egui::Context) -> io::Result<()> {
    let sys = load_system_fonts()?;
    let mut fonts = FontDefinitions::default();

    let mut regular = FontData::from_static(sys.regular.bytes);
    regular.index = sys.regular.index;
    fonts
        .font_data
        .insert("sys_regular".into(), Arc::new(regular));

    let mut medium = FontData::from_static(sys.medium.bytes);
    medium.index = sys.medium.index;
    fonts
        .font_data
        .insert("sys_medium".into(), Arc::new(medium));

    let mut semibold = FontData::from_static(sys.semibold.bytes);
    semibold.index = sys.semibold.index;
    fonts
        .font_data
        .insert("sys_semibold".into(), Arc::new(semibold));

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "sys_regular".into());

    fonts.families.insert(
        FontFamily::Name(theme::FAMILY_MEDIUM.into()),
        vec!["sys_medium".into(), "sys_regular".into()],
    );
    fonts.families.insert(
        FontFamily::Name(theme::FAMILY_SEMIBOLD.into()),
        vec![
            "sys_semibold".into(),
            "sys_medium".into(),
            "sys_regular".into(),
        ],
    );

    let mono_family = fonts.families.entry(FontFamily::Monospace).or_default();
    if let Some(mono) = sys.mono {
        let mut mono_data = FontData::from_static(mono.bytes);
        mono_data.index = mono.index;
        fonts
            .font_data
            .insert("sys_mono".into(), Arc::new(mono_data));
        mono_family.insert(0, "sys_mono".into());
    }
    mono_family.push("sys_regular".into());

    ctx.set_fonts(fonts);
    Ok(())
}

fn tray() -> Result<(TrayIcon, MenuItem), Box<dyn Error + Send + Sync>> {
    let status = MenuItem::with_id("status", "状态：初始化中…", false, None);
    let settings = MenuItem::with_id("settings", "设置…", true, None);
    let diagnostics = MenuItem::with_id("diagnostics", "权限与诊断…", true, None);
    let quit = MenuItem::with_id("quit", "退出 LexVox", true, None);
    let menu = Menu::with_items(&[&status, &settings, &diagnostics, &quit])?;
    let icon = assets::tray_icon_rgba();
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LexVox · 法锤语音输入法")
        .with_icon(Icon::from_rgba(icon.rgba, icon.width, icon.height)?)
        .with_icon_as_template(false)
        .build()?;
    Ok((tray, status))
}

#[derive(Clone, Copy, Debug)]
enum PickTarget {
    LexiconPath,
    CacheDir,
    DiagExport,
    HookScript,
}

enum Event {
    Menu(MenuEvent),
    Scanned(Vec<Row>),
    InputDevices(Vec<InputDeviceInfo>),
    MicPermissionResolved(MicPermissionStatus),
    ModelLoaded {
        id: String,
        label: String,
        builtin: bool,
        load_ms: u64,
    },
    ModelLoadFailed {
        id: String,
        builtin: bool,
        detail: String,
    },
    Pipeline(Box<PipelineSnapshot>),
    PathPicked {
        target: PickTarget,
        result: Result<Option<PathBuf>, String>,
    },
}

struct Shell {
    _tray: TrayIcon,
    tray_status_item: MenuItem,
    last_tray_status_text: String,
    launch: LaunchArgs,
    store_dirs: StoreDirs,
    config_store: ConfigStore,
    config_recovery_notice: String,
    user_lexicon_store: UserLexiconStore,
    blacklist_store: BlacklistStore,
    audit_records: Vec<AuditRecord>,
    last_audit_generation: u64,
    last_cache_generation: u64,
    cache_usage: CacheUsage,
    cache_entries: Vec<CacheEntry>,
    diag_logger: DiagnosticLogger,
    lexicon_stats: LexiconStats,
    all_sectors: Vec<String>,
    dirs: ModelDirs,
    model_slot: Arc<ModelSlot<Arc<dyn AsrModel>>>,
    preferred_mic: Arc<Mutex<Option<String>>>,
    injector: Arc<dyn TextInjector>,
    pipeline: PipelineHandle,
    events: mpsc::Receiver<Event>,
    event_tx: mpsc::Sender<Event>,
    rescan: mpsc::SyncSender<()>,
    rows: Vec<Row>,
    settings_open: bool,
    tab: Tab,
    ui_state: SettingsUiState,
    scanning: bool,
    model_loading: bool,
    active_model_id: Option<String>,
    active_model_label: String,
    active_model_builtin: Option<bool>,
    failed_autoload_keys: HashSet<(String, bool)>,
    model_error_detail: Option<String>,
    dismissed_errors: Vec<String>,
    warning_dismissed: bool,
    floating_window_configured: bool,
    floating_visible: bool,
    session_display_bounds: Option<(f32, f32, f32, f32)>,
    caret_anchor_summary: String,
    last_floating_pos: Option<[f32; 2]>,
    last_saved_settings_geo: Option<WindowGeometry>,
    last_tab: Tab,
    done_auto_collapse_at: Option<Instant>,
    hotkey_status_text: String,
    audio_status_text: String,
    mic_permission: MicPermissionStatus,
    input_monitoring_trusted: bool,
    accessibility_permission: PermissionStatus,
    input_devices: Vec<InputDeviceInfo>,
    devices_enumerated: bool,
    last_mic_stream_error: Option<String>,
    mic_monitor: Option<MicLevelMonitor>,
    mic_monitor_snapshot: MicLevelSnapshot,
    last_perm_poll: Instant,
    was_any_focused: bool,
    app_cdhash: String,
    multi_copy_warning: Option<String>,
    exe_path_display: String,
    self_test_ran: bool,
    mic_probe_done: bool,
    message: String,
    textures: BrandTextures,
    voice_state: VoiceState,
    demo_state: Option<VoiceState>,
    anim: VoiceAnimConfig,
    snapshot: PipelineSnapshot,
    current_floating_size: [f32; 2],
    started_at: Instant,
    auto_triggered: bool,
    logged_first_partial: bool,
    logged_done: bool,
    done_at: Option<Instant>,
    smoke_textbox_content: String,
}

impl Shell {
    fn new(ctx: &egui::Context, launch: LaunchArgs) -> Result<Self, Box<dyn Error + Send + Sync>> {
        configure_fonts(ctx)?;
        theme::apply_settings_theme(ctx);
        let textures = BrandTextures::load(ctx);
        let dirs = ModelDirs::platform()?;
        let message = dirs
            .ensure_user()
            .err()
            .map(|err| format!("无法创建模型目录，请检查权限。{err}"))
            .unwrap_or_default();

        // 加载本地存储（损坏时自动备份并回落默认值，绝不丢词表与历史）
        let store_dirs = if let Some(custom) = &launch.data_dir {
            StoreDirs::new(custom)
        } else {
            StoreDirs::platform()?
        };
        let _ = store_dirs.ensure_all();
        let (mut config_store, recovery_opt) = ConfigStore::load_or_recover(store_dirs.config_path());
        let config_recovery_notice = recovery_opt.unwrap_or_default();

        // 回读真实系统开机启动状态以保证界面与系统一致
        config_store.get_mut().general.launch_at_login = platform::is_launch_at_login_enabled();
        if let Some(mode_override) = launch.inject_mode {
            config_store.get_mut().injection.mode = mode_override;
        }
        if let Some(low_cpu_override) = launch.low_cpu {
            config_store.get_mut().engine.low_cpu = low_cpu_override;
        }
        if let Some(threads_override) = launch.threads {
            config_store.get_mut().engine.threads = threads_override;
        }
        let app_cfg = config_store.get().clone();

        // 若启用「退出时清除」，启动时亦确保缓存目录为空（spec §9.2）
        let cache_store = AudioCacheStore::from_config(&store_dirs, &app_cfg.cache);
        let _ = cache_store.clear_on_exit_if_enabled(&app_cfg.cache);
        let cache_usage = cache_store.usage();
        let cache_entries = cache_store.list_entries();

        let diag_logger =
            DiagnosticLogger::new(store_dirs.diagnostic_log_path(), app_cfg.advanced.log_level);
        diag_logger.log(
            LogLevel::Info,
            "app",
            &format!(
                "LexVox v{} 启动，TinyASR API v{}，数据目录 {}",
                env!("CARGO_PKG_VERSION"),
                tinyasr_api_version(),
                store_dirs.root.display()
            ),
        );

        let user_lexicon_store = UserLexiconStore::open(store_dirs.user_lexicon_path())
            .unwrap_or_else(|_| UserLexiconStore::open(store_dirs.user_lexicon_path()).unwrap());
        let blacklist_store = BlacklistStore::open(store_dirs.blacklist_path())
            .unwrap_or_else(|_| BlacklistStore::open(store_dirs.blacklist_path()).unwrap());
        let audit_store = AuditHistoryStore::open(
            store_dirs.audit_history_path(),
            app_cfg.history.max_entries,
        )
        .ok();
        let audit_records = audit_store
            .as_ref()
            .map(|s| s.records().to_vec())
            .unwrap_or_default();

        let builtin_lex = LegalLexicon::load_builtin();
        let lexicon_stats = builtin_lex.stats();
        let all_sectors = builtin_lex.sectors().to_vec();
        let post_processor = Arc::new(PostProcessor::new(
            builtin_lex,
            user_lexicon_store.entries().to_vec(),
            blacklist_store.entries().to_vec(),
            app_cfg.lexicon.clone(),
        ));

        let (tx, events) = mpsc::channel();
        let (rescan, requests) = mpsc::sync_channel(1);
        let notify = {
            let ctx = ctx.clone();
            let tx = tx.clone();
            move |event| {
                let _ = tx.send(event);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        };

        let menu_notify = notify.clone();
        MenuEvent::set_event_handler(Some(move |event| menu_notify(Event::Menu(event))));

        let model_slot: Arc<ModelSlot<Arc<dyn AsrModel>>> = Arc::new(ModelSlot::new());
        let preferred_mic = Arc::new(Mutex::new(app_cfg.listen.mic_device.clone()));
        let mic_permission = check_microphone_permission();
        let mut input_monitoring_trusted = platform_input_monitoring_trusted();
        let injector: Arc<dyn TextInjector> = Arc::new(PlatformInjector::new());
        let mut accessibility_permission = injector.check_permission();
        let input_devices: Vec<InputDeviceInfo> = Vec::new();
        let exe_path_display = env::current_exe()
            .map(|p| redact_user_paths(&p.display().to_string()))
            .unwrap_or_else(|_| "未知".to_owned());
        let (app_cdhash, multi_copy_warning) = platform::current_app_cdhash_and_copy_warning();

        // 首次启动 / 未授权时通过官方系统 API 主动触发授权路径（绝不用假弹窗冒充系统弹窗；
        // 自动化冒烟或显式 --no-permission-prompt 时跳过交互提示，防止无人值守阻塞）。
        let should_prompt_permissions =
            !launch.simulated_hotkey && !launch.auto_trigger && !launch.no_permission_prompt;
        if should_prompt_permissions {
            if mic_permission == MicPermissionStatus::NotDetermined {
                diag_logger.log(
                    LogLevel::Info,
                    "perm",
                    "麦克风权限为 NotDetermined，后台主动调用 AVCaptureDevice.requestAccessForMediaType:",
                );
                let mic_notify = notify.clone();
                let _ = thread::Builder::new()
                    .name("lexvox-mic-auth".into())
                    .spawn(move || {
                        let resolved = request_microphone_permission_blocking();
                        mic_notify(Event::MicPermissionResolved(resolved));
                    });
            }
            if !input_monitoring_trusted {
                diag_logger.log(
                    LogLevel::Info,
                    "perm",
                    "输入监控未授权，主动调用 CGRequestListenEventAccess 触发系统提示并登记应用",
                );
                input_monitoring_trusted = request_input_monitoring_permission();
            }
            if !accessibility_permission.is_granted() {
                diag_logger.log(
                    LogLevel::Info,
                    "perm",
                    "辅助功能未授权，主动调用 AXIsProcessTrustedWithOptions(Prompt=true) 触发系统提示并登记应用",
                );
                let _ = request_accessibility_permission();
                accessibility_permission = injector.check_permission();
            }
        }

        // macOS 在未获麦克风授权前枚举 cpal::input_devices 会触发 AudioUnit TCC 阻塞主线程；
        // 仅在已授权（或非 macOS）时后台异步枚举输入设备，确保冷启动与窗口首帧零阻塞。
        if matches!(
            mic_permission,
            MicPermissionStatus::Authorized | MicPermissionStatus::Unknown
        ) {
            let dev_notify = notify.clone();
            let _ = thread::Builder::new()
                .name("lexvox-audio-enum".into())
                .spawn(move || {
                    dev_notify(Event::InputDevices(list_input_devices()));
                });
        }

        // 音频源工厂：默认接入 cpal 系统/指定麦克风，传入 `--audio-file` 时切换为文件音频源。
        let (audio_status_text, source_factory): (String, AudioSourceFactory) =
            if let Some(wav_path) = launch.audio_file.clone() {
                let paced = launch.paced;
                let trailing = launch.trailing_silence_ms;
                let desc = format!("文件音频源：{}（paced={}）", wav_path.display(), paced);
                let factory: AudioSourceFactory = Box::new(move || {
                    Box::new(
                        WavFileSource::new(&wav_path)
                            .with_paced(paced)
                            .with_trim_leading_silence(true)
                            .with_trailing_silence_ms(trailing),
                    )
                });
                (desc, factory)
            } else {
                let preferred_ref = Arc::clone(&preferred_mic);
                let init_mic = match app_cfg.listen.mic_device.as_deref() {
                    Some(name) => CpalMicSource::with_device_name(name),
                    None => CpalMicSource::system_default(),
                };
                let desc = format!("{} · 权限：{}", init_mic.device_name(), mic_permission.label());
                let factory: AudioSourceFactory = Box::new(move || {
                    let chosen = preferred_ref
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    match chosen {
                        Some(name) => Box::new(CpalMicSource::with_device_name(name)),
                        None => Box::new(CpalMicSource::system_default()),
                    }
                });
                (desc, factory)
            };

        let primary_key = to_hotkey_key(app_cfg.listen.primary_key);
        let fallback_key = to_hotkey_key(app_cfg.listen.fallback_key);
        let hotkey_event_log_path = store_dirs.logs_dir().join("hotkey-events.log");
        let hotkey = if launch.simulated_hotkey || launch.auto_trigger {
            HotkeyController::simulated_only(primary_key, "自动化模拟触发模式")
        } else {
            HotkeyController::start_with_log(
                primary_key,
                fallback_key,
                Some(hotkey_event_log_path),
            )
        };
        let hotkey_status_text = hotkey.live_status().summary();
        let initial_hotkey_diag = hotkey.diagnostics();
        diag_logger.log(
            if initial_hotkey_diag.simulated_only
                || initial_hotkey_diag.is_effectively_active()
            {
                LogLevel::Info
            } else {
                LogLevel::Warn
            },
            "perm",
            &format!(
                "启动权限与热键状态：cdhash={} mic={:?} input_monitoring={} accessibility={} placement={} add_mode={} run_mode={} tap_created={} tap_enabled={} perm={} error={:?}",
                app_cdhash,
                mic_permission,
                input_monitoring_trusted,
                accessibility_permission.is_granted(),
                initial_hotkey_diag.tap_placement,
                initial_hotkey_diag.runloop_add_mode,
                initial_hotkey_diag.runloop_run_mode,
                initial_hotkey_diag.tap_created,
                initial_hotkey_diag.tap_enabled,
                initial_hotkey_diag.permission_granted,
                initial_hotkey_diag.last_error
            ),
        );

        let pipeline_cfg = build_pipeline_config(&app_cfg);
        let trigger_cfg = build_trigger_config(&app_cfg);
        let services = RuntimeServices {
            post_processor: Some(post_processor),
            injector: Some(Arc::clone(&injector)),
            injection_config: app_cfg.injection.clone(),
            audit_store,
            history_enabled: app_cfg.history.enabled,
            store_dirs: Some(store_dirs.clone()),
            cache_config: app_cfg.cache.clone(),
            hook_enabled: app_cfg.advanced.hook_enabled,
            hook_path: app_cfg.advanced.hook_path.clone(),
        };
        if launch.auto_trigger {
            eprintln!(
                "[LEXVOX-SMOKE] data_dir=\"{}\" inject_mode={:?} inject_permission=\"{}\"",
                store_dirs.root.display(),
                app_cfg.injection.mode,
                accessibility_permission.summary()
            );
        }
        let pipe_notify = notify.clone();
        let pipeline = PipelineRuntime::spawn_with_services(
            Arc::clone(&model_slot),
            source_factory,
            hotkey,
            trigger_cfg,
            pipeline_cfg,
            services,
            move |snap| pipe_notify(Event::Pipeline(Box::new(snap))),
        )?;
        // 冷启动即声明模型扫描/加载中，防止用户在头 1 秒按下触发键误报「请放置模型包」
        pipeline.set_model_loading_status(true, None);

        // 模型目录后台扫描线程（事件驱动零闲置轮询：仅在启动、手动刷新、切入模型页或用户拖入文件稳定期内唤醒）
        let mut scanner = Scanner::new(dirs.clone());
        let scan_notify = notify.clone();
        thread::Builder::new()
            .name("model-scan".into())
            .spawn(move || {
                let mut manual = true;
                loop {
                    let rows = if manual {
                        scanner.rescan()
                    } else {
                        scanner.poll(Instant::now())
                    };
                    let waiting = rows.iter().any(|row| row.status == Status::Waiting);
                    scan_notify(Event::Scanned(rows));
                    manual = if waiting {
                        match requests.recv_timeout(Duration::from_secs(1)) {
                            Ok(()) => true,
                            Err(mpsc::RecvTimeoutError::Timeout) => false,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match requests.recv() {
                            Ok(()) => true,
                            Err(_) => break,
                        }
                    };
                }
            })?;

        let last_saved_settings_geo = app_cfg.general.settings_window_geometry;

        let snapshot = pipeline.snapshot();
        let settings_open = !launch.no_settings;
        let tab = launch.initial_tab.unwrap_or(Tab::Listen);
        let ui_state = SettingsUiState::new(&store_dirs, &app_cfg);
        let (tray_icon, tray_status_item) = tray()?;

        let mut shell = Self {
            _tray: tray_icon,
            tray_status_item,
            last_tray_status_text: String::new(),
            launch,
            store_dirs,
            config_store,
            config_recovery_notice,
            user_lexicon_store,
            blacklist_store,
            audit_records,
            last_audit_generation: 0,
            last_cache_generation: 0,
            cache_usage,
            cache_entries,
            diag_logger,
            lexicon_stats,
            all_sectors,
            dirs,
            model_slot,
            preferred_mic,
            injector,
            pipeline,
            events,
            event_tx: tx,
            rescan,
            rows: vec![],
            settings_open,
            tab,
            ui_state,
            scanning: true,
            model_loading: false,
            active_model_id: None,
            active_model_label: String::new(),
            active_model_builtin: None,
            failed_autoload_keys: HashSet::new(),
            model_error_detail: None,
            dismissed_errors: Vec::new(),
            warning_dismissed: false,
            floating_window_configured: false,
            floating_visible: false,
            session_display_bounds: None,
            caret_anchor_summary: format!(
                "底部居中固定锚点（距底边 {:.0}px 避让 Dock，空闲隐藏）",
                floating::BOTTOM_ANCHOR_CLEARANCE_PX
            ),
            last_floating_pos: None,
            last_saved_settings_geo,
            last_tab: tab,
            done_auto_collapse_at: None,
            hotkey_status_text,
            audio_status_text,
            mic_permission,
            input_monitoring_trusted,
            accessibility_permission,
            input_devices,
            devices_enumerated: false,
            last_mic_stream_error: None,
            mic_monitor: None,
            mic_monitor_snapshot: MicLevelSnapshot::default(),
            last_perm_poll: Instant::now(),
            was_any_focused: true,
            app_cdhash,
            multi_copy_warning,
            exe_path_display,
            self_test_ran: false,
            mic_probe_done: false,
            message,
            textures,
            voice_state: VoiceState::Idle,
            demo_state: None,
            anim: VoiceAnimConfig::default(),
            snapshot,
            current_floating_size: floating::FLOATING_SIZE,
            started_at: Instant::now(),
            auto_triggered: false,
            logged_first_partial: false,
            logged_done: false,
            done_at: None,
            smoke_textbox_content: String::new(),
        };
        shell.update_tray_status();
        Ok(shell)
    }

    fn current_mic_health(&self) -> MicHealthStatus {
        let stream_err = self
            .mic_monitor_snapshot
            .last_error
            .as_deref()
            .or(self.last_mic_stream_error.as_deref());
        classify_mic_health(
            self.mic_permission,
            self.config_store.get().listen.mic_device.as_deref(),
            &self.input_devices,
            self.devices_enumerated,
            stream_err,
        )
    }

    fn floating_permission_warning(&self) -> Option<FloatingPermissionWarning> {
        compute_floating_permission_warning(
            self.mic_permission,
            self.input_monitoring_trusted,
            self.accessibility_permission.is_granted(),
            &self.snapshot.hotkey_diagnostics,
            self.launch.audio_file.is_some(),
        )
    }

    fn update_tray_status(&mut self) {
        let next = if self.snapshot.phase == PipelinePhase::Listening {
            "状态：正在聆听…".to_owned()
        } else if let Some(warn) = self.floating_permission_warning() {
            format!("状态：{}（点「权限与诊断…」排查）", warn.badge)
        } else {
            format!(
                "状态：待机就绪 · {}",
                self.config_store.get().listen.primary_key.label()
            )
        };
        if next != self.last_tray_status_text {
            self.tray_status_item.set_text(&next);
            self.last_tray_status_text = next;
        }
    }

    fn stop_mic_monitor(&mut self) {
        if let Some(mut mon) = self.mic_monitor.take() {
            mon.stop();
            self.mic_monitor_snapshot = mon.snapshot();
            self.mic_monitor_snapshot.running = false;
        }
    }

    fn spawn_input_device_enum(&self, ctx: &egui::Context) {
        let tx = self.event_tx.clone();
        let ctx_bg = ctx.clone();
        let _ = thread::Builder::new()
            .name("lexvox-audio-enum".into())
            .spawn(move || {
                let _ = tx.send(Event::InputDevices(list_input_devices()));
                ctx_bg.request_repaint_of(egui::ViewportId::ROOT);
            });
    }

    fn spawn_mic_permission_request(&self, ctx: &egui::Context) {
        let tx = self.event_tx.clone();
        let ctx_bg = ctx.clone();
        self.diag_logger.log(
            LogLevel::Info,
            "perm",
            "手动触发麦克风权限请求（AVCaptureDevice.requestAccessForMediaType:）",
        );
        let _ = thread::Builder::new()
            .name("lexvox-mic-auth".into())
            .spawn(move || {
                let resolved = request_microphone_permission_blocking();
                let _ = tx.send(Event::MicPermissionResolved(resolved));
                ctx_bg.request_repaint_of(egui::ViewportId::ROOT);
            });
    }

    fn refresh_permissions_and_rebind(&mut self, ctx: &egui::Context, force_rebind: bool) {
        let prev_mic = self.mic_permission;
        let prev_im = self.input_monitoring_trusted;
        let prev_ax = self.accessibility_permission.is_granted();

        self.mic_permission = check_microphone_permission();
        self.input_monitoring_trusted = platform_input_monitoring_trusted();
        self.accessibility_permission = self.injector.check_permission();

        if self.launch.audio_file.is_none() {
            let mic_name = self
                .config_store
                .get()
                .listen
                .mic_device
                .clone()
                .unwrap_or_else(|| CpalMicSource::system_default().device_name());
            self.audio_status_text = format!("{mic_name} · 权限：{}", self.mic_permission.label());
        }

        if self.mic_permission == MicPermissionStatus::Authorized
            && (prev_mic != MicPermissionStatus::Authorized || !self.devices_enumerated)
        {
            self.last_mic_stream_error = None;
            self.spawn_input_device_enum(ctx);
        }

        let tap_inactive = !(self.snapshot.hotkey_diagnostics.simulated_only
            || self.snapshot.hotkey_diagnostics.is_effectively_active());
        let perm_improved = (self.input_monitoring_trusted && !prev_im)
            || (self.accessibility_permission.is_granted() && !prev_ax);

        if !self.launch.simulated_hotkey
            && !self.launch.auto_trigger
            && (force_rebind || (tap_inactive && perm_improved))
        {
            self.pipeline.update_trigger_keys(
                to_hotkey_key(self.config_store.get().listen.primary_key),
                to_hotkey_key(self.config_store.get().listen.fallback_key),
            );
            self.diag_logger.log(
                LogLevel::Info,
                "perm",
                &format!(
                    "复检权限并重连热键：mic={:?} input_monitoring={} accessibility={}",
                    self.mic_permission,
                    self.input_monitoring_trusted,
                    self.accessibility_permission.is_granted()
                ),
            );
        }
        self.update_tray_status();
    }

    fn format_diagnostic_summary(&self) -> String {
        let hd = &self.snapshot.hotkey_diagnostics;
        let mh = self.current_mic_health();
        let mon = &self.mic_monitor_snapshot;
        let cur_rms = if self.is_live_recording() {
            self.snapshot.audio_level
        } else {
            mon.rms
        };
        let cur_db = if self.is_live_recording() || mon.running {
            rms_to_dbfs(cur_rms)
        } else {
            -60.0
        };
        let last_raw = hd
            .last_raw_event
            .as_ref()
            .map(|s| s.short_summary())
            .unwrap_or_else(|| "none".to_owned());
        let raw = format!(
            "App: LexVox v{}\nBundleId: {}\nCDHash: {}\nExecutable: {}\nMultiCopyWarning: {}\nEngine: TinyASR API v{} (rev {})\nActiveModel: {} (id={})\nModelErrorDetail: {}\nPermissions: mic={} | input_monitoring={} | accessibility={}\nHotkeyTap: {} (placement={} mask={} add_mode={} run_mode={} created={} running={} enabled={} perm={} ticks={} disabled_timeout={} disabled_input={} reenable_ok={} reenable_fail={})\nHotkeyError: {}\nRawEventCounts: flags_changed={} key_down={} key_up={} fn_events={} fallback_events={} dropped_log={}\nLastRawEvent: {}\nLastKeyEvent: unix_ms={:?} | {}\nLastStateMachineTransition: {}\nCapturedTarget: {} (revisions={})\nStreamGuardNotice: {}\nDismissedErrorsCount: {}\nRawEventLogPath: {}\nTrigger: primary={} | fallback={} | mode={:?} | hold_ms={} | fn_lock_inverted={}\nMicHealth: {} ({})\nMicLevel: {:.1} dBFS (rms={:.4} peak={:.4} frames={} non_zero={})\nSelfTest: {}\nLexicon: chinese-legal-terms@{} ({} terms / {} sectors)\nLowCPU: {}\nThreads: {}\nLogLevel: {}\nDataDir: {}\n",
            env!("CARGO_PKG_VERSION"),
            APP_BUNDLE_ID,
            self.app_cdhash,
            self.exe_path_display,
            self.multi_copy_warning.as_deref().unwrap_or("none"),
            tinyasr_api_version(),
            TINYASR_LOCKED_REV,
            self.active_model_label,
            self.active_model_id.as_deref().unwrap_or("none"),
            self.model_error_detail.as_deref().unwrap_or("none"),
            self.mic_permission.label(),
            self.input_monitoring_trusted,
            self.accessibility_permission.is_granted(),
            hd.tap_state_label(),
            hd.tap_placement,
            hd.event_mask_desc,
            hd.runloop_add_mode,
            hd.runloop_run_mode,
            hd.tap_created,
            hd.tap_running,
            hd.tap_enabled,
            hd.permission_granted,
            hd.runloop_ticks,
            hd.disabled_by_timeout_count,
            hd.disabled_by_user_input_count,
            hd.reenable_success_count,
            hd.reenable_failed_count,
            hd.last_error.as_deref().unwrap_or("none"),
            hd.raw_flags_changed_count,
            hd.raw_key_down_count,
            hd.raw_key_up_count,
            hd.fn_event_count,
            hd.fallback_event_count,
            hd.raw_dropped_log_count,
            last_raw,
            hd.last_event_unix_ms,
            hd.last_event_summary,
            self.snapshot.last_sm_transition,
            self.snapshot.captured_target_summary,
            self.snapshot.streaming_revision_count,
            self.snapshot.stream_guard_notice.as_deref().unwrap_or("none"),
            self.dismissed_errors.len(),
            hd.event_log_path.as_deref().unwrap_or("disabled"),
            self.config_store.get().listen.primary_key.label(),
            self.config_store.get().listen.fallback_key.label(),
            self.config_store.get().listen.activation_mode,
            self.config_store.get().listen.hold_threshold_ms,
            hd.fn_lock_inverted_detected,
            mh.short_label(),
            mh.detail(),
            cur_db,
            cur_rms,
            mon.peak,
            mon.frames_received,
            mon.non_zero_frames,
            self.snapshot
                .last_self_test
                .as_ref()
                .map(|r| r.summary.as_str())
                .unwrap_or("未运行"),
            &LEXICON_SOURCE_COMMIT[..8],
            self.lexicon_stats.raw_term_count,
            self.lexicon_stats.sector_count,
            self.config_store.get().engine.low_cpu,
            effective_threads(self.config_store.get().engine.threads),
            self.config_store.get().advanced.log_level.label(),
            self.store_dirs.root.display(),
        );
        redact_user_paths(&raw)
    }

    fn is_live_recording(&self) -> bool {
        matches!(
            self.snapshot.phase,
            PipelinePhase::Listening | PipelinePhase::Processing
        )
    }

    fn save_config(&mut self) {
        if let Err(err) = self.config_store.save() {
            self.message = format!("保存配置失败：{err}");
            self.diag_logger
                .log(LogLevel::Error, "config", &format!("保存配置失败：{err}"));
        }
    }

    fn rebuild_and_push_post_processor(&self) {
        let processor = Arc::new(PostProcessor::with_builtin(
            self.user_lexicon_store.entries().to_vec(),
            self.blacklist_store.entries().to_vec(),
            self.config_store.get().lexicon.clone(),
        ));
        self.pipeline.update_post_processor(processor);
    }

    fn refresh_cache_view(&mut self) {
        let store =
            AudioCacheStore::from_config(&self.store_dirs, &self.config_store.get().cache);
        self.cache_usage = store.usage();
        self.cache_entries = store.list_entries();
    }

    fn reload_audit_view(&mut self) {
        if let Ok(store) = AuditHistoryStore::open(
            self.store_dirs.audit_history_path(),
            self.config_store.get().history.max_entries,
        ) {
            self.audit_records = store.records().to_vec();
        }
    }

    fn spawn_file_picker(&self, ctx: &egui::Context, target: PickTarget, kind: FilePickKind) {
        let tx = self.event_tx.clone();
        let ctx_bg = ctx.clone();
        let _ = thread::Builder::new()
            .name("lexvox-file-picker".into())
            .spawn(move || {
                let result = platform::pick_path_blocking(kind);
                let _ = tx.send(Event::PathPicked { target, result });
                ctx_bg.request_repaint_of(egui::ViewportId::ROOT);
            });
    }

    /// 经 V0 `ModelSlot::switch_detailed` 发起校验→加载→1 秒静音冒烟→原子切换→释放旧模型（失败回滚并保留真实原因）。
    fn request_model_switch(
        &mut self,
        ctx: &egui::Context,
        pkg: Package,
        builtin: bool,
    ) -> Result<(), String> {
        if let Err(reason) = can_switch_model_in_phase(self.snapshot.phase, self.model_loading) {
            let err = reason.to_owned();
            if self.is_live_recording() {
                self.message = err.clone();
            }
            return Err(err);
        }

        self.model_loading = true;
        self.message.clear();
        self.pipeline
            .set_model_loading_status(true, self.model_error_detail.clone());
        let threads = effective_threads(self.config_store.get().engine.threads);
        let auto_paragraph = self.config_store.get().models.auto_paragraph;
        let id = pkg.id.clone();
        let label = format!("{} ({})", pkg.display_name, pkg.default_lang);
        let load_started = Instant::now();
        let tx = self.event_tx.clone();
        let ctx_bg = ctx.clone();

        self.diag_logger.log(
            LogLevel::Info,
            "models",
            &format!("发起模型切换 id={id} builtin={builtin} threads={threads} para={auto_paragraph}"),
        );

        match self.model_slot.switch_detailed(
            &pkg,
            move |p| {
                let mut files = ModelFiles::from_paths(&p.files).map_err(|e| e.to_string())?;
                if !auto_paragraph {
                    files.para = None;
                }
                let loaded = TinyAsrEngine::new()
                    .load(
                        &files,
                        &LoadOptions {
                            threads: Some(threads),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let arc: Arc<dyn AsrModel> = Arc::from(loaded);
                Ok(arc)
            },
            |model, lang, silence| {
                let mut session = model
                    .create_session(lang, Default::default())
                    .map_err(|e| format!("创建语种 {lang} 会话失败：{e}"))?;
                let _ = session.push(silence);
                let _ = session.finish();
                Ok(())
            },
        ) {
            Ok(handle) => {
                thread::Builder::new()
                    .name("model-load-wait".into())
                    .spawn(move || {
                        let ev = match handle.join() {
                            Ok(Ok(())) => Event::ModelLoaded {
                                id,
                                label,
                                builtin,
                                load_ms: load_started.elapsed().as_millis() as u64,
                            },
                            Ok(Err((reason, detail))) => {
                                let (code, _msg) = reason.description();
                                Event::ModelLoadFailed {
                                    id,
                                    builtin,
                                    detail: format!(
                                        "模型 {label}（{}）切换失败（{code}）：{detail}",
                                        if builtin { "内置" } else { "用户目录" }
                                    ),
                                }
                            }
                            Err(_) => Event::ModelLoadFailed {
                                id,
                                builtin,
                                detail: format!("模型 {label} 加载线程异常退出，已保留原模型。"),
                            },
                        };
                        let _ = tx.send(ev);
                        ctx_bg.request_repaint_of(egui::ViewportId::ROOT);
                    })
                    .ok();
                Ok(())
            }
            Err((reason, detail)) => {
                self.model_loading = false;
                let (code, _msg) = reason.description();
                let err = format!("无法启动模型加载（{code}）：{detail}");
                self.message = err.clone();
                self.model_error_detail = Some(err.clone());
                self.pipeline
                    .set_model_loading_status(false, Some(err.clone()));
                Err(err)
            }
        }
    }

    fn reload_active_model_if_idle(&mut self, ctx: &egui::Context) {
        if self.is_live_recording() || self.model_loading {
            return;
        }
        let Some(active_id) = self.active_model_id.clone() else {
            return;
        };
        let want_builtin = self.active_model_builtin;
        let found = self.rows.iter().find_map(|r| match &r.status {
            Status::Ready(pkg)
                if pkg.id == active_id && want_builtin.is_none_or(|b| b == r.builtin) =>
            {
                Some((pkg.clone(), r.builtin))
            }
            _ => None,
        });
        if let Some((pkg, builtin)) = found {
            let _ = self.request_model_switch(ctx, pkg, builtin);
        }
    }

    fn summarize_rejected_models(&self) -> Option<String> {
        let mut parts = Vec::new();
        for row in &self.rows {
            if let Status::Rejected(reason) = &row.status {
                let (code, msg) = reason.description();
                let src = if row.builtin { "内置模型" } else { "用户模型" };
                let detail = row.detail.as_deref().unwrap_or(msg);
                parts.push(format!("{src}({code}): {detail}"));
            }
        }
        if !parts.is_empty() {
            Some(parts.join("；"))
        } else if !self.dirs.builtin.exists() {
            Some(format!(
                "内置模型目录缺失：{}（安装包不完整，请重新覆盖安装 LexVox.app）",
                redact_user_paths(&self.dirs.builtin.display().to_string())
            ))
        } else {
            None
        }
    }

    fn maybe_autoload_model(&mut self, ctx: &egui::Context) {
        if self.model_loading || self.model_slot.current().is_some() {
            return;
        }
        let wanted_id = self.config_store.get().models.active_model_id.clone();
        let wanted_builtin = self.config_store.get().models.active_model_builtin;
        let failed = &self.failed_autoload_keys;

        let chosen: Option<(Package, bool)> = wanted_id
            .as_deref()
            .and_then(|id| {
                self.rows.iter().find_map(|row| match &row.status {
                    Status::Ready(pkg)
                        if pkg.id == id
                            && wanted_builtin.is_none_or(|b| b == row.builtin)
                            && !failed.contains(&(pkg.id.clone(), row.builtin)) =>
                    {
                        Some((pkg.clone(), row.builtin))
                    }
                    _ => None,
                })
            })
            // 优先回退内置或同 ID 的 tinyasr-zh（用户包加载失败时自动回退内置，不死循环）
            .or_else(|| {
                self.rows.iter().find_map(|row| match &row.status {
                    Status::Ready(pkg)
                        if pkg.id == "tinyasr-zh"
                            && !failed.contains(&(pkg.id.clone(), row.builtin)) =>
                    {
                        Some((pkg.clone(), row.builtin))
                    }
                    _ => None,
                })
            })
            .or_else(|| {
                self.rows.iter().find_map(|row| match &row.status {
                    Status::Ready(pkg) if !failed.contains(&(pkg.id.clone(), row.builtin)) => {
                        Some((pkg.clone(), row.builtin))
                    }
                    _ => None,
                })
            });

        let Some((pkg, builtin)) = chosen else {
            let still_waiting = self.rows.iter().any(|r| r.status == Status::Waiting);
            if !self.scanning && !still_waiting {
                let real_detail = self
                    .model_error_detail
                    .clone()
                    .or_else(|| self.summarize_rejected_models());
                self.model_error_detail = real_detail.clone();
                self.pipeline.set_model_loading_status(false, real_detail);
                if self.launch.auto_trigger && !self.auto_triggered {
                    self.auto_triggered = true;
                    self.pipeline.simulator().tap();
                }
            }
            return;
        };

        let _ = self.request_model_switch(ctx, pkg, builtin);
    }

    fn cycle_voice_state(&mut self) {
        if self.snapshot.phase != PipelinePhase::Idle {
            return;
        }
        let current = self.demo_state.unwrap_or(self.voice_state);
        let idx = VoiceState::ALL
            .iter()
            .position(|&s| s == current)
            .unwrap_or(0);
        let next = VoiceState::ALL[(idx + 1) % VoiceState::ALL.len()];
        self.demo_state = if next == VoiceState::Idle {
            None
        } else {
            Some(next)
        };
        self.voice_state = next;
    }

    fn effective_voice_state(&self) -> VoiceState {
        if self.snapshot.phase != PipelinePhase::Idle {
            VoiceState::from(self.snapshot.phase)
        } else {
            self.demo_state.unwrap_or(VoiceState::Idle)
        }
    }

    fn handle_setting_actions(&mut self, ctx: &egui::Context, actions: Vec<SettingAction>) {
        for action in actions {
            match action {
                SettingAction::SetLaunchAtLogin(enabled) => match platform::set_launch_at_login(enabled)
                {
                    Ok(()) => {
                        let actual = platform::is_launch_at_login_enabled();
                        self.config_store.get_mut().general.launch_at_login = actual;
                        self.save_config();
                        self.ui_state.general_feedback = Some((
                            true,
                            if actual {
                                "已注册开机启动登录项并回读确认。".into()
                            } else {
                                "已注销开机启动登录项并回读确认。".into()
                            },
                        ));
                    }
                    Err(err) => {
                        let actual = platform::is_launch_at_login_enabled();
                        self.config_store.get_mut().general.launch_at_login = actual;
                        self.ui_state.general_feedback = Some((false, err));
                    }
                },
                SettingAction::RefreshPermissions => {
                    self.refresh_permissions_and_rebind(ctx, true);
                    self.ui_state.general_feedback = Some((
                        true,
                        format!(
                            "已刷新权限并重连热键：麦克风={}，输入监控={}，辅助功能={}。",
                            self.mic_permission.label(),
                            if self.input_monitoring_trusted {
                                "已授权"
                            } else {
                                "未授权"
                            },
                            if self.accessibility_permission.is_granted() {
                                "已授权"
                            } else {
                                "未授权"
                            }
                        ),
                    ));
                }
                SettingAction::RequestMicrophonePermission => {
                    self.mic_permission = check_microphone_permission();
                    if self.mic_permission == MicPermissionStatus::NotDetermined {
                        self.spawn_mic_permission_request(ctx);
                        self.ui_state.general_feedback = Some((
                            true,
                            "已向 macOS 发起官方麦克风授权请求，请在系统弹窗中点击允许。".into(),
                        ));
                    } else if self.mic_permission != MicPermissionStatus::Authorized {
                        let _ = platform::open_system_settings(SystemSettingsPane::Microphone);
                        self.ui_state.general_feedback = Some((
                            false,
                            "系统已记录麦克风拒绝/限制态，不会重复弹窗；已为您打开系统设置「麦克风」页，请手动开启后返回。".into(),
                        ));
                    }
                }
                SettingAction::RequestInputMonitoringPermission => {
                    self.diag_logger.log(
                        LogLevel::Info,
                        "perm",
                        "手动触发输入监控授权请求（CGRequestListenEventAccess）",
                    );
                    let granted = request_input_monitoring_permission();
                    self.input_monitoring_trusted = granted || platform_input_monitoring_trusted();
                    if self.input_monitoring_trusted {
                        self.refresh_permissions_and_rebind(ctx, true);
                        self.ui_state.general_feedback =
                            Some((true, "输入监控已授权并已重新连接全局热键监听。".into()));
                    } else {
                        let _ = platform::open_system_settings(SystemSettingsPane::InputMonitoring);
                        self.ui_state.general_feedback = Some((
                            false,
                            "已触发系统输入监控授权并打开设置页：请勾选 LexVox（若已有旧条目请先点「−」移除再重新勾选，然后重启 LexVox）。".into(),
                        ));
                    }
                    self.update_tray_status();
                }
                SettingAction::RequestAccessibilityPermission => {
                    self.diag_logger.log(
                        LogLevel::Info,
                        "perm",
                        "手动触发辅助功能授权请求（AXIsProcessTrustedWithOptions Prompt=true）",
                    );
                    let _ = request_accessibility_permission();
                    self.accessibility_permission = self.injector.check_permission();
                    if self.accessibility_permission.is_granted() {
                        self.refresh_permissions_and_rebind(ctx, true);
                        self.ui_state.general_feedback =
                            Some((true, "辅助功能已授权，可直接键入上屏。".into()));
                    } else {
                        let _ = platform::open_system_settings(SystemSettingsPane::Accessibility);
                        self.ui_state.general_feedback = Some((
                            false,
                            "已触发系统辅助功能提示并打开设置页：请勾选 LexVox（升级重打包后若失效请先点「−」移除旧条目再重新勾选）。".into(),
                        ));
                    }
                    self.update_tray_status();
                }
                SettingAction::OpenSystemSettings(pane) => {
                    if let Err(err) = platform::open_system_settings(pane) {
                        self.ui_state.general_feedback = Some((false, err));
                    }
                }
                SettingAction::StartKeyboardProbe => {
                    let target = to_hotkey_key(self.config_store.get().listen.primary_key);
                    let fallback = to_hotkey_key(self.config_store.get().listen.fallback_key);
                    self.pipeline.start_keyboard_probe(target, fallback, 5000);
                }
                SettingAction::CancelKeyboardProbe => {
                    self.pipeline.cancel_keyboard_probe();
                }
                SettingAction::SwitchToFallbackKey => {
                    let fb = self.config_store.get().listen.fallback_key;
                    let old_primary = self.config_store.get().listen.primary_key;
                    self.config_store.get_mut().listen.primary_key = fb;
                    if old_primary != fb {
                        self.config_store.get_mut().listen.fallback_key = old_primary;
                    }
                    self.config_store.get_mut().listen.keyboard_tested = true;
                    self.save_config();
                    self.pipeline.cancel_keyboard_probe();
                    self.pipeline.update_trigger_keys(
                        to_hotkey_key(self.config_store.get().listen.primary_key),
                        to_hotkey_key(self.config_store.get().listen.fallback_key),
                    );
                }
                SettingAction::SwitchPrimaryTo(new_primary) => {
                    let old_primary = self.config_store.get().listen.primary_key;
                    self.config_store.get_mut().listen.primary_key = new_primary;
                    if self.config_store.get().listen.fallback_key == new_primary
                        && old_primary != new_primary
                    {
                        self.config_store.get_mut().listen.fallback_key = old_primary;
                    }
                    self.config_store.get_mut().listen.keyboard_tested = true;
                    self.save_config();
                    self.pipeline.cancel_keyboard_probe();
                    self.pipeline.update_trigger_keys(
                        to_hotkey_key(self.config_store.get().listen.primary_key),
                        to_hotkey_key(self.config_store.get().listen.fallback_key),
                    );
                    self.ui_state.diag_feedback = Some((
                        true,
                        format!("已将主触发键切换为 {} 并重新绑定监听。", new_primary.label()),
                    ));
                }
                SettingAction::SaveTriggerKeys => {
                    self.save_config();
                    self.pipeline.update_trigger_keys(
                        to_hotkey_key(self.config_store.get().listen.primary_key),
                        to_hotkey_key(self.config_store.get().listen.fallback_key),
                    );
                }
                SettingAction::SaveTriggerConfig => {
                    self.save_config();
                    let tcfg = build_trigger_config(self.config_store.get());
                    self.pipeline.update_trigger_config(tcfg);
                }
                SettingAction::RefreshInputDevices => {
                    self.mic_permission = check_microphone_permission();
                    self.last_mic_stream_error = None;
                    if matches!(
                        self.mic_permission,
                        MicPermissionStatus::Authorized | MicPermissionStatus::Unknown
                    ) {
                        self.spawn_input_device_enum(ctx);
                    }
                }
                SettingAction::SaveMicDevice => {
                    self.save_config();
                    self.last_mic_stream_error = None;
                    let was_monitoring = self.mic_monitor.is_some();
                    self.stop_mic_monitor();
                    let chosen = self.config_store.get().listen.mic_device.clone();
                    *self
                        .preferred_mic
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = chosen.clone();
                    if self.launch.audio_file.is_none() {
                        let name = chosen
                            .clone()
                            .unwrap_or_else(|| CpalMicSource::system_default().device_name());
                        self.audio_status_text =
                            format!("{name} · 权限：{}", self.mic_permission.label());
                    }
                    if was_monitoring {
                        match MicLevelMonitor::start(chosen) {
                            Ok(mon) => {
                                self.mic_monitor_snapshot = mon.snapshot();
                                self.mic_monitor = Some(mon);
                            }
                            Err(err) => {
                                self.last_mic_stream_error = Some(err.to_string());
                                self.mic_monitor_snapshot.last_error = Some(err.to_string());
                            }
                        }
                    }
                }
                SettingAction::ToggleMicMonitor => {
                    if self.mic_monitor.is_some() {
                        self.stop_mic_monitor();
                    } else if !self.is_live_recording() {
                        self.mic_permission = check_microphone_permission();
                        self.last_mic_stream_error = None;
                        if self.mic_permission == MicPermissionStatus::NotDetermined {
                            self.spawn_mic_permission_request(ctx);
                            self.mic_monitor_snapshot.last_error = Some(
                                "尚未授予麦克风权限，已发起系统授权请求，允许后请再次点击开始测音。"
                                    .to_owned(),
                            );
                        } else {
                            let chosen = self.config_store.get().listen.mic_device.clone();
                            match MicLevelMonitor::start(chosen) {
                                Ok(mon) => {
                                    self.mic_monitor_snapshot = mon.snapshot();
                                    self.mic_monitor = Some(mon);
                                    self.diag_logger.log(
                                        LogLevel::Info,
                                        "audio",
                                        &format!(
                                            "启动设置页麦克风实时测音设备：{}",
                                            self.mic_monitor_snapshot.device_name
                                        ),
                                    );
                                }
                                Err(err) => {
                                    let msg = err.to_string();
                                    self.last_mic_stream_error = Some(msg.clone());
                                    self.mic_monitor_snapshot.running = false;
                                    self.mic_monitor_snapshot.last_error = Some(msg.clone());
                                    self.diag_logger.log(
                                        LogLevel::Warn,
                                        "audio",
                                        &format!("麦克风实时测音启动失败：{msg}"),
                                    );
                                }
                            }
                        }
                    }
                }
                SettingAction::SaveChimeAndFloating => {
                    self.save_config();
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
                SettingAction::SimulateTriggerTap => {
                    self.demo_state = None;
                    self.pipeline.simulator().tap();
                }
                SettingAction::ClearPendingQueue => {
                    self.pipeline.clear_pending_queue();
                }
                SettingAction::OpenModelFolder => {
                    self.message = self
                        .dirs
                        .ensure_user()
                        .and_then(|_| platform::open_folder(&self.dirs.user))
                        .err()
                        .map(|e| format!("打开模型文件夹失败，请手动访问路径。{e}"))
                        .unwrap_or_default();
                }
                SettingAction::RescanModels => match self.rescan.try_send(()) {
                    Ok(()) => {
                        self.scanning = true;
                        self.failed_autoload_keys.clear();
                    }
                    Err(_) => self.message = "无法启动扫描，请重启应用。".into(),
                },
                SettingAction::ActivateModel { pkg, builtin } => {
                    let _ = self.request_model_switch(ctx, pkg, builtin);
                }
                SettingAction::SaveDefaultLang => {
                    self.save_config();
                    let pcfg = build_pipeline_config(self.config_store.get());
                    self.pipeline.update_pipeline_config(pcfg);
                    // 若已发现支持目标语种的 Ready 模型且与当前模型不同，自动切换至对应语种模型
                    let target_lang = self.config_store.get().models.default_lang.clone();
                    let current_supports = self
                        .model_slot
                        .current()
                        .is_some_and(|a| a.model.languages().iter().any(|l| l == &target_lang));
                    if !current_supports && !self.is_live_recording() {
                        let matching = self.rows.iter().find_map(|r| match &r.status {
                            Status::Ready(pkg)
                                if pkg.languages.iter().any(|l| l == &target_lang)
                                    || pkg.default_lang == target_lang =>
                            {
                                Some((pkg.clone(), r.builtin))
                            }
                            _ => None,
                        });
                        if let Some((pkg, builtin)) = matching {
                            let _ = self.request_model_switch(ctx, pkg, builtin);
                        } else {
                            self.message = format!(
                                "已保存默认语种「{target_lang}」，但当前本机尚未放入支持该语种的 TinyASR 模型包；请点击「打开模型文件夹」放入对应模型包。"
                            );
                        }
                    }
                }
                SettingAction::SaveAutoParagraph => {
                    self.save_config();
                    self.reload_active_model_if_idle(ctx);
                }
                SettingAction::SaveBiasStrength | SettingAction::SaveLexiconConfig => {
                    self.save_config();
                    self.rebuild_and_push_post_processor();
                }
                SettingAction::UpsertUserTerm { id, entry } => {
                    let res = match id {
                        Some(existing_id) => self.user_lexicon_store.update(&existing_id, entry),
                        None => self.user_lexicon_store.upsert(entry),
                    };
                    match res {
                        Ok(saved) => {
                            self.rebuild_and_push_post_processor();
                            self.ui_state.lexicon_feedback = Some((
                                true,
                                format!("已保存词条「{}」，下一句识别立即生效。", saved.term),
                            ));
                        }
                        Err(err) => {
                            self.ui_state.lexicon_feedback = Some((false, err.to_string()));
                        }
                    }
                }
                SettingAction::ToggleUserTerm { id, enabled } => {
                    if let Err(err) = self.user_lexicon_store.set_enabled(&id, enabled) {
                        self.ui_state.lexicon_feedback = Some((false, err.to_string()));
                    } else {
                        self.rebuild_and_push_post_processor();
                    }
                }
                SettingAction::SetUserTermWeight { id, weight } => {
                    if let Err(err) = self.user_lexicon_store.set_weight(&id, weight) {
                        self.ui_state.lexicon_feedback = Some((false, err.to_string()));
                    } else {
                        self.rebuild_and_push_post_processor();
                    }
                }
                SettingAction::RemoveUserTerm(id) => {
                    if let Err(err) = self.user_lexicon_store.remove(&id) {
                        self.ui_state.lexicon_feedback = Some((false, err.to_string()));
                    } else {
                        self.rebuild_and_push_post_processor();
                        self.ui_state.lexicon_feedback =
                            Some((true, "已删除词条，下一句识别生效。".into()));
                    }
                }
                SettingAction::AddBlacklist {
                    source,
                    target,
                    reason,
                } => match self.blacklist_store.add(source, target, reason) {
                    Ok(()) => {
                        self.rebuild_and_push_post_processor();
                        self.ui_state.lexicon_feedback =
                            Some((true, "已加入纠错黑名单，下一句立即生效。".into()));
                    }
                    Err(err) => {
                        self.ui_state.lexicon_feedback = Some((false, err.to_string()));
                    }
                },
                SettingAction::RemoveBlacklist { source, target } => {
                    match self.blacklist_store.remove(&source, target.as_deref()) {
                        Ok(_) => {
                            self.rebuild_and_push_post_processor();
                        }
                        Err(err) => {
                            self.ui_state.lexicon_feedback = Some((false, err.to_string()));
                        }
                    }
                }
                SettingAction::PickLexiconImportPath => {
                    self.spawn_file_picker(
                        ctx,
                        PickTarget::LexiconPath,
                        FilePickKind::OpenFile {
                            title: "选择要导入的词表文件（JSON 或 TXT）".into(),
                        },
                    );
                }
                SettingAction::PickLexiconExportPath => {
                    let default_name = if self.ui_state.import_format_json {
                        "lexvox-lexicon.json"
                    } else {
                        "lexvox-lexicon.txt"
                    };
                    self.spawn_file_picker(
                        ctx,
                        PickTarget::LexiconPath,
                        FilePickKind::SaveFile {
                            title: "选择词表导出保存路径".into(),
                            default_name: default_name.into(),
                        },
                    );
                }
                SettingAction::ImportLexicon {
                    path,
                    is_json,
                    mode,
                } => match fs::read_to_string(&path) {
                    Ok(content) => {
                        let res = if is_json {
                            self.user_lexicon_store.import_json(&content, mode)
                        } else {
                            self.user_lexicon_store.import_txt(&content, mode)
                        };
                        match res {
                            Ok(rep) => {
                                self.rebuild_and_push_post_processor();
                                self.ui_state.lexicon_feedback = Some((
                                    true,
                                    format!(
                                        "导入完成：新增 {} 条、更新 {} 条（下一句识别生效）。",
                                        rep.added, rep.updated
                                    ),
                                ));
                            }
                            Err(err) => {
                                self.ui_state.lexicon_feedback =
                                    Some((false, format!("导入失败：{err}")));
                            }
                        }
                    }
                    Err(err) => {
                        self.ui_state.lexicon_feedback = Some((
                            false,
                            format!("无法读取导入文件 {}：{err}", path.display()),
                        ));
                    }
                },
                SettingAction::ExportLexicon { path, is_json } => {
                    let content_res = if is_json {
                        self.user_lexicon_store.export_json()
                    } else {
                        Ok(self.user_lexicon_store.export_txt())
                    };
                    match content_res {
                        Ok(content) => {
                            if let Some(parent) = path.parent()
                                && !parent.as_os_str().is_empty()
                            {
                                let _ = fs::create_dir_all(parent);
                            }
                            match fs::write(&path, content) {
                                Ok(()) => {
                                    self.ui_state.lexicon_feedback = Some((
                                        true,
                                        format!("已导出至 {}", path.display()),
                                    ));
                                }
                                Err(err) => {
                                    self.ui_state.lexicon_feedback = Some((
                                        false,
                                        format!("导出文件写入失败：{err}"),
                                    ));
                                }
                            }
                        }
                        Err(err) => {
                            self.ui_state.lexicon_feedback = Some((false, err.to_string()));
                        }
                    }
                }
                SettingAction::SaveInjectionConfig => {
                    self.save_config();
                    self.pipeline
                        .update_injection_config(self.config_store.get().injection.clone());
                }
                SettingAction::SaveDurationConfig => {
                    self.save_config();
                    let pcfg = build_pipeline_config(self.config_store.get());
                    self.pipeline.update_pipeline_config(pcfg);
                }
                SettingAction::SaveCacheConfig => {
                    self.save_config();
                    let ccfg = self.config_store.get().cache.clone();
                    self.pipeline.update_cache_config(ccfg.clone());
                    let store = AudioCacheStore::from_config(&self.store_dirs, &ccfg);
                    let _ = store.enforce_retention(&ccfg, SystemTime::now());
                    self.refresh_cache_view();
                }
                SettingAction::ApplyCacheDir(path) => match validate_writable_dir(&path) {
                    Ok(()) => {
                        self.config_store.get_mut().cache.custom_dir = Some(path.clone());
                        self.save_config();
                        let ccfg = self.config_store.get().cache.clone();
                        self.pipeline.update_cache_config(ccfg);
                        self.refresh_cache_view();
                        self.ui_state.cache_feedback = Some((
                            true,
                            format!(
                                "已应用新缓存目录并通过可写校验：{}（旧目录文件未自动迁移）。",
                                path.display()
                            ),
                        ));
                    }
                    Err(err) => {
                        self.ui_state.cache_feedback =
                            Some((false, format!("缓存目录不可写或无效：{err}")));
                    }
                },
                SettingAction::PickCacheDir => {
                    self.spawn_file_picker(
                        ctx,
                        PickTarget::CacheDir,
                        FilePickKind::Directory {
                            title: "选择录音缓存存放目录".into(),
                        },
                    );
                }
                SettingAction::OpenCacheDir => {
                    let dir = resolve_cache_dir(&self.store_dirs, &self.config_store.get().cache);
                    if let Err(err) = validate_writable_dir(&dir)
                        .map_err(|e| io::Error::other(e.to_string()))
                        .and_then(|_| platform::open_folder(&dir))
                    {
                        self.ui_state.cache_feedback =
                            Some((false, format!("打开缓存目录失败：{err}")));
                    }
                }
                SettingAction::RunCacheCleanup => {
                    let ccfg = self.config_store.get().cache.clone();
                    let store = AudioCacheStore::from_config(&self.store_dirs, &ccfg);
                    match store.enforce_retention(&ccfg, SystemTime::now()) {
                        Ok(rep) => {
                            self.refresh_cache_view();
                            self.ui_state.cache_feedback = Some((
                                true,
                                format!(
                                    "规则清理完成：共清理 {} 个文件（释放 {}）。",
                                    rep.total_removed(),
                                    format_bytes(rep.freed_bytes)
                                ),
                            ));
                        }
                        Err(err) => {
                            self.ui_state.cache_feedback = Some((false, err.to_string()));
                        }
                    }
                }
                SettingAction::DeleteCacheEntry(file_name) => {
                    let store = AudioCacheStore::from_config(
                        &self.store_dirs,
                        &self.config_store.get().cache,
                    );
                    match store.delete_entry(&file_name) {
                        Ok(_) => {
                            self.refresh_cache_view();
                        }
                        Err(err) => {
                            self.ui_state.cache_feedback = Some((false, err.to_string()));
                        }
                    }
                }
                SettingAction::ClearAllCache => {
                    let store = AudioCacheStore::from_config(
                        &self.store_dirs,
                        &self.config_store.get().cache,
                    );
                    match store.clear_all() {
                        Ok(rep) => {
                            self.refresh_cache_view();
                            self.ui_state.cache_feedback = Some((
                                true,
                                format!(
                                    "已清空全部 {} 条缓存录音（释放 {}），文字历史保持不变。",
                                    rep.total_removed(),
                                    format_bytes(rep.freed_bytes)
                                ),
                            ));
                        }
                        Err(err) => {
                            self.ui_state.cache_feedback = Some((false, err.to_string()));
                        }
                    }
                }
                SettingAction::SaveHistoryConfig => {
                    self.save_config();
                    let hcfg = &self.config_store.get().history;
                    self.pipeline
                        .update_history_config(hcfg.enabled, hcfg.max_entries);
                    self.reload_audit_view();
                }
                SettingAction::ReloadAuditHistory => {
                    self.reload_audit_view();
                }
                SettingAction::DeleteAuditRecord(id) => {
                    self.pipeline.delete_audit_record(id);
                    self.audit_records.retain(|r| r.id != id);
                }
                SettingAction::ClearAllHistory => {
                    self.pipeline.clear_audit_history();
                    self.audit_records.clear();
                    self.ui_state.expanded_audit_id = None;
                }
                SettingAction::SaveEngineLowCpu => {
                    self.save_config();
                    let pcfg = build_pipeline_config(self.config_store.get());
                    self.pipeline.update_pipeline_config(pcfg);
                    self.diag_logger.log(
                        LogLevel::Info,
                        "engine",
                        &format!(
                            "切换低功耗模式 low_cpu={}",
                            self.config_store.get().engine.low_cpu
                        ),
                    );
                }
                SettingAction::SaveEngineThreads => {
                    self.save_config();
                    self.reload_active_model_if_idle(ctx);
                }
                SettingAction::SaveLogLevel => {
                    self.save_config();
                    let level = self.config_store.get().advanced.log_level;
                    self.diag_logger.set_level(level);
                    self.diag_logger.log(
                        LogLevel::Info,
                        "diag",
                        &format!("诊断日志级别切换为 {}", level.label()),
                    );
                }
                SettingAction::PickDiagExportPath => {
                    self.spawn_file_picker(
                        ctx,
                        PickTarget::DiagExport,
                        FilePickKind::SaveFile {
                            title: "选择脱敏诊断日志保存路径".into(),
                            default_name: "lexvox-diagnostic-export.txt".into(),
                        },
                    );
                }
                SettingAction::ExportDiagnosticLog(dest) => {
                    let header = self.format_diagnostic_summary();
                    match self.diag_logger.export_redacted(&dest, &header) {
                        Ok(lines) => {
                            self.ui_state.diag_feedback = Some((
                                true,
                                format!(
                                    "已导出脱敏诊断日志至 {}（含 {lines} 条运行日志，无录音/转写内容）。",
                                    dest.display()
                                ),
                            ));
                        }
                        Err(err) => {
                            self.ui_state.diag_feedback =
                                Some((false, format!("导出诊断日志失败：{err}")));
                        }
                    }
                }
                SettingAction::RunSyntheticFnSelfTest {
                    dispatch_to_pipeline,
                } => {
                    if dispatch_to_pipeline {
                        self.stop_mic_monitor();
                    }
                    self.diag_logger.log(
                        LogLevel::Info,
                        "diag",
                        &format!("触发应用内合成 Fn 自测 dispatch_to_pipeline={dispatch_to_pipeline}"),
                    );
                    self.pipeline
                        .run_synthetic_fn_self_test(dispatch_to_pipeline);
                    self.ui_state.diag_feedback = Some((
                        true,
                        if dispatch_to_pipeline {
                            "已合成 Fn FlagsChanged 并注入真实状态机通道（请观察上方自测结果与悬浮窗状态）。"
                                .into()
                        } else {
                            "已发起合成 Fn 解码器与系统 CGEventTap 回环自测，结果将实时更新。".into()
                        },
                    ));
                }
                SettingAction::CopyDiagnosticSummary => {
                    let summary = self.format_diagnostic_summary();
                    ctx.copy_text(summary);
                    self.ui_state.diag_feedback = Some((
                        true,
                        "已复制脱敏诊断文本到剪贴板（不含任何录音或转写内容）。".into(),
                    ));
                }
                SettingAction::CopyTccResetCommand => {
                    ctx.copy_text(
                        "tccutil reset ListenEvent com.lexvox.app && tccutil reset Accessibility com.lexvox.app"
                            .to_owned(),
                    );
                    self.ui_state.diag_feedback = Some((
                        true,
                        "已复制 TCC 清理命令（仅清理 com.lexvox.app 旧签名绑定，不影响其他应用）；在终端执行后重开 LexVox 并重新勾选输入监控与辅助功能即可。"
                            .into(),
                    ));
                }
                SettingAction::OpenLogsFolder => {
                    let logs_dir = self.store_dirs.logs_dir();
                    let _ = fs::create_dir_all(&logs_dir);
                    if let Err(err) = platform::open_folder(&logs_dir) {
                        self.ui_state.diag_feedback =
                            Some((false, format!("无法打开日志目录：{err}")));
                    }
                }
                SettingAction::SaveHookConfig => {
                    self.save_config();
                    let adv = &self.config_store.get().advanced;
                    self.pipeline
                        .update_transcription_hook(adv.hook_enabled, adv.hook_path.clone());
                }
                SettingAction::PickHookPath => {
                    self.spawn_file_picker(
                        ctx,
                        PickTarget::HookScript,
                        FilePickKind::OpenFile {
                            title: "选择本地转写处理脚本（transcription hook）".into(),
                        },
                    );
                }
                SettingAction::DismissActiveNotice => {
                    let archived = self
                        .snapshot
                        .error_message
                        .clone()
                        .or_else(|| self.snapshot.last_injection_error.clone())
                        .or_else(|| self.model_error_detail.clone());
                    if let Some(err_text) = archived {
                        self.dismissed_errors.push(format!("[{}] {err_text}", now_unix_ms()));
                        if self.dismissed_errors.len() > 20 {
                            let drain = self.dismissed_errors.len() - 20;
                            self.dismissed_errors.drain(..drain);
                        }
                    }
                    self.warning_dismissed = true;
                    self.done_auto_collapse_at = None;
                    if self.voice_state == VoiceState::Error || self.voice_state == VoiceState::Done {
                        self.voice_state = VoiceState::Idle;
                        self.demo_state = None;
                        self.pipeline.dismiss_error();
                    }
                }
            }
        }
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.settings_open = false;
            return;
        }
        let prev_state = self.voice_state;
        let prev_anim = self.anim;
        let elapsed_secs = self.started_at.elapsed().as_secs_f64();
        let live_active = self.is_live_recording();
        let active_id = self.active_model_id.as_deref();
        let probe_verdict = self.snapshot.probe_verdict.as_ref();
        let mic_health = self.current_mic_health();
        let live_audio_level = self.snapshot.audio_level;
        let perm_warning = self.floating_permission_warning();
        let active_notice = if self.voice_state == VoiceState::Error {
            let err_body = self
                .snapshot
                .error_message
                .clone()
                .or_else(|| self.snapshot.last_injection_error.clone())
                .or_else(|| self.model_error_detail.clone())
                .unwrap_or_else(|| "识别或上屏发生错误，请查看诊断信息。".to_owned());
            let pane = if err_body.contains("麦克风") {
                Some(SystemSettingsPane::Microphone)
            } else if err_body.contains("辅助功能") {
                Some(SystemSettingsPane::Accessibility)
            } else if err_body.contains("输入监控") {
                Some(SystemSettingsPane::InputMonitoring)
            } else {
                None
            };
            Some(("出错".to_owned(), err_body, true, pane))
        } else if !self.warning_dismissed
            && let Some(warn) = perm_warning
        {
            Some((warn.badge, warn.message, false, Some(warn.target_pane)))
        } else {
            None
        };

        let actions = settings::show(
            ctx,
            &mut SettingsModel {
                tab: &mut self.tab,
                config: self.config_store.get_mut(),
                ui_state: &mut self.ui_state,
                store_dirs: &self.store_dirs,
                dirs: &self.dirs,
                rows: &self.rows,
                scanning: self.scanning,
                model_loading: self.model_loading,
                message: &self.message,
                config_recovery_notice: &self.config_recovery_notice,
                textures: &self.textures,
                voice_state: &mut self.voice_state,
                anim: &mut self.anim,
                elapsed_secs,
                active_model_id: active_id,
                active_model_label: &self.active_model_label,
                active_model_builtin: self.active_model_builtin,
                hotkey_status_text: &self.hotkey_status_text,
                hotkey_diagnostics: &self.snapshot.hotkey_diagnostics,
                last_sm_transition: &self.snapshot.last_sm_transition,
                last_self_test: self.snapshot.last_self_test.as_ref(),
                captured_target_summary: &self.snapshot.captured_target_summary,
                streaming_revision_count: self.snapshot.streaming_revision_count,
                streaming_retyped_chars: self.snapshot.streaming_retyped_chars,
                hotkey_to_listening_ms: self.snapshot.hotkey_to_listening_ms,
                caret_anchor_summary: &self.caret_anchor_summary,
                stream_guard_notice: self.snapshot.stream_guard_notice.as_deref(),
                dismissed_errors: &self.dismissed_errors,
                active_notice,
                audio_status_text: &self.audio_status_text,
                mic_permission: self.mic_permission,
                input_monitoring_trusted: self.input_monitoring_trusted,
                accessibility_permission: &self.accessibility_permission,
                mic_health: &mic_health,
                mic_monitor_snapshot: &self.mic_monitor_snapshot,
                live_audio_level,
                bundle_id: APP_BUNDLE_ID,
                app_cdhash: &self.app_cdhash,
                multi_copy_warning: self.multi_copy_warning.as_deref(),
                exe_path: &self.exe_path_display,
                input_devices: &self.input_devices,
                pending_queue_len: self.snapshot.pending_queue_len,
                live_pipeline_active: live_active,
                probe_active: self.snapshot.probe_active,
                probe_remaining_ms: self.snapshot.probe_remaining_ms,
                probe_verdict,
                lexicon_stats: &self.lexicon_stats,
                all_sectors: &self.all_sectors,
                user_entries: self.user_lexicon_store.entries(),
                blacklist: self.blacklist_store.entries(),
                cache_usage: self.cache_usage,
                cache_entries: &self.cache_entries,
                audit_records: &self.audit_records,
            },
        );
        if self.voice_state != prev_state {
            self.demo_state = if self.voice_state == VoiceState::Idle {
                None
            } else {
                Some(self.voice_state)
            };
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        if self.anim != prev_anim {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        if self.tab != self.last_tab {
            self.last_tab = self.tab;
            if self.tab == Tab::Models {
                let _ = self.rescan.try_send(());
            }
        }
        if let Some(outer) = ctx.input(|i| i.viewport().outer_rect)
            && outer.width() >= 400.0
            && outer.height() >= 300.0
        {
            let geo = WindowGeometry {
                x: outer.min.x.round() as i32,
                y: outer.min.y.round() as i32,
                width: outer.width().round() as u32,
                height: outer.height().round() as u32,
            };
            if self.last_saved_settings_geo != Some(geo) {
                self.last_saved_settings_geo = Some(geo);
                self.config_store.get_mut().general.settings_window_geometry = Some(geo);
                self.save_config();
            }
        }
        if !actions.is_empty() {
            self.handle_setting_actions(ctx, actions);
        }
    }
}

impl eframe::App for Shell {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_mic_monitor();
        // spec §9.2：退出时清理录音缓存
        let ccfg = self.config_store.get().cache.clone();
        let store = AudioCacheStore::from_config(&self.store_dirs, &ccfg);
        let _ = store.clear_on_exit_if_enabled(&ccfg);
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let settings_id = egui::ViewportId::from_hash_of("settings");
        let mut open = false;
        let mut open_diagnostics = false;
        let mut should_autoload = false;

        let pending_events: Vec<Event> = self.events.try_iter().collect();
        for event in pending_events {
            match event {
                Event::Menu(event) if event.id == "quit" => {
                    ctx.send_viewport_cmd(ViewportCommand::Close)
                }
                Event::Menu(event) if event.id == "settings" => open = true,
                Event::Menu(event) if event.id == "diagnostics" => {
                    open = true;
                    open_diagnostics = true;
                }
                Event::Menu(_) => {}
                Event::Scanned(rows) => {
                    self.rows = rows;
                    self.scanning = false;
                    should_autoload = true;
                }
                Event::InputDevices(devices) => {
                    self.devices_enumerated = true;
                    self.input_devices = devices;
                }
                Event::MicPermissionResolved(status) => {
                    self.mic_permission = status;
                    self.diag_logger.log(
                        LogLevel::Info,
                        "perm",
                        &format!("麦克风授权回调结果：{status:?}"),
                    );
                    if self.launch.audio_file.is_none() {
                        let mic_name = self
                            .config_store
                            .get()
                            .listen
                            .mic_device
                            .clone()
                            .unwrap_or_else(|| CpalMicSource::system_default().device_name());
                        self.audio_status_text =
                            format!("{mic_name} · 权限：{}", self.mic_permission.label());
                    }
                    if status == MicPermissionStatus::Authorized {
                        self.last_mic_stream_error = None;
                        self.spawn_input_device_enum(ctx);
                    }
                    self.update_tray_status();
                }
                Event::ModelLoaded {
                    id,
                    label,
                    builtin,
                    load_ms,
                } => {
                    trim_process_heap();
                    self.model_loading = false;
                    self.model_error_detail = None;
                    self.failed_autoload_keys.clear();
                    self.active_model_id = Some(id.clone());
                    self.active_model_label = label.clone();
                    self.active_model_builtin = Some(builtin);
                    self.config_store.get_mut().models.active_model_id = Some(id);
                    self.config_store.get_mut().models.active_model_builtin = Some(builtin);
                    self.save_config();
                    self.pipeline.set_model_loading_status(false, None);
                    self.diag_logger.log(
                        LogLevel::Info,
                        "models",
                        &format!("模型加载成功 {label} builtin={builtin} ({load_ms} ms)"),
                    );
                    if self.launch.auto_trigger && !self.auto_triggered {
                        eprintln!(
                            "[LEXVOX-SMOKE] model_loaded=\"{label}\" builtin={builtin} load_ms={load_ms} threads={} low_cpu={}",
                            effective_threads(self.config_store.get().engine.threads),
                            self.config_store.get().engine.low_cpu
                        );
                        self.auto_triggered = true;
                        self.pipeline.simulator().tap();
                    }
                }
                Event::ModelLoadFailed {
                    id,
                    builtin,
                    detail,
                } => {
                    self.model_loading = false;
                    self.failed_autoload_keys.insert((id, builtin));
                    self.message = detail.clone();
                    self.model_error_detail = Some(detail.clone());
                    self.diag_logger.log(LogLevel::Warn, "models", &detail);
                    // 用户目录模型加载失败时立即尝试回退至内置中文模型（不死循环重试同一个坏包）
                    if self.model_slot.current().is_none() {
                        should_autoload = true;
                    }
                }
                Event::PathPicked { target, result } => match result {
                    Ok(Some(path)) => match target {
                        PickTarget::LexiconPath => {
                            self.ui_state.import_export_path = path.display().to_string();
                        }
                        PickTarget::CacheDir => {
                            self.ui_state.cache_dir_input = path.display().to_string();
                            self.handle_setting_actions(
                                ctx,
                                vec![SettingAction::ApplyCacheDir(path)],
                            );
                        }
                        PickTarget::DiagExport => {
                            self.ui_state.diag_export_path = path.display().to_string();
                        }
                        PickTarget::HookScript => {
                            self.ui_state.hook_path_input = path.display().to_string();
                            self.config_store.get_mut().advanced.hook_path =
                                path.display().to_string();
                            self.handle_setting_actions(ctx, vec![SettingAction::SaveHookConfig]);
                        }
                    },
                    Ok(None) => {}
                    Err(err) => match target {
                        PickTarget::LexiconPath => {
                            self.ui_state.lexicon_feedback = Some((false, err));
                        }
                        PickTarget::CacheDir => {
                            self.ui_state.cache_feedback = Some((false, err));
                        }
                        PickTarget::DiagExport | PickTarget::HookScript => {
                            self.ui_state.diag_feedback = Some((false, err));
                        }
                    },
                },
                Event::Pipeline(snap) => {
                    let snap = *snap;
                    let prev_phase = self.snapshot.phase;

                    // 提示音（非自动冒烟模式下）
                    if self.config_store.get().listen.chime_enabled && !self.launch.auto_trigger {
                        if prev_phase != PipelinePhase::Listening
                            && snap.phase == PipelinePhase::Listening
                        {
                            platform::play_chime(true);
                        } else if prev_phase == PipelinePhase::Listening
                            && matches!(snap.phase, PipelinePhase::Done | PipelinePhase::Idle)
                        {
                            platform::play_chime(false);
                        }
                    }

                    if !snap.hotkey_status.is_empty() {
                        self.hotkey_status_text = snap.hotkey_status.clone();
                    }

                    // 若键盘检测通过，同步持久化标记
                    if let Some(ProbeVerdict::Passed { key }) = &snap.probe_verdict {
                        let setting_key = from_hotkey_key(*key);
                        if !self.config_store.get().listen.keyboard_tested
                            || self.config_store.get().listen.primary_key != setting_key
                        {
                            self.config_store.get_mut().listen.keyboard_tested = true;
                            self.save_config();
                        }
                    }

                    if snap.cache_generation != self.last_cache_generation {
                        self.last_cache_generation = snap.cache_generation;
                        self.refresh_cache_view();
                    }
                    if snap.audit_generation != self.last_audit_generation {
                        self.last_audit_generation = snap.audit_generation;
                        self.reload_audit_view();
                    }

                    if self.launch.auto_trigger {
                        if !self.logged_first_partial
                            && snap.display_mode == PreviewDisplayMode::StreamingPreview
                            && !snap.preview_text.is_empty()
                        {
                            self.logged_first_partial = true;
                            eprintln!(
                                "[LEXVOX-SMOKE] first_partial wall_ms={:.1} audio_ms={:.0} text=\"{}\"",
                                snap.first_partial_wall_ms.unwrap_or(-1.0),
                                snap.first_partial_audio_ms.unwrap_or(-1.0),
                                snap.preview_text
                            );
                            if let Some(pause_ms) = self.launch.pause_after_partial_ms {
                                thread::sleep(Duration::from_millis(pause_ms));
                            }
                        }
                        if !self.logged_done
                            && matches!(snap.phase, PipelinePhase::Done | PipelinePhase::Error)
                        {
                            self.logged_done = true;
                            self.done_at = Some(Instant::now());
                            eprintln!(
                                "[LEXVOX-SMOKE] finished phase={:?} partial_updates={} queue_len={} injected_count={} revisions={} retyped={} hotkey_ms={:.1} bias_phrases={} first_wall_ms={:.1} first_audio_ms={:.0} final_pending=\"{}\" last_injected=\"{}\" error={:?}",
                                snap.phase,
                                snap.partial_updates,
                                snap.pending_queue_len,
                                snap.injected_count,
                                snap.streaming_revision_count,
                                snap.streaming_retyped_chars,
                                snap.hotkey_to_listening_ms.unwrap_or(-1.0),
                                snap.active_bias_phrase_count,
                                snap.first_partial_wall_ms.unwrap_or(-1.0),
                                snap.first_partial_audio_ms.unwrap_or(-1.0),
                                snap.all_committed_text,
                                snap.last_injected_text,
                                snap.error_message
                            );
                            if let Some(audit) = &snap.latest_audit {
                                eprintln!(
                                    "[LEXVOX-SMOKE] audit raw=\"{}\" corrected=\"{}\" polished=\"{}\" injected=\"{}\" succeeded={} edits={}",
                                    audit.raw_commit,
                                    audit.after_correction,
                                    audit.after_polish,
                                    audit.injected_text,
                                    audit.injection_succeeded,
                                    audit.edits.len()
                                );
                            }
                        }
                    }
                    if snap.phase == PipelinePhase::Listening {
                        self.stop_mic_monitor();
                    }
                    if snap.phase == PipelinePhase::Error
                        && let Some(err) = &snap.error_message
                        && (err.contains("麦克风") || err.contains("音频采集"))
                    {
                        self.last_mic_stream_error = Some(err.clone());
                    }
                    if snap.last_self_test != self.snapshot.last_self_test
                        && let Some(st) = &snap.last_self_test
                    {
                        self.diag_logger.log(
                            LogLevel::Info,
                            "diag",
                            &format!("合成 Fn 自测结果：{}", st.summary),
                        );
                        if self.launch.self_test {
                            eprintln!("[LEXVOX-DIAG] self_test {}", st.summary);
                        }
                    }
                    if matches!(
                        snap.phase,
                        PipelinePhase::Done | PipelinePhase::Idle | PipelinePhase::Error
                    ) {
                        trim_process_heap();
                    }
                    if snap.phase == PipelinePhase::Done {
                        self.done_auto_collapse_at = Some(
                            Instant::now()
                                + Duration::from_secs_f64(floating::DONE_BUBBLE_AUTO_HIDE_SECS),
                        );
                    } else {
                        self.done_auto_collapse_at = None;
                    }
                    if prev_phase != PipelinePhase::Listening
                        && snap.phase == PipelinePhase::Listening
                    {
                        let focus_pt = if self.accessibility_permission.is_granted() {
                            let my_pid = std::process::id() as i32;
                            query_frontmost_target()
                                .filter(|t| t.pid != my_pid || self.launch.smoke_textbox)
                                .and_then(|t| t.caret_rect)
                                .map(|r| (r.x, r.y))
                        } else {
                            None
                        };
                        let bounds = platform::active_display_bounds(focus_pt);
                        self.session_display_bounds = Some(bounds);
                        let anchor = floating::compute_bottom_center_anchor(
                            floating::FLOATING_MIC_SIZE,
                            bounds,
                        );
                        self.caret_anchor_summary = format!(
                            "底部居中固定锚点 @ ({:.0}, {:.0}) 显示器 {:.0}×{:.0}（距底边 {:.0}px 避让 Dock）",
                            anchor[0],
                            anchor[1],
                            bounds.2,
                            bounds.3,
                            floating::BOTTOM_ANCHOR_CLEARANCE_PX
                        );
                        if let Some(hk_ms) = snap.hotkey_to_listening_ms {
                            self.diag_logger.log(
                                LogLevel::Info,
                                "speed",
                                &format!("按键→进入聆听首帧耗时 {hk_ms:.1} ms"),
                            );
                        }
                    }
                    if snap.phase == PipelinePhase::Idle {
                        self.session_display_bounds = None;
                    }
                    if snap.phase == PipelinePhase::Listening {
                        self.warning_dismissed = false;
                    }
                    self.demo_state = None;
                    self.voice_state = VoiceState::from(snap.phase);
                    self.snapshot = snap;
                    self.update_tray_status();
                }
            }
        }

        if should_autoload {
            self.maybe_autoload_model(ctx);
        }

        // 从系统设置切换回应用或权限缺失态每 2 秒自动复检，确保用户在系统设置刚授权后及时刷新并重连热键。
        let root_focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        let focus_returned = root_focused && !self.was_any_focused;
        self.was_any_focused = root_focused;
        let has_perm_gap = self.floating_permission_warning().is_some();
        if !self.launch.simulated_hotkey
            && !self.launch.auto_trigger
            && (focus_returned
                || (has_perm_gap && self.last_perm_poll.elapsed() >= Duration::from_secs(2)))
        {
            self.last_perm_poll = Instant::now();
            self.refresh_permissions_and_rebind(ctx, false);
        }
        if has_perm_gap && !self.launch.auto_trigger {
            ctx.request_repaint_after(Duration::from_secs(2));
        }

        // 实时同步设置页测音电平表快照
        if let Some(mon) = &self.mic_monitor {
            self.mic_monitor_snapshot = mon.snapshot();
            if !self.mic_monitor_snapshot.running
                && let Some(err) = self.mic_monitor_snapshot.last_error.clone()
            {
                self.last_mic_stream_error = Some(err);
                self.mic_monitor = None;
            }
        }

        // 打包应用自测模式（--self-test / --mic-probe-ms）：用于本机实测留证
        if self.launch.self_test
            && !self.self_test_ran
            && self.started_at.elapsed() >= Duration::from_millis(600)
        {
            self.self_test_ran = true;
            eprintln!(
                "[LEXVOX-DIAG] summary_start\n{}[LEXVOX-DIAG] summary_end",
                self.format_diagnostic_summary()
            );
            self.pipeline.run_synthetic_fn_self_test(true);
        }
        if let Some(probe_ms) = self.launch.mic_probe_ms
            && !self.mic_probe_done
            && self.started_at.elapsed() >= Duration::from_millis(300)
        {
            self.mic_probe_done = true;
            let chosen = self.config_store.get().listen.mic_device.clone();
            match MicLevelMonitor::start(chosen) {
                Ok(mut mon) => {
                    thread::sleep(Duration::from_millis(probe_ms.clamp(100, 5000)));
                    let snap = mon.snapshot();
                    mon.stop();
                    self.mic_monitor_snapshot = snap.clone();
                    eprintln!(
                        "[LEXVOX-DIAG] mic_probe ok=true device=\"{}\" frames={} non_zero={} rms={:.6} peak={:.6} dbfs={:.1}",
                        snap.device_name,
                        snap.frames_received,
                        snap.non_zero_frames,
                        snap.rms,
                        snap.peak,
                        snap.db_fs
                    );
                }
                Err(err) => {
                    eprintln!("[LEXVOX-DIAG] mic_probe ok=false error=\"{err}\"");
                }
            }
        }

        if let Some(exit_ms) = self.launch.exit_after_ms {
            let elapsed = self.started_at.elapsed();
            let limit = Duration::from_millis(exit_ms);
            if elapsed >= limit {
                if self.launch.self_test {
                    eprintln!(
                        "[LEXVOX-DIAG] final_phase={:?} final_error={:?} last_sm_transition=\"{}\" hotkey_diag={:?}",
                        self.snapshot.phase,
                        self.snapshot.error_message,
                        self.snapshot.last_sm_transition,
                        self.snapshot.hotkey_diagnostics
                    );
                }
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            ctx.request_repaint_after(limit.saturating_sub(elapsed));
        }

        if let (Some(done_at), Some(exit_ms)) = (self.done_at, self.launch.exit_after_done_ms) {
            let elapsed = done_at.elapsed();
            let limit = Duration::from_millis(exit_ms);
            if elapsed >= limit {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            ctx.request_repaint_after(limit.saturating_sub(elapsed));
        }

        // CLI 演示序列（--demo-done-sequence）：用于自动化截屏留证 空闲隐藏 → 聆听 → 完成气泡(1.2s) → 自动收起隐退
        if self.launch.demo_done_sequence {
            let ms = self.started_at.elapsed().as_millis() as u64;
            let (target_demo, next_edge_ms) = if ms < 800 {
                (None, Some(800 - ms))
            } else if ms < 2_200 {
                (Some(VoiceState::Listening), Some(2_200 - ms))
            } else if ms < 3_400 {
                (Some(VoiceState::Done), Some(3_400 - ms))
            } else {
                (None, None)
            };
            if self.demo_state != target_demo {
                self.demo_state = target_demo;
                eprintln!(
                    "[LEXVOX-DEMO] t_ms={ms} state={:?} visible={}",
                    target_demo.unwrap_or(VoiceState::Idle),
                    target_demo.is_some()
                );
            }
            if let Some(wait_ms) = next_edge_ms {
                ctx.request_repaint_after(Duration::from_millis(wait_ms.max(16)));
            }
        }

        // P4 完成气泡约 1.2 秒后自动收起并彻底隐退回到无窗待机态（单次精确唤醒，零轮询空转）
        if self.snapshot.phase == PipelinePhase::Done
            && let Some(deadline) = self.done_auto_collapse_at
        {
            let now = Instant::now();
            if now >= deadline {
                self.done_auto_collapse_at = None;
                self.session_display_bounds = None;
                self.pipeline.dismiss_error();
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(now));
            }
        }

        let elapsed_secs = self.started_at.elapsed().as_secs_f64();
        let state = self.effective_voice_state();
        let live_audio_level = if self.snapshot.phase == PipelinePhase::Listening {
            Some(self.snapshot.audio_level)
        } else if self.launch.demo_done_sequence && state == VoiceState::Listening {
            Some(0.45 + 0.35 * (elapsed_secs as f32 * 7.5).sin().abs())
        } else {
            None
        };
        let perm_warning = self.floating_permission_warning();

        // 2026-12-30 最新口径：机器人指示窗绝不跟随光标、零光标轮询，仅在说话时段（聆听/处理/完成气泡/出错）
        // 于屏幕下方居中避让 Dock 的固定锚点显示；空闲时彻底隐藏不可见（零视觉干扰、零闲置 GPU 唤醒）。
        let want_visible = floating::should_show_floating_window(state, self.settings_open);
        let mut floating_out = floating::FloatingOutput {
            open_settings: false,
            open_diagnostics: false,
            open_system_settings: None,
            cycle_preview_state: false,
            retry_injection: false,
            dismiss: false,
            desired_size: self.current_floating_size,
        };

        if want_visible {
            let bounds = self
                .session_display_bounds
                .unwrap_or_else(|| platform::active_display_bounds(None));
            floating_out = floating::show(
                ctx,
                &floating::FloatingModel {
                    state,
                    anim: self.anim,
                    elapsed_secs,
                    snapshot: &self.snapshot,
                    live_audio_level,
                    permission_warning: perm_warning.as_ref(),
                    model_loading: self.model_loading || self.scanning,
                    model_error_detail: self.model_error_detail.as_deref(),
                    warning_dismissed: self.warning_dismissed,
                    settings_window_open: self.settings_open,
                },
            );
            if floating_out.desired_size != self.current_floating_size {
                self.current_floating_size = floating_out.desired_size;
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(
                    floating_out.desired_size[0],
                    floating_out.desired_size[1],
                )));
            }
            let [anchor_x, anchor_y] =
                floating::compute_bottom_center_anchor(self.current_floating_size, bounds);
            let moved_enough = self.last_floating_pos.is_none_or(|[px, py]| {
                (px - anchor_x).abs() >= 1.0 || (py - anchor_y).abs() >= 1.0
            });
            if moved_enough || !self.floating_visible {
                self.last_floating_pos = Some([anchor_x, anchor_y]);
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(
                    anchor_x, anchor_y,
                )));
            }
            if !self.floating_visible {
                self.floating_visible = true;
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                if !self.floating_window_configured {
                    self.floating_window_configured = true;
                    platform::configure_floating_window_non_hiding();
                }
            }
        } else if self.floating_visible {
            self.floating_visible = false;
            self.last_floating_pos = None;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }

        if floating_out.dismiss {
            // 将关闭的错误信息转入设置页诊断区留痕，绝不随关闭消失
            let archived_msg = self
                .snapshot
                .error_message
                .clone()
                .or_else(|| self.snapshot.last_injection_error.clone())
                .or_else(|| {
                    if self.voice_state == VoiceState::Error {
                        self.model_error_detail.clone()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    if self.voice_state == VoiceState::Idle {
                        perm_warning.as_ref().map(|w| format!("[{}] {}", w.badge, w.message))
                    } else {
                        None
                    }
                });
            if let Some(err_text) = archived_msg {
                let entry = format!("[unix_ms={}] {}", now_unix_ms(), err_text);
                self.dismissed_errors.push(entry.clone());
                if self.dismissed_errors.len() > 30 {
                    self.dismissed_errors.remove(0);
                }
                self.diag_logger
                    .log(LogLevel::Info, "ui", &format!("用户点击浮窗 × 关闭并留痕：{err_text}"));
            }
            if perm_warning.is_some() && self.voice_state == VoiceState::Idle {
                self.warning_dismissed = true;
            }
            self.done_auto_collapse_at = None;
            self.session_display_bounds = None;
            self.demo_state = None;
            self.voice_state = VoiceState::Idle;
            self.pipeline.dismiss_error();
        }
        open |= floating_out.open_settings;
        if floating_out.open_diagnostics {
            open = true;
            open_diagnostics = true;
        }
        if let Some(pane) = floating_out.open_system_settings {
            let _ = platform::open_system_settings(pane);
        }
        if floating_out.retry_injection {
            self.pipeline.retry_pending_injection();
        }
        if floating_out.cycle_preview_state {
            self.cycle_voice_state();
        }

        if self.launch.smoke_textbox {
            let smoke_id = egui::ViewportId::from_hash_of("smoke-textbox");
            let viewport = ViewportBuilder::default()
                .with_title("LexVox 上屏验证文本框")
                .with_position([580.0, 100.0])
                .with_inner_size([520.0, 220.0]);
            ctx.show_viewport_immediate(smoke_id, viewport, |ctx, _| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.label(theme::text_medium(
                        "上屏验证目标文本框（接收真实键盘注入或粘贴文本）",
                        13.0,
                        theme::TEXT_PRIMARY,
                    ));
                    ui.add_space(6.0);
                    let resp = ui.add_sized(
                        ui.available_size(),
                        egui::TextEdit::multiline(&mut self.smoke_textbox_content),
                    );
                    if !resp.has_focus() {
                        resp.request_focus();
                    }
                });
            });
        }

        if open {
            if open_diagnostics {
                self.tab = Tab::Advanced;
            }
            self.settings_open = true;
            platform::activate_app();
            ctx.send_viewport_cmd_to(settings_id, ViewportCommand::Focus);
        }
        if self.settings_open {
            let screen = platform::primary_screen_size();
            let saved = self.config_store.get().general.settings_window_geometry;
            let desired_size = saved
                .map(|g| [g.width as f32, g.height as f32])
                .unwrap_or(settings::SETTINGS_SIZE);
            let desired_pos = saved
                .map(|g| [g.x as f32, g.y as f32])
                .or(Some([200.0, 72.0]));
            let (clamped_size, clamped_pos) =
                settings::clamp_settings_geometry(desired_size, desired_pos, screen);
            let mut viewport = ViewportBuilder::default()
                .with_title("法锤语音输入法 · LexVox 设置")
                .with_icon(assets::app_window_icon())
                .with_inner_size(clamped_size)
                .with_min_inner_size(settings::SETTINGS_MIN_SIZE);
            if let Some(pos) = clamped_pos {
                viewport = viewport.with_position(pos);
            }
            ctx.show_viewport_immediate(settings_id, viewport, |ctx, _| {
                if ctx.input(|i| i.viewport().focused.unwrap_or(false)) && !self.was_any_focused {
                    self.was_any_focused = true;
                    if !self.launch.simulated_hotkey && !self.launch.auto_trigger {
                        self.last_perm_poll = Instant::now();
                        self.refresh_permissions_and_rebind(ctx, false);
                    }
                }
                self.show_settings(ctx);
            });
        }
    }
}

/// 模型加载或句段定稿后通知系统分配器归还已释放的瞬态推理缓冲页，控制稳态 RSS（spec §13）。
fn trim_process_heap() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_fonts_resolve_distinct_weights_when_available() {
        let fonts = load_system_fonts().expect("macOS 系统字体加载失败");
        assert!(!fonts.regular.bytes.is_empty());
        assert!(fonts.mono.is_some());
    }

    #[test]
    fn app_config_maps_accurately_to_trigger_and_pipeline_configs() {
        let mut cfg = AppConfig::default();
        cfg.listen.activation_mode = ActivationModeSetting::HoldOrToggle;
        cfg.listen.hold_threshold_ms = 420;
        cfg.models.default_lang = "zh-Hant".into();
        cfg.engine.low_cpu = false;
        cfg.duration.soft_limit_secs = 90;
        cfg.duration.auto_continue = false;
        cfg.duration.auto_stop_on_silence = true;
        cfg.duration.auto_stop_silence_secs = 12;

        let tcfg = build_trigger_config(&cfg);
        assert_eq!(
            tcfg.mode,
            ActivationMode::HoldOrToggle {
                hold_threshold_ms: 420
            }
        );

        let pcfg = build_pipeline_config(&cfg);
        assert_eq!(pcfg.lang, "zh-Hant");
        assert!(!pcfg.low_cpu);
        assert_eq!(pcfg.soft_limit_ms, 90_000);
        assert!(!pcfg.auto_continue_on_soft_limit);
        assert!(pcfg.vad.auto_stop_on_silence);
        assert_eq!(pcfg.vad.auto_stop_silence_ms, 12_000);
    }

    #[test]
    fn model_switch_is_blocked_while_recording_or_loading() {
        assert!(can_switch_model_in_phase(PipelinePhase::Idle, false).is_ok());
        assert!(can_switch_model_in_phase(PipelinePhase::Done, false).is_ok());
        assert!(can_switch_model_in_phase(PipelinePhase::Listening, false).is_err());
        assert!(can_switch_model_in_phase(PipelinePhase::Processing, false).is_err());
        assert!(can_switch_model_in_phase(PipelinePhase::Idle, true).is_err());
    }

    #[test]
    fn floating_permission_warning_prioritizes_mic_then_hotkey_tap_then_accessibility() {
        let inactive_tap = HotkeyDiagnostics::default();
        let active_tap = HotkeyDiagnostics {
            tap_created: true,
            tap_running: true,
            tap_enabled: true,
            permission_granted: true,
            ..HotkeyDiagnostics::default()
        };

        // 1. 麦克风缺失最高优先
        let w1 = compute_floating_permission_warning(
            MicPermissionStatus::NotDetermined,
            false,
            false,
            &inactive_tap,
            false,
        )
        .expect("缺麦克风应告警");
        assert_eq!(w1.target_pane, SystemSettingsPane::Microphone);

        // 2. 麦克风已授权但热键 Tap 未建立 -> 优先引导输入监控
        let w2 = compute_floating_permission_warning(
            MicPermissionStatus::Authorized,
            false,
            false,
            &inactive_tap,
            false,
        )
        .expect("缺输入监控/Tap 应告警");
        assert_eq!(w2.target_pane, SystemSettingsPane::InputMonitoring);

        // 3. 麦克风与 Tap 均就绪，仅缺辅助功能（macOS） -> 引导辅助功能
        let w3 = compute_floating_permission_warning(
            MicPermissionStatus::Authorized,
            true,
            false,
            &active_tap,
            false,
        );
        if cfg!(windows) {
            assert!(w3.is_none());
        } else {
            assert_eq!(
                w3.expect("缺辅助功能应告警").target_pane,
                SystemSettingsPane::Accessibility
            );
        }

        // 4. 三项全齐 -> 无告警
        assert!(
            compute_floating_permission_warning(
                MicPermissionStatus::Authorized,
                true,
                true,
                &active_tap,
                false,
            )
            .is_none()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_settings_deep_links_match_verified_privacy_anchors() {
        assert_eq!(
            platform::system_settings_url(SystemSettingsPane::Microphone),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        );
        assert_eq!(
            platform::system_settings_url(SystemSettingsPane::Accessibility),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        );
        assert_eq!(
            platform::system_settings_url(SystemSettingsPane::InputMonitoring),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
        );
    }
}
