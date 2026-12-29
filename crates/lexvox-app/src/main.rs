#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod floating;
mod settings;
mod theme;
mod voice_icon;

use assets::BrandTextures;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, ViewportBuilder, ViewportCommand};
use lexvox_models::{ModelDirs, Row, Scanner, Status};
use settings::{SettingsModel, Tab};
use std::{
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

fn main() -> eframe::Result {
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
        Box::new(|cc| Ok(Box::new(Shell::new(&cc.egui_ctx)?))),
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

    // 系统字体前置，保证中英文与全角标点字重、基线、抗锯齿统一，不再出现西文细、中文粗的割裂感。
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
        // Explorer 可能复用现有进程或持续运行，不在 UI 线程等待它退出。
        Command::new("explorer.exe").arg(path).spawn()?;
    }
    Ok(())
}

enum Event {
    Menu(MenuEvent),
    Scanned(Vec<Row>),
}

struct Shell {
    _tray: TrayIcon,
    dirs: ModelDirs,
    events: mpsc::Receiver<Event>,
    rescan: mpsc::SyncSender<()>,
    rows: Vec<Row>,
    settings_open: bool,
    tab: Tab,
    scanning: bool,
    message: String,
    textures: BrandTextures,
    voice_state: VoiceState,
    anim: VoiceAnimConfig,
    started_at: Instant,
}

impl Shell {
    fn new(ctx: &egui::Context) -> Result<Self, Box<dyn Error + Send + Sync>> {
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
            move |event| {
                let _ = tx.send(event);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        };
        let menu_notify = notify.clone();
        MenuEvent::set_event_handler(Some(move |event| menu_notify(Event::Menu(event))));

        // §4.5.2 的轮询路径。只在稳定期内提前复查；原生监听待双平台验证。
        let mut scanner = Scanner::new(dirs.clone());
        thread::Builder::new()
            .name("model-scan".into())
            .spawn(move || {
                let mut manual = false;
                loop {
                    let rows = if manual {
                        scanner.rescan()
                    } else {
                        scanner.poll(Instant::now())
                    };
                    let waiting = rows.iter().any(|row| row.status == Status::Waiting);
                    notify(Event::Scanned(rows));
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
        Ok(Self {
            _tray: tray()?,
            dirs,
            events,
            rescan,
            rows: vec![],
            settings_open: true,
            tab: Tab::Models,
            scanning: true,
            message,
            textures,
            voice_state: VoiceState::Idle,
            anim: VoiceAnimConfig::default(),
            started_at: Instant::now(),
        })
    }

    fn cycle_voice_state(&mut self) {
        let idx = VoiceState::ALL
            .iter()
            .position(|&s| s == self.voice_state)
            .unwrap_or(0);
        self.voice_state = VoiceState::ALL[(idx + 1) % VoiceState::ALL.len()];
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.settings_open = false;
            return;
        }
        let prev_state = self.voice_state;
        let prev_anim = self.anim;
        let elapsed_secs = self.started_at.elapsed().as_secs_f64();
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
            },
        );
        if self.voice_state != prev_state || self.anim != prev_anim {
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
    }
}

impl eframe::App for Shell {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let settings_id = egui::ViewportId::from_hash_of("settings");
        let mut open = false;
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
                }
            }
        }

        let elapsed_secs = self.started_at.elapsed().as_secs_f64();
        let floating_out = floating::show(ctx, self.voice_state, self.anim, elapsed_secs);
        open |= floating_out.open_settings;
        if floating_out.cycle_preview_state {
            self.cycle_voice_state();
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
