#![cfg_attr(windows, windows_subsystem = "windows")]

use eframe::egui::{self, Color32, ViewportBuilder, ViewportCommand};
use lexvox_models::{ModelDirs, Reason, Row, Scanner, Status};
use std::{
    error::Error,
    fs, io,
    path::Path,
    process::Command,
    sync::{OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};

fn main() -> eframe::Result {
    let viewport = ViewportBuilder::default()
        .with_icon(wave_icon())
        .with_inner_size([162.0, 40.0])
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

#[cfg(target_os = "macos")]
fn system_font() -> io::Result<&'static [u8]> {
    static FONT: OnceLock<memmap2::Mmap> = OnceLock::new();
    let file = fs::File::open("/System/Library/Fonts/Hiragino Sans GB.ttc")
        .or_else(|_| fs::File::open("/System/Library/Fonts/STHeiti Light.ttc"))?;
    // SAFETY: 仅映射 macOS 只读系统卷上的字库，运行期间不会被改写或截断。
    let data = unsafe { memmap2::Mmap::map(&file)? };
    Ok(FONT.get_or_init(|| data))
}

#[cfg(windows)]
fn system_font() -> io::Result<&'static [u8]> {
    static FONT: OnceLock<Vec<u8>> = OnceLock::new();
    let path = std::path::PathBuf::from(
        std::env::var_os("WINDIR").ok_or_else(|| io::Error::other("找不到 Windows 字体目录"))?,
    )
    .join("Fonts/msyh.ttc");
    let data = fs::read(path)?;
    Ok(FONT.get_or_init(|| data))
}

fn chinese_font(ctx: &egui::Context) -> io::Result<()> {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "zh".into(),
        egui::FontData::from_static(system_font()?).into(),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .push("zh".into());
    ctx.set_fonts(fonts);
    Ok(())
}

fn wave_icon() -> egui::IconData {
    let mut rgba = vec![0; 32 * 32 * 4];
    for (i, height) in [5, 10, 14, 8, 4].into_iter().enumerate() {
        for y in (16 - height)..(16 + height) {
            for x in 2..6 {
                let offset = (y * 32 + i * 6 + x) * 4;
                rgba[offset..offset + 4].copy_from_slice(&[45, 120, 175, 255]);
            }
        }
    }
    egui::IconData {
        rgba,
        width: 32,
        height: 32,
    }
}

fn tray() -> Result<TrayIcon, Box<dyn Error + Send + Sync>> {
    let settings = MenuItem::with_id("settings", "设置…", true, None);
    let quit = MenuItem::with_id("quit", "退出 LexVox", true, None);
    let menu = Menu::with_items(&[&settings, &quit])?;
    let icon = wave_icon();
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("LexVox")
        .with_icon(Icon::from_rgba(icon.rgba, icon.width, icon.height)?)
        .with_icon_as_template(true)
        .build()?)
}

fn open_folder(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "macos")]
    {
        let status = Command::new(program).arg(path).status()?;
        if !status.success() {
            return Err(io::Error::other(format!("{program} 返回 {status}")));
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
    scanning: bool,
    message: String,
}

impl Shell {
    fn new(ctx: &egui::Context) -> Result<Self, Box<dyn Error + Send + Sync>> {
        chinese_font(ctx)?;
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
            scanning: true,
            message,
        })
    }

    fn settings(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.settings_open = false;
            return;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(24))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.heading("识别与模型");
                ui.label("当前版本仅校验模型包，尚未接入语音识别。");
                ui.horizontal(|ui| {
                    if ui.button("打开模型文件夹").clicked() {
                        self.message = self
                            .dirs
                            .ensure_user()
                            .and_then(|_| open_folder(&self.dirs.user))
                            .err()
                            .map(|e| format!("打开失败，请复制上方路径手动打开。{e}"))
                            .unwrap_or_default();
                    }
                    if ui
                        .add_enabled(!self.scanning, egui::Button::new("重新扫描模型文件夹"))
                        .clicked()
                    {
                        match self.rescan.try_send(()) {
                            Ok(()) => self.scanning = true,
                            Err(_) => self.message = "无法启动扫描，请重启应用。".into(),
                        }
                    }
                    if self.scanning {
                        ui.label("校验中…");
                    }
                });
                ui.label(self.dirs.user.display().to_string());
                if !self.message.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.message);
                }
                ui.separator();
                ui.strong("模型列表");
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if self.rows.is_empty() && !self.scanning {
                        ui.label("尚未发现模型。请放入包含 manifest.json 的模型文件夹。");
                    }
                    for row in &self.rows {
                        let source = if row.builtin { "内置" } else { "用户" };
                        let name = row.path.file_name().unwrap_or_default().to_string_lossy();
                        match &row.status {
                            Status::Ready(pkg) => {
                                ui.strong(format!("{source} · {}（{}）", pkg.display_name, pkg.id));
                                ui.label("已发现 · 校验通过");
                            }
                            Status::Waiting => {
                                ui.label(format!("{source} · {name}　等待文件稳定…"));
                            }
                            Status::Rejected(reason) => {
                                let (code, msg) = reason.description();
                                let status = if *reason == Reason::UnknownEngine {
                                    "不可启用"
                                } else {
                                    "已拒绝"
                                };
                                ui.strong(format!("{source} · {name}　{status}"));
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    format!("{code}　{msg}"),
                                );
                            }
                        }
                        ui.separator();
                    }
                });
            });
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
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(32, 42, 54))
                    .corner_radius(18),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "LexVox   ·   设置",
                    egui::FontId::proportional(15.0),
                    Color32::WHITE,
                );
                let response = ui.interact(rect, ui.id(), egui::Sense::click_and_drag());
                if response.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                open |= response.clicked();
            });
        if open {
            self.settings_open = true;
            ctx.send_viewport_cmd_to(settings_id, ViewportCommand::Focus);
        }
        if self.settings_open {
            let viewport = ViewportBuilder::default()
                .with_title("LexVox 设置")
                .with_position([260.0, 130.0])
                .with_inner_size([620.0, 400.0])
                .with_min_inner_size([440.0, 280.0]);
            ctx.show_viewport_immediate(settings_id, viewport, |ctx, _| self.settings(ctx));
        }
    }
}
