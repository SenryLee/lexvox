#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod floating;
mod settings;
mod theme;
mod voice_icon;

use assets::BrandTextures;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, ViewportBuilder, ViewportCommand};
use lexvox_asr::{AsrEngine, AsrModel, LoadOptions, ModelFiles, TinyAsrEngine};
use lexvox_audio::{AudioSource, CpalMicSource, WavFileSource, check_microphone_permission};
use lexvox_core::{
    AudioSourceFactory, PipelineConfig, PipelineHandle, PipelinePhase, PipelineRuntime,
    PipelineSnapshot, PreviewDisplayMode, RuntimeServices,
};
use lexvox_hotkey::{HotkeyController, TriggerConfig, TriggerKey};
use lexvox_inject::{InjectionMode, PlatformInjector, TextInjector};
use lexvox_lexicon::PostProcessor;
use lexvox_models::{ModelDirs, ModelSlot, Package, Row, Scanner, Status};
use lexvox_store::{
    AuditHistoryStore, BlacklistStore, ConfigStore, DEFAULT_HISTORY_LIMIT, StoreDirs,
    UserLexiconStore,
};
use settings::{SettingsModel, Tab};
use std::{
    env,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
use voice_icon::{VoiceAnimConfig, VoiceState};

#[derive(Clone, Debug)]
struct LaunchArgs {
    audio_file: Option<PathBuf>,
    paced: bool,
    trailing_silence_ms: u64,
    auto_trigger: bool,
    no_settings: bool,
    low_cpu: bool,
    threads: usize,
    simulated_hotkey: bool,
    exit_after_done_ms: Option<u64>,
    pause_after_partial_ms: Option<u64>,
    data_dir: Option<PathBuf>,
    inject_mode: Option<InjectionMode>,
    smoke_textbox: bool,
}

impl Default for LaunchArgs {
    fn default() -> Self {
        Self {
            audio_file: None,
            paced: true,
            trailing_silence_ms: 1_200,
            auto_trigger: false,
            no_settings: false,
            low_cpu: true,
            threads: default_asr_threads(),
            simulated_hotkey: false,
            exit_after_done_ms: None,
            pause_after_partial_ms: None,
            data_dir: None,
            inject_mode: None,
            smoke_textbox: false,
        }
    }
}

fn default_asr_threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4))
        .unwrap_or(4)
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
            "--low-cpu" => {
                if let Some(v) = args.next() {
                    cfg.low_cpu = matches!(v.as_str(), "1" | "true" | "yes");
                }
            }
            "--threads" => {
                if let Some(v) = args.next()
                    && let Ok(n) = v.parse::<usize>()
                {
                    cfg.threads = n.max(1);
                }
            }
            "--simulated-hotkey" => cfg.simulated_hotkey = true,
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
            _ => {}
        }
    }
    cfg
}

fn main() -> eframe::Result {
    let launch = parse_launch_args();
    let viewport = ViewportBuilder::default()
        .with_icon(assets::app_window_icon())
        .with_inner_size(floating::FLOATING_SIZE)
        .with_position([80.0, 100.0])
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

fn tray() -> Result<TrayIcon, Box<dyn Error + Send + Sync>> {
    let settings = MenuItem::with_id("settings", "设置…", true, None);
    let quit = MenuItem::with_id("quit", "退出 LexVox", true, None);
    let menu = Menu::with_items(&[&settings, &quit])?;
    let icon = assets::tray_icon_rgba();
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LexVox · 法锤语音输入法")
        .with_icon(Icon::from_rgba(icon.rgba, icon.width, icon.height)?)
        .with_icon_as_template(false)
        .build()?)
}

fn open_folder(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("open").arg(path).status()?;
        if !status.success() {
            return Err(io::Error::other(format!("open 返回 {status}")));
        }
    }
    #[cfg(windows)]
    {
        Command::new("explorer.exe").arg(path).spawn()?;
    }
    Ok(())
}

enum Event {
    Menu(MenuEvent),
    Scanned(Vec<Row>),
    ModelLoaded { label: String, load_ms: u64 },
    ModelLoadFailed(String),
    Pipeline(Box<PipelineSnapshot>),
}

struct Shell {
    _tray: TrayIcon,
    launch: LaunchArgs,
    dirs: ModelDirs,
    model_slot: Arc<ModelSlot<Arc<dyn AsrModel>>>,
    pipeline: PipelineHandle,
    events: mpsc::Receiver<Event>,
    event_tx: mpsc::Sender<Event>,
    rescan: mpsc::SyncSender<()>,
    rows: Vec<Row>,
    settings_open: bool,
    tab: Tab,
    scanning: bool,
    model_loading: bool,
    active_model_label: String,
    hotkey_status_text: String,
    audio_status_text: String,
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

        // 音频源工厂：默认接入 cpal 系统麦克风，传入 `--audio-file` 时切换为文件音频源。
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
                let perm = check_microphone_permission();
                let mic = CpalMicSource::system_default();
                let desc = format!("{} · 权限：{}", mic.device_name(), perm.label());
                let factory: AudioSourceFactory =
                    Box::new(|| Box::new(CpalMicSource::system_default()));
                (desc, factory)
            };

        let hotkey = if launch.simulated_hotkey || launch.auto_trigger {
            HotkeyController::simulated_only(TriggerKey::platform_default(), "自动化模拟触发模式")
        } else {
            HotkeyController::start(
                TriggerKey::platform_default(),
                TriggerKey::platform_fallback(),
            )
        };
        let hotkey_status_text = hotkey.status().summary();

        // 加载本地存储（配置、自定义词表、黑名单、审计四文本历史）与内置 23,762 词法律后处理引擎
        let store_dirs = if let Some(custom) = &launch.data_dir {
            StoreDirs::new(custom)
        } else {
            StoreDirs::platform()?
        };
        let _ = store_dirs.ensure_all();
        let mut app_cfg = ConfigStore::load_or_default(store_dirs.config_path())
            .map(|c| c.get().clone())
            .unwrap_or_default();
        if let Some(mode_override) = launch.inject_mode {
            app_cfg.injection.mode = mode_override;
        }
        let user_entries = UserLexiconStore::open(store_dirs.user_lexicon_path())
            .map(|s| s.entries().to_vec())
            .unwrap_or_default();
        let blacklist = BlacklistStore::open(store_dirs.blacklist_path())
            .map(|s| s.entries().to_vec())
            .unwrap_or_default();
        let audit_store = AuditHistoryStore::open(
            store_dirs.audit_history_path(),
            DEFAULT_HISTORY_LIMIT,
        )
        .ok();
        let post_processor = Arc::new(PostProcessor::with_builtin(
            user_entries,
            blacklist,
            app_cfg.lexicon.clone(),
        ));
        let injector: Arc<dyn TextInjector> = Arc::new(PlatformInjector::new());
        let perm_summary = injector.check_permission().summary();

        let pipeline_cfg = PipelineConfig {
            low_cpu: launch.low_cpu,
            ..PipelineConfig::default()
        };
        let services = RuntimeServices {
            post_processor: Some(post_processor),
            injector: Some(injector),
            injection_config: app_cfg.injection.clone(),
            audit_store,
        };
        if launch.auto_trigger {
            eprintln!(
                "[LEXVOX-SMOKE] data_dir=\"{}\" inject_mode={:?} inject_permission=\"{}\"",
                store_dirs.root.display(),
                app_cfg.injection.mode,
                perm_summary
            );
        }
        let pipe_notify = notify.clone();
        let pipeline = PipelineRuntime::spawn_with_services(
            Arc::clone(&model_slot),
            source_factory,
            hotkey,
            TriggerConfig::default(),
            pipeline_cfg,
            services,
            move |snap| pipe_notify(Event::Pipeline(Box::new(snap))),
        )?;

        // 模型目录后台轮询线程（spec §4.5.2）：首轮立即全量校验已有模型以保冷启动速度，后续增量轮询保留 1 秒稳定等待。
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
                    manual = match requests.recv_timeout(Duration::from_secs(if waiting {
                        1
                    } else {
                        2
                    })) {
                        Ok(()) => true,
                        Err(mpsc::RecvTimeoutError::Timeout) => false,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                }
            })?;

        let snapshot = pipeline.snapshot();
        let settings_open = !launch.no_settings;

        Ok(Self {
            _tray: tray()?,
            launch,
            dirs,
            model_slot,
            pipeline,
            events,
            event_tx: tx,
            rescan,
            rows: vec![],
            settings_open,
            tab: Tab::Listen,
            scanning: true,
            model_loading: false,
            active_model_label: String::new(),
            hotkey_status_text,
            audio_status_text,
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
        })
    }

    fn maybe_autoload_model(&mut self, ctx: &egui::Context) {
        if self.model_loading || self.model_slot.current().is_some() {
            return;
        }
        let chosen: Option<Package> = self
            .rows
            .iter()
            .filter_map(|row| match &row.status {
                Status::Ready(pkg) => Some(pkg),
                _ => None,
            })
            .find(|pkg| pkg.id == "tinyasr-zh")
            .or_else(|| {
                self.rows.iter().find_map(|row| match &row.status {
                    Status::Ready(pkg) => Some(pkg),
                    _ => None,
                })
            })
            .cloned();

        let Some(pkg) = chosen else {
            let still_waiting = self.rows.iter().any(|r| r.status == Status::Waiting);
            // 若首次扫描结束且无等待中模型、启用了 auto-trigger，触发一次以验证无模型错误态
            if !self.scanning && !still_waiting && self.launch.auto_trigger && !self.auto_triggered
            {
                self.auto_triggered = true;
                self.pipeline.simulator().tap();
            }
            return;
        };

        self.model_loading = true;
        let threads = self.launch.threads;
        let label = format!("{} ({})", pkg.display_name, pkg.default_lang);
        let load_started = Instant::now();
        let tx = self.event_tx.clone();
        let ctx_bg = ctx.clone();

        match self.model_slot.switch(
            &pkg,
            move |p| {
                let files = ModelFiles::from_paths(&p.files).ok()?;
                let loaded = TinyAsrEngine::new()
                    .load(
                        &files,
                        &LoadOptions {
                            threads: Some(threads),
                        },
                    )
                    .ok()?;
                let arc: Arc<dyn AsrModel> = Arc::from(loaded);
                Some(arc)
            },
            |model, lang, silence| {
                let Ok(mut session) = model.create_session(lang, Default::default()) else {
                    return false;
                };
                let _ = session.push(silence);
                let _ = session.finish();
                true
            },
        ) {
            Ok(handle) => {
                thread::Builder::new()
                    .name("model-load-wait".into())
                    .spawn(move || {
                        let ev = match handle.join() {
                            Ok(Ok(())) => Event::ModelLoaded {
                                label,
                                load_ms: load_started.elapsed().as_millis() as u64,
                            },
                            Ok(Err(reason)) => {
                                let (code, msg) = reason.description();
                                Event::ModelLoadFailed(format!("{code}: {msg}"))
                            }
                            Err(_) => Event::ModelLoadFailed("模型加载线程异常退出".into()),
                        };
                        let _ = tx.send(ev);
                        ctx_bg.request_repaint_of(egui::ViewportId::ROOT);
                    })
                    .ok();
            }
            Err(reason) => {
                self.model_loading = false;
                let (code, msg) = reason.description();
                self.message = format!("无法启动模型加载：{code} {msg}");
            }
        }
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

    fn show_settings(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.settings_open = false;
            return;
        }
        let prev_state = self.voice_state;
        let prev_anim = self.anim;
        let elapsed_secs = self.started_at.elapsed().as_secs_f64();
        let live_active = matches!(
            self.snapshot.phase,
            PipelinePhase::Listening | PipelinePhase::Processing
        );
        let actions = settings::show(
            ctx,
            &mut SettingsModel {
                tab: &mut self.tab,
                dirs: &self.dirs,
                rows: &self.rows,
                scanning: self.scanning,
                message: &self.message,
                textures: &self.textures,
                voice_state: &mut self.voice_state,
                anim: &mut self.anim,
                elapsed_secs,
                active_model_label: &self.active_model_label,
                hotkey_status_text: &self.hotkey_status_text,
                audio_status_text: &self.audio_status_text,
                pending_queue_len: self.snapshot.pending_queue_len,
                live_pipeline_active: live_active,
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
        if actions.open_folder {
            self.message = self
                .dirs
                .ensure_user()
                .and_then(|_| open_folder(&self.dirs.user))
                .err()
                .map(|e| format!("打开失败，请复制上方路径手动打开。{e}"))
                .unwrap_or_default();
        }
        if actions.rescan {
            match self.rescan.try_send(()) {
                Ok(()) => self.scanning = true,
                Err(_) => self.message = "无法启动扫描，请重启应用。".into(),
            }
        }
        if actions.simulate_trigger_tap {
            self.demo_state = None;
            self.pipeline.simulator().tap();
        }
        if actions.clear_pending_queue {
            self.pipeline.clear_pending_queue();
        }
    }
}

impl eframe::App for Shell {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let settings_id = egui::ViewportId::from_hash_of("settings");
        let mut open = false;
        let mut should_autoload = false;

        for event in self.events.try_iter() {
            match event {
                Event::Menu(event) if event.id == "quit" => {
                    ctx.send_viewport_cmd(ViewportCommand::Close)
                }
                Event::Menu(event) if event.id == "settings" => open = true,
                Event::Menu(_) => {}
                Event::Scanned(rows) => {
                    self.rows = rows;
                    self.scanning = false;
                    should_autoload = true;
                }
                Event::ModelLoaded { label, load_ms } => {
                    trim_process_heap();
                    self.model_loading = false;
                    self.active_model_label = label.clone();
                    if self.launch.auto_trigger && !self.auto_triggered {
                        eprintln!(
                            "[LEXVOX-SMOKE] model_loaded=\"{label}\" load_ms={load_ms} threads={} low_cpu={}",
                            self.launch.threads, self.launch.low_cpu
                        );
                        self.auto_triggered = true;
                        self.pipeline.simulator().tap();
                    }
                }
                Event::ModelLoadFailed(msg) => {
                    self.model_loading = false;
                    self.message = msg;
                }
                Event::Pipeline(snap) => {
                    let snap = *snap;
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
                                "[LEXVOX-SMOKE] finished phase={:?} partial_updates={} queue_len={} injected_count={} bias_phrases={} first_wall_ms={:.1} first_audio_ms={:.0} final_pending=\"{}\" last_injected=\"{}\" error={:?}",
                                snap.phase,
                                snap.partial_updates,
                                snap.pending_queue_len,
                                snap.injected_count,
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
                    if matches!(
                        snap.phase,
                        PipelinePhase::Done | PipelinePhase::Idle | PipelinePhase::Error
                    ) {
                        trim_process_heap();
                    }
                    self.demo_state = None;
                    self.voice_state = VoiceState::from(snap.phase);
                    self.snapshot = snap;
                }
            }
        }

        if should_autoload {
            self.maybe_autoload_model(ctx);
        }

        if let (Some(done_at), Some(exit_ms)) = (self.done_at, self.launch.exit_after_done_ms)
            && done_at.elapsed() >= Duration::from_millis(exit_ms)
        {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        let elapsed_secs = self.started_at.elapsed().as_secs_f64();
        let state = self.effective_voice_state();
        let live_audio_level = if self.snapshot.phase == PipelinePhase::Listening {
            Some(self.snapshot.audio_level)
        } else {
            None
        };

        let floating_out = floating::show(
            ctx,
            &floating::FloatingModel {
                state,
                anim: self.anim,
                elapsed_secs,
                snapshot: &self.snapshot,
                live_audio_level,
            },
        );
        if floating_out.desired_size != self.current_floating_size {
            self.current_floating_size = floating_out.desired_size;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(
                floating_out.desired_size[0],
                floating_out.desired_size[1],
            )));
        }
        open |= floating_out.open_settings;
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
            self.settings_open = true;
            ctx.send_viewport_cmd_to(settings_id, ViewportCommand::Focus);
        }
        if self.settings_open {
            let viewport = ViewportBuilder::default()
                .with_title("法锤语音输入法 · LexVox 设置")
                .with_icon(assets::app_window_icon())
                .with_position([220.0, 90.0])
                .with_inner_size(settings::SETTINGS_SIZE)
                .with_min_inner_size(settings::SETTINGS_MIN_SIZE);
            ctx.show_viewport_immediate(settings_id, viewport, |ctx, _| self.show_settings(ctx));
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn macos_system_fonts_resolve_distinct_weights_when_available() {
        let fonts = load_system_fonts().expect("macOS 系统字体加载失败");
        assert!(!fonts.regular.bytes.is_empty());
        assert!(fonts.mono.is_some());
    }
}
