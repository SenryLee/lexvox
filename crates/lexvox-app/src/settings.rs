//! 设置窗口九页视图（对照 `docs/spec.md` §10.2 与 `assets/design/ui/settings.html`）。
//! 九页所有控件均接通 `lexvox-store` 持久化与后端运行时模块，零功能占位。

use crate::{
    assets::BrandTextures,
    platform::SystemSettingsPane,
    theme::{self, Glyph},
    voice_icon::{VoiceAnimConfig, VoiceState},
};
use eframe::egui::{
    self, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use lexvox_asr::{TINYASR_LOCKED_REV, tinyasr_api_version};
use lexvox_audio::{
    InputDeviceInfo, MicHealthStatus, MicLevelSnapshot, MicPermissionStatus, rms_to_dbfs,
};
use lexvox_hotkey::{HotkeyDiagnostics, ProbeVerdict, SyntheticFnTestReport, TriggerKey};
use lexvox_inject::PermissionStatus;
use lexvox_lexicon::{LEXICON_LICENSE, LEXICON_SOURCE_COMMIT, LEXICON_SOURCE_URL, LexiconStats};
use lexvox_models::{ModelDirs, Package, Reason, Row, Status};
use lexvox_store::{
    ActivationModeSetting, AppConfig, AuditRecord, BiasStrength, CacheEntry, CacheUsage,
    FloatingDisplayMode, ImportMode, InjectionMode, LexiconScope, LogLevel, NumberNormMode,
    SpokenPolishStrength, StoreDirs, TriggerKeySetting, UserLexiconEntry, format_bytes,
    resolve_cache_dir,
};
use std::path::PathBuf;

pub const SETTINGS_SIZE: [f32; 2] = [960.0, 660.0];
pub const SETTINGS_MIN_SIZE: [f32; 2] = [800.0, 540.0];

/// 将设置窗期望尺寸与位置严格夹取到当前屏幕可见区域内（P2，避让顶部菜单栏与底部 Dock，防止四角裁切）。
pub fn clamp_settings_geometry(
    desired_size: [f32; 2],
    desired_pos: Option<[f32; 2]>,
    screen: (f32, f32),
) -> ([f32; 2], Option<[f32; 2]>) {
    let (sw, sh) = (screen.0.max(640.0), screen.1.max(480.0));
    let dock_clearance = 108.0_f32;
    let top_clearance = 36.0_f32;
    let max_w = (sw - 32.0).max(600.0);
    let max_h = (sh - top_clearance - dock_clearance).max(460.0);
    let min_w = SETTINGS_MIN_SIZE[0].min(max_w);
    let min_h = SETTINGS_MIN_SIZE[1].min(max_h);
    let w = desired_size[0].clamp(min_w, max_w);
    let h = desired_size[1].clamp(min_h, max_h);
    let max_y = (sh - h - dock_clearance).max(top_clearance);
    let pos = Some(match desired_pos {
        Some([x, y]) => [
            x.clamp(12.0, (sw - w - 12.0).max(12.0)),
            y.clamp(top_clearance, max_y),
        ],
        None => [
            ((sw - w) * 0.5).max(12.0),
            (top_clearance + ((sh - top_clearance - dock_clearance - h) * 0.5).max(0.0))
                .clamp(top_clearance, max_y),
        ],
    });
    ([w, h], pos)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    General,
    #[default]
    Listen,
    Models,
    Lexicon,
    Input,
    Duration,
    Cache,
    Advanced,
    About,
}

impl Tab {
    pub fn from_cli_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "general" | "通用" => Some(Self::General),
            "listen" | "聆听" => Some(Self::Listen),
            "models" | "model" | "模型" => Some(Self::Models),
            "lexicon" | "词表" => Some(Self::Lexicon),
            "input" | "输入" => Some(Self::Input),
            "duration" | "时长" => Some(Self::Duration),
            "cache" | "history" | "缓存" => Some(Self::Cache),
            "advanced" | "高级" => Some(Self::Advanced),
            "about" | "关于" => Some(Self::About),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Listen => "聆听",
            Self::Models => "识别与模型",
            Self::Lexicon => "词表",
            Self::Input => "输入与上屏",
            Self::Duration => "录音时长",
            Self::Cache => "缓存与历史",
            Self::Advanced => "高级",
            Self::About => "关于",
        }
    }

    pub fn glyph(self) -> Glyph {
        match self {
            Self::General => Glyph::General,
            Self::Listen => Glyph::Listen,
            Self::Models => Glyph::Models,
            Self::Lexicon => Glyph::Lexicon,
            Self::Input => Glyph::Input,
            Self::Duration => Glyph::Duration,
            Self::Cache => Glyph::Cache,
            Self::Advanced => Glyph::Advanced,
            Self::About => Glyph::About,
        }
    }
}

const NAV_GROUPS: [(&str, &[Tab]); 3] = [
    ("基本设置", &[Tab::General, Tab::Listen]),
    ("识别与输入", &[Tab::Models, Tab::Lexicon, Tab::Input]),
    (
        "录音与系统",
        &[Tab::Duration, Tab::Cache, Tab::Advanced, Tab::About],
    ),
];

/// 设置页向 `Shell` 发出的真实后端执行动作。
#[derive(Clone, Debug)]
pub enum SettingAction {
    // 通用与权限
    SetLaunchAtLogin(bool),
    RefreshPermissions,
    RequestMicrophonePermission,
    DismissActiveNotice,
    RequestInputMonitoringPermission,
    RequestAccessibilityPermission,
    OpenSystemSettings(SystemSettingsPane),
    // 聆听
    StartKeyboardProbe,
    CancelKeyboardProbe,
    SwitchToFallbackKey,
    SwitchPrimaryTo(TriggerKeySetting),
    SaveTriggerKeys,
    SaveTriggerConfig,
    RefreshInputDevices,
    SaveMicDevice,
    ToggleMicMonitor,
    SaveChimeAndFloating,
    SimulateTriggerTap,
    ClearPendingQueue,
    // 模型
    OpenModelFolder,
    RescanModels,
    ActivateModel { pkg: Package, builtin: bool },
    SaveDefaultLang,
    SaveAutoParagraph,
    SaveBiasStrength,
    // 词表
    SaveLexiconConfig,
    UpsertUserTerm { id: Option<String>, entry: UserLexiconEntry },
    ToggleUserTerm { id: String, enabled: bool },
    SetUserTermWeight { id: String, weight: f32 },
    RemoveUserTerm(String),
    AddBlacklist { source: String, target: Option<String>, reason: Option<String> },
    RemoveBlacklist { source: String, target: Option<String> },
    PickLexiconImportPath,
    PickLexiconExportPath,
    ImportLexicon { path: PathBuf, is_json: bool, mode: ImportMode },
    ExportLexicon { path: PathBuf, is_json: bool },
    // 输入与上屏
    SaveInjectionConfig,
    // 录音时长
    SaveDurationConfig,
    // 缓存与历史
    SaveCacheConfig,
    ApplyCacheDir(PathBuf),
    PickCacheDir,
    OpenCacheDir,
    RunCacheCleanup,
    DeleteCacheEntry(String),
    ClearAllCache,
    SaveHistoryConfig,
    ReloadAuditHistory,
    DeleteAuditRecord(u64),
    ClearAllHistory,
    // 高级
    SaveEngineLowCpu,
    SaveEngineThreads,
    SaveLogLevel,
    PickDiagExportPath,
    ExportDiagnosticLog(PathBuf),
    RunSyntheticFnSelfTest { dispatch_to_pipeline: bool },
    CopyDiagnosticSummary,
    CopyTccResetCommand,
    OpenLogsFolder,
    SaveHookConfig,
    PickHookPath,
}

/// 设置窗 UI 临时编辑状态（非持久化表单缓冲与二次确认态）。
pub struct SettingsUiState {
    pub editing_keybind: bool,
    pub show_sector_picker: bool,
    pub editing_term_id: Option<String>,
    pub term_input: String,
    pub term_aliases_input: String,
    pub term_weight: f32,
    pub term_scope_sector: String,
    pub term_enabled: bool,
    pub alias_canonical_input: String,
    pub alias_readings_input: String,
    pub blacklist_source_input: String,
    pub blacklist_target_input: String,
    pub import_export_path: String,
    pub import_format_json: bool,
    pub import_replace_mode: bool,
    pub lexicon_feedback: Option<(bool, String)>,
    pub cache_dir_input: String,
    pub cache_feedback: Option<(bool, String)>,
    pub confirm_clear_cache: bool,
    pub history_search: String,
    pub expanded_audit_id: Option<u64>,
    pub confirm_clear_history: bool,
    pub diag_export_path: String,
    pub diag_feedback: Option<(bool, String)>,
    pub hook_path_input: String,
    pub confirm_clear_audit_in_adv: bool,
    pub general_feedback: Option<(bool, String)>,
}

impl SettingsUiState {
    pub fn new(store_dirs: &StoreDirs, cfg: &AppConfig) -> Self {
        let default_lex_path = store_dirs.lexicon_dir().join("lexvox-lexicon-export.json");
        let default_cache_dir = resolve_cache_dir(store_dirs, &cfg.cache);
        let default_diag_path = store_dirs.logs_dir().join("lexvox-diagnostic-export.txt");
        Self {
            editing_keybind: false,
            show_sector_picker: false,
            editing_term_id: None,
            term_input: String::new(),
            term_aliases_input: String::new(),
            term_weight: 1.8,
            term_scope_sector: String::new(),
            term_enabled: true,
            alias_canonical_input: String::new(),
            alias_readings_input: String::new(),
            blacklist_source_input: String::new(),
            blacklist_target_input: String::new(),
            import_export_path: default_lex_path.display().to_string(),
            import_format_json: true,
            import_replace_mode: false,
            lexicon_feedback: None,
            cache_dir_input: default_cache_dir.display().to_string(),
            cache_feedback: None,
            confirm_clear_cache: false,
            history_search: String::new(),
            expanded_audit_id: None,
            confirm_clear_history: false,
            diag_export_path: default_diag_path.display().to_string(),
            diag_feedback: None,
            hook_path_input: cfg.advanced.hook_path.clone(),
            confirm_clear_audit_in_adv: false,
            general_feedback: None,
        }
    }
}

pub struct SettingsModel<'a> {
    pub tab: &'a mut Tab,
    pub config: &'a mut AppConfig,
    pub ui_state: &'a mut SettingsUiState,
    pub store_dirs: &'a StoreDirs,
    pub dirs: &'a ModelDirs,
    pub rows: &'a [Row],
    pub scanning: bool,
    pub model_loading: bool,
    pub message: &'a str,
    pub config_recovery_notice: &'a str,
    pub textures: &'a BrandTextures,
    pub voice_state: &'a mut VoiceState,
    pub anim: &'a mut VoiceAnimConfig,
    pub elapsed_secs: f64,
    pub active_model_id: Option<&'a str>,
    pub active_model_label: &'a str,
    pub active_model_builtin: Option<bool>,
    pub hotkey_status_text: &'a str,
    pub hotkey_diagnostics: &'a HotkeyDiagnostics,
    pub last_sm_transition: &'a str,
    pub last_self_test: Option<&'a SyntheticFnTestReport>,
    pub captured_target_summary: &'a str,
    pub streaming_revision_count: u64,
    pub streaming_retyped_chars: usize,
    pub hotkey_to_listening_ms: Option<f64>,
    pub caret_anchor_summary: &'a str,
    pub stream_guard_notice: Option<&'a str>,
    pub dismissed_errors: &'a [String],
    /// 设置窗在前台打开时承接浮窗路由过来的活跃错误/告警横幅（P2，避免浮窗压顶）。
    pub active_notice: Option<(String, String, bool, Option<SystemSettingsPane>)>,
    pub audio_status_text: &'a str,
    pub mic_permission: MicPermissionStatus,
    pub input_monitoring_trusted: bool,
    pub accessibility_permission: &'a PermissionStatus,
    pub mic_health: &'a MicHealthStatus,
    pub mic_monitor_snapshot: &'a MicLevelSnapshot,
    pub live_audio_level: f32,
    pub bundle_id: &'a str,
    pub app_cdhash: &'a str,
    pub multi_copy_warning: Option<&'a str>,
    pub exe_path: &'a str,
    pub input_devices: &'a [InputDeviceInfo],
    pub pending_queue_len: usize,
    pub live_pipeline_active: bool,
    pub probe_active: bool,
    pub probe_remaining_ms: u64,
    pub probe_verdict: Option<&'a ProbeVerdict>,
    pub lexicon_stats: &'a LexiconStats,
    pub all_sectors: &'a [String],
    pub user_entries: &'a [UserLexiconEntry],
    pub blacklist: &'a [lexvox_store::BlacklistEntry],
    pub cache_usage: CacheUsage,
    pub cache_entries: &'a [CacheEntry],
    pub audit_records: &'a [AuditRecord],
}

pub fn show(ctx: &egui::Context, model: &mut SettingsModel<'_>) -> Vec<SettingAction> {
    let mut actions = Vec::new();

    if (*model.tab == Tab::Listen && model.voice_state.is_animated())
        || model.probe_active
        || (matches!(*model.tab, Tab::Listen | Tab::Advanced)
            && (model.mic_monitor_snapshot.running || model.live_pipeline_active))
    {
        ctx.request_repaint_after(model.anim.frame_interval());
    }

    let ready_count = model
        .rows
        .iter()
        .filter(|r| matches!(r.status, Status::Ready(_)))
        .count();

    egui::SidePanel::left("lexvox-sidebar")
        .resizable(false)
        .exact_width(theme::SIDEBAR_WIDTH)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(theme::BG_SIDEBAR)
                .inner_margin(Margin::symmetric(14, 20)),
        )
        .show(ctx, |ui| {
            let panel_rect = ui.max_rect().expand2(Vec2::new(14.0, 20.0));
            ui.painter().line_segment(
                [panel_rect.right_top(), panel_rect.right_bottom()],
                Stroke::new(1.0, theme::BORDER_LINE),
            );

            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.add(
                    egui::Image::new(&model.textures.mascot_a).fit_to_exact_size(Vec2::splat(42.0)),
                );
                ui.vertical(|ui| {
                    ui.add_space(2.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(theme::text_semibold(
                        "法锤语音输入法",
                        15.0,
                        theme::TEXT_PRIMARY,
                    ));
                    ui.label(theme::text_medium("LexVox", 12.5, theme::TEXT_SECONDARY));
                });
            });

            ui.add_space(10.0);

            let footer_height = 68.0;
            let nav_height = (ui.available_height() - footer_height).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(nav_height)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (g_idx, (group_title, tabs)) in NAV_GROUPS.iter().enumerate() {
                        ui.add_space(if g_idx == 0 { 6.0 } else { 14.0 });
                        ui.horizontal(|ui| {
                            ui.add_space(10.0);
                            ui.label(theme::text_medium(
                                *group_title,
                                theme::FONT_MICRO,
                                theme::TEXT_MUTED,
                            ));
                        });
                        ui.add_space(4.0);
                        for &tab in *tabs {
                            if sidebar_nav_item(ui, tab, *model.tab == tab).clicked() {
                                *model.tab = tab;
                            }
                        }
                    }
                });

            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    theme::paint_glyph(
                        ui.painter(),
                        icon_rect,
                        Glyph::Shield,
                        theme::STATUS_GOOD_FG,
                    );
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(theme::text_medium(
                            "全本地识别",
                            theme::FONT_CONTROL,
                            theme::TEXT_PRIMARY,
                        ));
                        let sub = if !model.active_model_label.is_empty() {
                            model.active_model_label.to_owned()
                        } else if model.model_loading {
                            "正在加载模型…".to_owned()
                        } else if ready_count > 0 {
                            format!("已发现 {ready_count} 个可用模型")
                        } else {
                            "未发现可用模型包".to_owned()
                        };
                        ui.label(theme::text_regular(sub, 11.0, theme::TEXT_SECONDARY));
                    });
                });
                ui.add_space(10.0);
                let (sep, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                ui.painter().line_segment(
                    [sep.left_center(), sep.right_center()],
                    Stroke::new(1.0, theme::BORDER_LINE),
                );
            });
        });

    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(theme::BG_MAIN)
                .inner_margin(Margin {
                    left: 36,
                    right: 36,
                    top: 26,
                    bottom: 24,
                }),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::text_semibold(
                    model.tab.title(),
                    theme::FONT_PAGE_TITLE,
                    theme::TEXT_PRIMARY,
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if matches!(*model.tab, Tab::Listen | Tab::Input) {
                        theme::tag_pill(
                            ui,
                            &format!("悬浮窗：{}", model.voice_state.label()),
                            model.voice_state.accent_color(),
                            theme::BG_PANEL_SUBTLE,
                        );
                    }
                });
            });
            if !model.config_recovery_notice.is_empty() {
                ui.add_space(10.0);
                notice_banner(
                    ui,
                    model.config_recovery_notice,
                    theme::STATUS_WARN_FG,
                    theme::STATUS_WARN_BG,
                );
            }
            if let Some((badge, body, is_error, pane)) = &model.active_notice {
                ui.add_space(10.0);
                let (bg, fg) = if *is_error {
                    (theme::STATUS_BAD_BG, theme::STATUS_BAD_FG)
                } else {
                    (theme::STATUS_WARN_BG, theme::STATUS_WARN_FG)
                };
                theme::notice_frame(bg, fg).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        theme::tag_pill(ui, badge, fg, theme::BG_MAIN);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::compact_button(ui, "× 关闭", false, true).clicked() {
                                actions.push(SettingAction::DismissActiveNotice);
                            }
                            if let Some(target_pane) = pane
                                && theme::compact_button(ui, "前往系统设置", true, true).clicked()
                            {
                                actions.push(SettingAction::OpenSystemSettings(*target_pane));
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(theme::text_regular(body, theme::FONT_CAPTION, fg)).wrap(),
                    );
                });
            }
            ui.add_space(14.0);

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match *model.tab {
                        Tab::General => page_general(ui, model, ready_count, &mut actions),
                        Tab::Listen => page_listen(ui, model, &mut actions),
                        Tab::Models => page_models(ui, model, &mut actions),
                        Tab::Lexicon => page_lexicon(ui, model, &mut actions),
                        Tab::Input => page_input(ui, model, &mut actions),
                        Tab::Duration => page_duration(ui, model, &mut actions),
                        Tab::Cache => page_cache(ui, model, &mut actions),
                        Tab::Advanced => page_advanced(ui, model, &mut actions),
                        Tab::About => page_about(ui, model),
                    }
                    ui.add_space(16.0);
                });
        });

    actions
}

fn sidebar_nav_item(ui: &mut egui::Ui, tab: Tab, selected: bool) -> egui::Response {
    let desired = Vec2::new(ui.available_width(), 35.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = response.hovered();

    let fill = if selected {
        theme::BG_NAV_ACTIVE
    } else if hovered {
        theme::BG_NAV_HOVER
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
    }

    let icon_color = if selected {
        theme::TEXT_NAV_ACTIVE
    } else {
        theme::TEXT_NAV_ICON
    };
    let text_color = if selected {
        theme::TEXT_NAV_ACTIVE
    } else {
        theme::TEXT_NAV_IDLE
    };
    let font = if selected {
        theme::font_medium(theme::FONT_BODY)
    } else {
        theme::font_regular(theme::FONT_BODY)
    };

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.min.x + 20.0, rect.center().y),
        Vec2::splat(16.0),
    );
    theme::paint_glyph(ui.painter(), icon_rect, tab.glyph(), icon_color);

    let galley = ui
        .painter()
        .layout_no_wrap(tab.title().to_owned(), font, text_color);
    let text_pos = Pos2::new(rect.min.x + 38.0, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(text_pos, galley, text_color);

    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn section_heading(ui: &mut egui::Ui, title: &str) {
    ui.add_space(18.0);
    ui.label(theme::text_semibold(
        title,
        theme::FONT_SECTION_TITLE,
        theme::TEXT_PRIMARY,
    ));
    ui.add_space(8.0);
}

fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        content(ui);
    });
}

fn row_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_center(), rect.right_center()],
        Stroke::new(1.0, theme::BORDER_ROW),
    );
}

fn setting_row(
    ui: &mut egui::Ui,
    title: &str,
    sub: Option<&str>,
    control: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .inner_margin(Margin::symmetric(18, 12))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.horizontal(|ui| {
                ui.set_width(width);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.set_max_width((width - 260.0).max(200.0));
                    ui.label(theme::text_medium(
                        title,
                        theme::FONT_BODY,
                        theme::TEXT_PRIMARY,
                    ));
                    if let Some(desc) = sub {
                        ui.add(
                            egui::Label::new(theme::text_regular(
                                desc,
                                theme::FONT_CAPTION,
                                theme::TEXT_SECONDARY,
                            ))
                            .wrap(),
                        );
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    control(ui);
                });
            });
        });
}

fn notice_banner(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    theme::notice_frame(bg, fg).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(egui::Label::new(theme::text_regular(text, theme::FONT_CONTROL, fg)).wrap());
    });
}

// ============================================================================
// 1. 通用页
// ============================================================================
fn page_general(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    ready_count: usize,
    actions: &mut Vec<SettingAction>,
) {
    ui.label(theme::text_semibold(
        "启动与显示",
        theme::FONT_SECTION_TITLE,
        theme::TEXT_PRIMARY,
    ));
    ui.add_space(8.0);
    card(ui, |ui| {
        let launch_sub = if cfg!(windows) {
            "登录后自动在后台运行（写入当前用户 HKCU Run 注册表项）。"
        } else {
            "登录后自动在后台运行（写入 ~/Library/LaunchAgents/com.lexvox.app.plist）。"
        };
        setting_row(ui, "开机启动", Some(launch_sub), |ui| {
            let mut enabled = model.config.general.launch_at_login;
            if theme::toggle_switch(ui, &mut enabled).changed() {
                model.config.general.launch_at_login = enabled;
                actions.push(SettingAction::SetLaunchAtLogin(enabled));
            }
        });
        row_divider(ui);
        setting_row(
            ui,
            "界面语言",
            Some("v1 随系统简体中文显示。"),
            |ui| {
                theme::value_chip(ui, "跟随系统（简体中文）");
            },
        );
    });

    if let Some((ok, msg)) = &model.ui_state.general_feedback {
        ui.add_space(8.0);
        notice_banner(
            ui,
            msg,
            if *ok {
                theme::STATUS_GOOD_FG
            } else {
                theme::STATUS_BAD_FG
            },
            if *ok {
                theme::STATUS_GOOD_BG
            } else {
                theme::STATUS_BAD_BG
            },
        );
    }

    section_heading(ui, "系统权限（实机语音与全局热键必需）");
    card(ui, |ui| {
        let (mic_fg, mic_bg) = match model.mic_permission {
            MicPermissionStatus::Authorized => (theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG),
            MicPermissionStatus::Denied | MicPermissionStatus::Restricted => {
                (theme::STATUS_BAD_FG, theme::STATUS_BAD_BG)
            }
            _ => (theme::STATUS_WARN_FG, theme::STATUS_WARN_BG),
        };
        setting_row(
            ui,
            "1. 麦克风权限（Privacy_Microphone）",
            Some("用于 CoreAudio / cpal 实时采集语音；未授权时无法录音。首次启动会自动向系统申请。"),
            |ui| {
                if theme::action_button(ui, "打开系统设置", None, false, true).clicked() {
                    actions.push(SettingAction::OpenSystemSettings(
                        SystemSettingsPane::Microphone,
                    ));
                }
                if !matches!(
                    model.mic_permission,
                    MicPermissionStatus::Authorized | MicPermissionStatus::Unknown
                ) && theme::compact_button(ui, "请求授权", true, true).clicked()
                {
                    actions.push(SettingAction::RequestMicrophonePermission);
                }
                theme::tag_pill(ui, model.mic_permission.label(), mic_fg, mic_bg);
            },
        );
        row_divider(ui);

        let listen_ok = model.input_monitoring_trusted;
        let (im_label, im_fg, im_bg) = if listen_ok {
            ("已授权", theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG)
        } else {
            ("未授权", theme::STATUS_BAD_FG, theme::STATUS_BAD_BG)
        };
        let im_sub = if cfg!(windows) {
            "Windows 通过低级键盘钩子直接监听，无需单独输入监控授权。"
        } else {
            "CGEventTap 监听全局 Fn / Option + Space 触发键必需；缺失时按 Fn 无反应。"
        };
        setting_row(ui, "2. 输入监控权限（Privacy_ListenEvent）", Some(im_sub), |ui| {
            if theme::action_button(ui, "打开系统设置", None, false, true).clicked() {
                actions.push(SettingAction::OpenSystemSettings(
                    SystemSettingsPane::InputMonitoring,
                ));
            }
            if !cfg!(windows)
                && !listen_ok
                && theme::compact_button(ui, "请求授权", true, true).clicked()
            {
                actions.push(SettingAction::RequestInputMonitoringPermission);
            }
            theme::tag_pill(ui, im_label, im_fg, im_bg);
        });
        row_divider(ui);

        let ax_granted = model.accessibility_permission.is_granted();
        let (ax_label, ax_fg, ax_bg) = if ax_granted {
            ("已授权", theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG)
        } else {
            ("未授权", theme::STATUS_BAD_FG, theme::STATUS_BAD_BG)
        };
        let ax_sub = if cfg!(windows) {
            "Windows 无需辅助功能授权；向管理员窗口上屏受 UIPI 限制时会提示并落历史。"
        } else {
            "用于 CGEventPost 逐句合成键入上屏；未授权时定稿降级暂存剪贴板。"
        };
        setting_row(
            ui,
            "3. 辅助功能权限（Privacy_Accessibility）",
            Some(ax_sub),
            |ui| {
                if theme::action_button(ui, "打开系统设置", None, false, true).clicked() {
                    actions.push(SettingAction::OpenSystemSettings(
                        SystemSettingsPane::Accessibility,
                    ));
                }
                if !cfg!(windows)
                    && !ax_granted
                    && theme::compact_button(ui, "请求授权", true, true).clicked()
                {
                    actions.push(SettingAction::RequestAccessibilityPermission);
                }
                theme::tag_pill(ui, ax_label, ax_fg, ax_bg);
            },
        );
        row_divider(ui);

        let tap_ok = model.hotkey_diagnostics.simulated_only
            || model.hotkey_diagnostics.is_effectively_active();
        let (tap_fg, tap_bg) = if tap_ok {
            (theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG)
        } else {
            (theme::STATUS_BAD_FG, theme::STATUS_BAD_BG)
        };
        let tap_sub = model
            .hotkey_diagnostics
            .last_error
            .as_deref()
            .unwrap_or(model.hotkey_status_text);
        setting_row(ui, "全局热键监听状态", Some(tap_sub), |ui| {
            if theme::compact_button(ui, "打开诊断", false, true).clicked() {
                *model.tab = Tab::Advanced;
            }
            if theme::action_button(ui, "刷新并重连热键", None, false, true).clicked() {
                actions.push(SettingAction::RefreshPermissions);
            }
            theme::tag_pill(ui, model.hotkey_diagnostics.tap_state_label(), tap_fg, tap_bg);
        });
    });
    if !cfg!(windows) {
        ui.add_space(8.0);
        notice_banner(
            ui,
            "提示：切回本窗口时会自动复检权限并尝试重连热键监听。当前安装包使用本地 ad-hoc 签名，若重装/升级新版后系统设置仍勾选旧条目但此处显示「未授权」，请在「输入监控 / 辅助功能」列表中选中 LexVox 点「−」移除再重新勾选，并从托盘退出重启 LexVox。",
            theme::TEXT_SECONDARY,
            theme::BG_PANEL_SUBTLE,
        );
    }

    section_heading(ui, "当前环境");
    card(ui, |ui| {
        let key_desc = if cfg!(windows) {
            "Windows 默认主键 Right Ctrl，备用 Ctrl + Space。"
        } else {
            "macOS 默认主键 Fn / Globe，第三方键盘可一键切换 Option + Space。"
        };
        setting_row(ui, "触发键", Some(key_desc), |ui| {
            if theme::action_button(ui, "更改触发键", None, false, true).clicked() {
                *model.tab = Tab::Listen;
            }
            theme::keycap(ui, model.config.listen.primary_key.label());
        });
        row_divider(ui);
        let model_desc = if !model.active_model_label.is_empty() {
            format!(
                "当前活动模型：{}（已发现 {} 个可用模型，单活动模型常驻）。",
                model.active_model_label, ready_count
            )
        } else if ready_count > 0 {
            format!("已发现 {ready_count} 个校验通过的模型包，正在后台加载。")
        } else {
            "尚未发现可用模型包，可前往「识别与模型」打开模型文件夹放入模型。".to_owned()
        };
        setting_row(ui, "识别模型", Some(&model_desc), |ui| {
            if theme::action_button(ui, "管理模型", None, false, true).clicked() {
                *model.tab = Tab::Models;
            }
        });
    });
}

// ============================================================================
// 2. 聆听页
// ============================================================================
fn page_listen(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    let platform_label = if cfg!(windows) { "Windows" } else { "macOS" };
    let mode_headline = match model.config.listen.activation_mode {
        ActivationModeSetting::PushToTalk => "按住说话，松开停止",
        ActivationModeSetting::Toggle => "点按开始，再点停止",
        ActivationModeSetting::HoldOrToggle => "短按锁定，长按松手停",
    };
    let test_badge = if model.probe_active {
        format!(
            "检测中（请按触发键，剩 {} 秒）",
            model.probe_remaining_ms.div_ceil(1000)
        )
    } else if model.config.listen.keyboard_tested {
        "键盘检测已通过".to_owned()
    } else {
        "待检测触发键".to_owned()
    };

    // Hero 引导区（C 稿扶耳机引导图）
    theme::hero_frame().show(ui, |ui| {
        let width = ui.available_width();
        ui.horizontal(|ui| {
            ui.set_width(width);
            ui.vertical(|ui| {
                ui.set_max_width((width - 170.0).max(260.0));
                ui.label(theme::text_regular(
                    format!("{platform_label} 触发键 · {test_badge}"),
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    theme::keycap(ui, model.config.listen.primary_key.label());
                    ui.add_space(4.0);
                    ui.label(theme::text_semibold(
                        mode_headline,
                        17.0,
                        theme::TEXT_PRIMARY,
                    ));
                });
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    if model.probe_active {
                        if theme::action_button(ui, "取消检测", None, false, true).clicked() {
                            actions.push(SettingAction::CancelKeyboardProbe);
                        }
                    } else if theme::action_button(ui, "测试触发键", None, true, true).clicked() {
                        actions.push(SettingAction::StartKeyboardProbe);
                    }
                    let edit_label = if model.ui_state.editing_keybind {
                        "收起改键"
                    } else {
                        "更改按键"
                    };
                    if theme::action_button(ui, edit_label, None, false, true).clicked() {
                        model.ui_state.editing_keybind = !model.ui_state.editing_keybind;
                    }
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::Image::new(&model.textures.guide_c).fit_to_exact_size(Vec2::splat(92.0)),
                );
                let (wave_rect, _) =
                    ui.allocate_exact_size(Vec2::new(60.0, 40.0), Sense::hover());
                let pattern = [6.0, 12.0, 20.0, 14.0, 28.0, 18.0, 10.0, 22.0, 14.0];
                let cy = wave_rect.center().y;
                for (i, h) in pattern.into_iter().enumerate() {
                    let x = wave_rect.min.x + i as f32 * 6.0;
                    let r = Rect::from_min_size(Pos2::new(x, cy - h * 0.5), Vec2::new(3.0, h));
                    ui.painter().rect_filled(r, 1.5, theme::HERO_WAVE_BAR);
                }
            });
        });
    });

    // P1 统一单页权限清单（严格按：麦克风 → 辅助功能 → 输入监控 排序，实时状态 + 明确影响 + 一键深链 + 旧 CDHash 残留指引）
    if !cfg!(windows) {
        ui.add_space(12.0);
        let mic_ok = model.mic_permission == MicPermissionStatus::Authorized;
        let ax_ok = model.accessibility_permission.is_granted();
        let im_ok = model.input_monitoring_trusted;
        let all_three_ok = mic_ok && ax_ok && im_ok;
        let stale_cdhash_suspected =
            (model.hotkey_diagnostics.tap_created && !im_ok) || (mic_ok && (!ax_ok || !im_ok));

        ui.label(theme::text_semibold(
            "系统权限清单（三步一次就绪）",
            theme::FONT_BODY,
            theme::TEXT_PRIMARY,
        ));
        ui.add_space(6.0);
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if all_three_ok {
                    theme::tag_pill(ui, "三项权限已全部就绪", theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG);
                } else {
                    theme::tag_pill(ui, "仍有权限待勾选", theme::STATUS_WARN_FG, theme::STATUS_WARN_BG);
                }
                ui.label(theme::text_regular(
                    "按顺序确认以下三项即可全链路使用；ad-hoc 签名升级新版本后系统会重验签名。",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
                if theme::compact_button(ui, "刷新状态", false, true).clicked() {
                    actions.push(SettingAction::RefreshPermissions);
                }
            });
            ui.add_space(8.0);

            // 1. 麦克风
            setting_row(
                ui,
                "1. 麦克风权限",
                Some("未授权影响：按触发键无法采集人声，语音识别将立即报错。"),
                |ui| {
                    ui.horizontal(|ui| {
                        let (lbl, fg, bg) = if mic_ok {
                            ("已授权", theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG)
                        } else {
                            (model.mic_permission.label(), theme::STATUS_BAD_FG, theme::STATUS_BAD_BG)
                        };
                        theme::tag_pill(ui, lbl, fg, bg);
                        if !mic_ok {
                            if model.mic_permission == MicPermissionStatus::NotDetermined
                                && theme::compact_button(ui, "请求权限", true, true).clicked()
                            {
                                actions.push(SettingAction::RequestMicrophonePermission);
                            }
                            if theme::compact_button(ui, "打开麦克风设置", false, true).clicked() {
                                actions.push(SettingAction::OpenSystemSettings(
                                    SystemSettingsPane::Microphone,
                                ));
                            }
                        }
                    });
                },
            );
            row_divider(ui);

            // 2. 辅助功能
            setting_row(
                ui,
                "2. 辅助功能权限",
                Some("未授权影响：无法向目标输入框光标处流式直入文字，定稿后将降级暂存剪贴板。"),
                |ui| {
                    ui.horizontal(|ui| {
                        let (lbl, fg, bg) = if ax_ok {
                            ("已授权", theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG)
                        } else {
                            ("未授权", theme::STATUS_BAD_FG, theme::STATUS_BAD_BG)
                        };
                        theme::tag_pill(ui, lbl, fg, bg);
                        if !ax_ok
                            && theme::compact_button(ui, "登记并打开辅助功能", true, true)
                                .clicked()
                        {
                            actions.push(SettingAction::RequestAccessibilityPermission);
                            actions.push(SettingAction::OpenSystemSettings(
                                SystemSettingsPane::Accessibility,
                            ));
                        }
                    });
                },
            );
            row_divider(ui);

            // 3. 输入监控
            setting_row(
                ui,
                "3. 输入监控权限",
                Some("未授权影响：在其他应用中按 Fn / 备用键会被系统拦截，全局热键无响应。"),
                |ui| {
                    ui.horizontal(|ui| {
                        let (lbl, fg, bg) = if im_ok {
                            ("已授权", theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG)
                        } else if model.hotkey_diagnostics.tap_created {
                            ("疑似旧签名残留", theme::STATUS_WARN_FG, theme::STATUS_WARN_BG)
                        } else {
                            ("未授权", theme::STATUS_BAD_FG, theme::STATUS_BAD_BG)
                        };
                        theme::tag_pill(ui, lbl, fg, bg);
                        if !im_ok
                            && theme::compact_button(ui, "打开输入监控设置", true, true).clicked()
                        {
                            actions.push(SettingAction::RequestInputMonitoringPermission);
                            actions.push(SettingAction::OpenSystemSettings(
                                SystemSettingsPane::InputMonitoring,
                            ));
                        }
                    });
                },
            );

            // 识别旧 CDHash 残留状态并给出完整换行分步指引（绝不截断）
            if stale_cdhash_suspected {
                ui.add_space(8.0);
                theme::notice_frame(theme::STATUS_WARN_BG, theme::STATUS_WARN_FG).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(theme::text_semibold(
                            "升级覆盖后若系统列表已勾选仍报未授权（旧版 CDHash 残留）：",
                            theme::FONT_CAPTION,
                            theme::STATUS_WARN_FG,
                        ))
                        .wrap(),
                    );
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(theme::text_regular(
                            "① 在「辅助功能 / 输入监控」列表中选中旧的「LexVox」条目，点左下角「−」彻底移除；\n② 点「＋」重新添加「应用程序 → LexVox.app」并保持勾选；\n③ 完全退出并重新启动 LexVox 即可生效。",
                            theme::FONT_CAPTION,
                            theme::TEXT_PRIMARY,
                        ))
                        .wrap(),
                    );
                });
            }
        });
    }

    // 首次启动键盘检测引导与探测结果反馈（spec §2.3 第 2 点）
    match model.probe_verdict {
        Some(ProbeVerdict::Passed { key }) => {
            ui.add_space(10.0);
            notice_banner(
                ui,
                &format!("触发键 {} 检测通过，系统已正常收到按键事件。", key.label()),
                theme::STATUS_GOOD_FG,
                theme::STATUS_GOOD_BG,
            );
        }
        Some(ProbeVerdict::FnLockSuspected { fallback }) => {
            ui.add_space(10.0);
            theme::notice_frame(theme::STATUS_WARN_BG, theme::STATUS_WARN_FG).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::text_regular(
                        format!(
                            "检测到 F1–F12 功能键而未收到 Fn，疑似开启了 Fn 锁定。可关闭锁定或一键改用 {}。",
                            fallback.label()
                        ),
                        theme::FONT_CONTROL,
                        theme::STATUS_WARN_FG,
                    ));
                    if theme::action_button(
                        ui,
                        &format!("一键改用 {}", fallback.label()),
                        None,
                        true,
                        true,
                    )
                    .clicked()
                    {
                        actions.push(SettingAction::SwitchToFallbackKey);
                    }
                });
            });
        }
        Some(ProbeVerdict::NoEventFallbackRecommended { fallback, reason }) => {
            ui.add_space(10.0);
            theme::notice_frame(theme::STATUS_BAD_BG, theme::STATUS_BAD_FG).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::text_regular(
                        reason,
                        theme::FONT_CONTROL,
                        theme::STATUS_BAD_FG,
                    ));
                    if theme::action_button(
                        ui,
                        &format!("一键改用 {}", fallback.label()),
                        None,
                        true,
                        true,
                    )
                    .clicked()
                    {
                        actions.push(SettingAction::SwitchToFallbackKey);
                    }
                });
            });
        }
        Some(ProbeVerdict::Pending) => {
            ui.add_space(10.0);
            notice_banner(
                ui,
                &format!(
                    "请现在按下 {}……若 5 秒内未收到事件（第三方键盘固件拦截 Fn 或尚未授予辅助功能权限），将自动提示一键切换备用键。",
                    model.config.listen.primary_key.label()
                ),
                theme::STATUS_WARN_FG,
                theme::STATUS_WARN_BG,
            );
        }
        None if !model.config.listen.keyboard_tested => {
            ui.add_space(10.0);
            theme::notice_frame(theme::STATUS_WARN_BG, theme::STATUS_WARN_FG).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let tip = if cfg!(windows) {
                        "首次使用建议先点「测试触发键」确认 Right Ctrl 响应正常。"
                    } else {
                        "首次使用建议点「测试触发键」检测 Fn；第三方外接键盘 Fn 无法被系统捕获时，可直接一键切至 Option + Space。"
                    };
                    ui.label(theme::text_regular(
                        tip,
                        theme::FONT_CONTROL,
                        theme::STATUS_WARN_FG,
                    ));
                    if !cfg!(windows)
                        && model.config.listen.primary_key == TriggerKeySetting::MacFn
                        && theme::compact_button(ui, "直接改用 Option + Space", false, true)
                            .clicked()
                    {
                        actions.push(SettingAction::SwitchToFallbackKey);
                    }
                });
            });
        }
        None => {}
    }

    // 展开的改键面板
    if model.ui_state.editing_keybind {
        ui.add_space(10.0);
        card(ui, |ui| {
            let presets = platform_trigger_key_settings();
            setting_row(
                ui,
                "主触发键",
                Some("修改后立即重新绑定平台全局键盘监听。"),
                |ui| {
                    for &preset in presets {
                        let selected = model.config.listen.primary_key == preset;
                        if theme::action_button(ui, preset.label(), None, selected, true).clicked()
                            && !selected
                        {
                            model.config.listen.primary_key = preset;
                            model.config.listen.keyboard_tested = false;
                            // 若主键与备用键相同，自动将备用键切到另一预设
                            if model.config.listen.fallback_key == preset
                                && let Some(&other) = presets.iter().find(|&&p| p != preset)
                            {
                                model.config.listen.fallback_key = other;
                            }
                            actions.push(SettingAction::SaveTriggerKeys);
                        }
                    }
                },
            );
            row_divider(ui);
            setting_row(
                ui,
                "备用触发键",
                Some("同时监听备用键，主键硬件无事件时无需改配置亦可直接触发。"),
                |ui| {
                    for &preset in presets {
                        let selected = model.config.listen.fallback_key == preset;
                        if theme::action_button(ui, preset.label(), None, selected, true).clicked()
                            && !selected
                        {
                            model.config.listen.fallback_key = preset;
                            actions.push(SettingAction::SaveTriggerKeys);
                        }
                    }
                },
            );
        });
    }

    section_heading(ui, "触发方式");
    card(ui, |ui| {
        let mode_desc = match model.config.listen.activation_mode {
            ActivationModeSetting::PushToTalk => "按住开始录音，松开即停止（50ms 防回弹宽限期）。",
            ActivationModeSetting::Toggle => "点按一次开始，再点按一次停止，适合长口述。",
            ActivationModeSetting::HoldOrToggle => "短按（< 判定时间）锁定录音，长按松手即停。",
        };
        setting_row(ui, "激活方式", Some(mode_desc), |ui| {
            if theme::segmented_control(
                ui,
                &mut model.config.listen.activation_mode,
                &[
                    (ActivationModeSetting::PushToTalk, "按住说话"),
                    (ActivationModeSetting::Toggle, "点按切换"),
                    (ActivationModeSetting::HoldOrToggle, "混合模式"),
                ],
            ) {
                actions.push(SettingAction::SaveTriggerConfig);
            }
        });
        if model.config.listen.activation_mode == ActivationModeSetting::HoldOrToggle {
            row_divider(ui);
            setting_row(
                ui,
                "长按判定时间",
                Some("按住达到此时长后松开即停录，短于此时长则进入锁定录音态（默认 300 毫秒）。"),
                |ui| {
                    ui.label(theme::text_regular(
                        "毫秒",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                    let resp = ui.add(
                        egui::DragValue::new(&mut model.config.listen.hold_threshold_ms)
                            .range(100..=1500)
                            .speed(10),
                    );
                    if resp.changed() {
                        actions.push(SettingAction::SaveTriggerConfig);
                    }
                },
            );
        }
    });

    section_heading(ui, "设备与提示");
    card(ui, |ui| {
        // 显式区分：无权限 / 无可用设备 / 设备启动失败 / 设备就绪
        let (mh_fg, mh_bg) = match model.mic_health {
            MicHealthStatus::Ready { .. } => (theme::STATUS_GOOD_FG, theme::STATUS_GOOD_BG),
            MicHealthStatus::PermissionRequired(MicPermissionStatus::NotDetermined) => {
                (theme::STATUS_WARN_FG, theme::STATUS_WARN_BG)
            }
            _ => (theme::STATUS_BAD_FG, theme::STATUS_BAD_BG),
        };
        setting_row(
            ui,
            "麦克风链路状态",
            Some(&model.mic_health.detail()),
            |ui| {
                match model.mic_health {
                    MicHealthStatus::PermissionRequired(MicPermissionStatus::NotDetermined) => {
                        if theme::compact_button(ui, "请求麦克风权限", true, true).clicked() {
                            actions.push(SettingAction::RequestMicrophonePermission);
                        }
                    }
                    MicHealthStatus::PermissionRequired(_) => {
                        if theme::compact_button(ui, "打开麦克风设置", true, true).clicked() {
                            actions.push(SettingAction::OpenSystemSettings(
                                SystemSettingsPane::Microphone,
                            ));
                        }
                    }
                    MicHealthStatus::NoInputDevice | MicHealthStatus::StreamFailed(_) => {
                        if theme::compact_button(ui, "重新检测设备", false, true).clicked() {
                            actions.push(SettingAction::RefreshInputDevices);
                        }
                    }
                    MicHealthStatus::Ready { .. } => {}
                }
                theme::tag_pill(ui, model.mic_health.short_label(), mh_fg, mh_bg);
            },
        );
        row_divider(ui);

        // 实时麦克风电平表（设置页试音 + 听写期间同步反映实时电平）
        let mon = model.mic_monitor_snapshot;
        let effective_rms = if model.live_pipeline_active {
            model.live_audio_level
        } else if mon.running {
            mon.rms
        } else {
            0.0
        };
        let effective_peak = if model.live_pipeline_active {
            model.live_audio_level
        } else if mon.running {
            mon.peak
        } else {
            0.0
        };
        let effective_db = if model.live_pipeline_active || mon.running {
            rms_to_dbfs(effective_rms)
        } else {
            -60.0
        };
        let meter_sub = if let Some(err) = &mon.last_error {
            format!("测音流启动失败：{err}")
        } else if model.live_pipeline_active {
            format!("听写中实时电平：{effective_db:.1} dBFS（RMS {effective_rms:.4}）")
        } else if mon.running {
            if mon.frames_received >= 24 && mon.non_zero_frames == 0 {
                format!(
                    "测音中（已收 {} 帧，但全部为 0.0）：请检查系统输入音量或麦克风静音开关。",
                    mon.frames_received
                )
            } else {
                format!(
                    "测音中（{}）：{effective_db:.1} dBFS · RMS {effective_rms:.4} · Peak {effective_peak:.4} · 帧数 {}（有效 {}）",
                    mon.device_name, mon.frames_received, mon.non_zero_frames
                )
            }
        } else {
            "点击「开始测音」可实时检测麦克风输入电平（仅测音不识别、不落盘）。".to_owned()
        };
        setting_row(ui, "麦克风输入电平表", Some(&meter_sub), |ui| {
            let can_toggle = !model.live_pipeline_active;
            let btn_lbl = if mon.running {
                "停止测音"
            } else {
                "开始测音"
            };
            if theme::compact_button(ui, btn_lbl, mon.running, can_toggle).clicked() {
                actions.push(SettingAction::ToggleMicMonitor);
            }
            paint_mic_level_bar(ui, effective_rms, effective_peak, mon.running || model.live_pipeline_active);
        });
        row_divider(ui);

        setting_row(
            ui,
            "麦克风设备",
            Some("下次开始录音时生效；建议使用有线或独立麦克风避免蓝牙双向音频降质。"),
            |ui| {
                if theme::compact_button(ui, "刷新", false, true).clicked() {
                    actions.push(SettingAction::RefreshInputDevices);
                }
                let selected_label = model
                    .config
                    .listen
                    .mic_device
                    .as_deref()
                    .unwrap_or("跟随系统默认");
                egui::ComboBox::from_id_salt("mic-device-combo")
                    .selected_text(selected_label)
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(
                                model.config.listen.mic_device.is_none(),
                                "跟随系统默认",
                            )
                            .clicked()
                        {
                            model.config.listen.mic_device = None;
                            actions.push(SettingAction::SaveMicDevice);
                        }
                        for dev in model.input_devices {
                            let label = if dev.is_default {
                                format!("{}（系统默认）", dev.name)
                            } else {
                                dev.name.clone()
                            };
                            let is_sel =
                                model.config.listen.mic_device.as_deref() == Some(dev.name.as_str());
                            if ui.selectable_label(is_sel, label).clicked() {
                                model.config.listen.mic_device = Some(dev.name.clone());
                                actions.push(SettingAction::SaveMicDevice);
                            }
                        }
                    });
            },
        );
        row_divider(ui);
        setting_row(
            ui,
            "录音提示音",
            Some("开始和结束录音时播放系统短音提示。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.listen.chime_enabled).changed() {
                    actions.push(SettingAction::SaveChimeAndFloating);
                }
            },
        );
        row_divider(ui);
        setting_row(
            ui,
            "悬浮窗显示模式",
            Some("可切换完整实时预览或精简声波状态条（出错时始终显示错误与重试按钮）。"),
            |ui| {
                if theme::segmented_control(
                    ui,
                    &mut model.config.listen.floating_display_mode,
                    &[
                        (FloatingDisplayMode::WaveAndText, "波形与实时文字"),
                        (FloatingDisplayMode::WaveOnly, "仅状态与波形"),
                    ],
                ) {
                    actions.push(SettingAction::SaveChimeAndFloating);
                }
            },
        );
    });

    section_heading(ui, "实时听写状态与快捷控制");
    card(ui, |ui| {
        setting_row(ui, "热键监听状态", Some(model.hotkey_status_text), |ui| {
            let btn_label = if model.live_pipeline_active {
                "停止聆听"
            } else {
                "触发聆听"
            };
            if theme::action_button(ui, btn_label, None, true, true).clicked() {
                actions.push(SettingAction::SimulateTriggerTap);
            }
        });
        row_divider(ui);
        setting_row(ui, "当前音频输入源", Some(model.audio_status_text), |ui| {
            if model.pending_queue_len > 0
                && theme::action_button(
                    ui,
                    &format!("清空待上屏（{}）", model.pending_queue_len),
                    None,
                    false,
                    true,
                )
                .clicked()
            {
                actions.push(SettingAction::ClearPendingQueue);
            }
        });
        row_divider(ui);
        setting_row(
            ui,
            "悬浮窗声波帧率",
            Some("控制聆听态像素法槌波形刷新频率，待机与完成态不空转。"),
            |ui| {
                for fps in VoiceAnimConfig::PRESET_FPS.into_iter().rev() {
                    let active = model.anim.fps == fps;
                    if theme::compact_button(ui, &format!("{fps} FPS"), active, true).clicked() {
                        model.anim.fps = fps;
                    }
                }
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                crate::voice_icon::paint_voice_icon(
                    ui.painter(),
                    icon_rect,
                    *model.voice_state,
                    *model.anim,
                    model.elapsed_secs,
                );
            },
        );
    });
}

// ============================================================================
// 3. 识别与模型页
// ============================================================================
fn page_models(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    card(ui, |ui| {
        setting_row(
            ui,
            "默认识别语种",
            Some("固定单语种会话以保首字延迟；换语言请先停顿，首版不支持句内中英混说。"),
            |ui| {
                const LANG_OPTIONS: [(&str, &str); 4] = [
                    ("zh-Hans", "普通话（简体）"),
                    ("zh-Hant", "普通话（繁体）"),
                    ("yue", "粤语"),
                    ("en", "英语"),
                ];
                let current_label = LANG_OPTIONS
                    .iter()
                    .find(|(code, _)| *code == model.config.models.default_lang)
                    .map(|(_, label)| *label)
                    .unwrap_or(model.config.models.default_lang.as_str());
                egui::ComboBox::from_id_salt("default-lang-combo")
                    .selected_text(current_label)
                    .width(160.0)
                    .show_ui(ui, |ui| {
                        for (code, label) in LANG_OPTIONS {
                            let sel = model.config.models.default_lang == code;
                            if ui.selectable_label(sel, label).clicked() && !sel {
                                model.config.models.default_lang = code.to_owned();
                                actions.push(SettingAction::SaveDefaultLang);
                            }
                        }
                    });
            },
        );
    });

    ui.add_space(20.0);
    let header_w = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_width(header_w);
        ui.label(theme::text_semibold("本机模型", 16.0, theme::TEXT_PRIMARY));
        if model.scanning {
            theme::tag_pill(ui, "扫描校验中…", theme::STATUS_WARN_FG, theme::STATUS_WARN_BG);
        } else if model.model_loading {
            theme::tag_pill(ui, "加载冒烟中…", theme::STATUS_WARN_FG, theme::STATUS_WARN_BG);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if theme::action_button(
                ui,
                "重新扫描模型文件夹",
                Some(Glyph::Rescan),
                true,
                !model.scanning,
            )
            .clicked()
            {
                actions.push(SettingAction::RescanModels);
            }
            if theme::action_button(ui, "打开模型文件夹", Some(Glyph::Folder), false, true)
                .clicked()
            {
                actions.push(SettingAction::OpenModelFolder);
            }
        });
    });
    ui.add_space(10.0);

    // 用户模型目录路径与 spec §4.5 手动放入指引
    egui::Frame::new()
        .fill(theme::BG_PANEL_SUBTLE)
        .stroke(Stroke::new(1.0, theme::BORDER_LINE))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::text_medium(
                    "用户模型目录：",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
                ui.label(
                    RichText::new(model.dirs.user.display().to_string())
                        .font(theme::font_mono(theme::FONT_CAPTION))
                        .color(theme::TEXT_PRIMARY),
                );
            });
            ui.add(
                egui::Label::new(theme::text_regular(
                    "手动放入方式（免重装、免重启）：将含 manifest.json 的模型子目录（如 tinyasr-yue/）或与内置同名的散权重包（如 yue.tzf.gz）放入上述目录，文件稳定 1 秒后自动完成 SHA-256 校验。首版仅支持 tinyasr 引擎启用，非 tinyasr 模型仅可放入不可启用。",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ))
                .wrap(),
            );
        });

    if model.live_pipeline_active {
        ui.add_space(8.0);
        notice_banner(
            ui,
            "录音或识别进行中禁止切换模型，请先停录后再切换。",
            theme::STATUS_WARN_FG,
            theme::STATUS_WARN_BG,
        );
    }

    if !model.message.is_empty() {
        ui.add_space(8.0);
        notice_banner(
            ui,
            model.message,
            theme::STATUS_BAD_FG,
            theme::STATUS_BAD_BG,
        );
    }

    ui.add_space(10.0);
    card(ui, |ui| {
        if model.rows.is_empty() && !model.scanning {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(18, 18))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(theme::text_medium(
                        "尚未发现本地模型",
                        theme::FONT_BODY,
                        theme::TEXT_PRIMARY,
                    ));
                    ui.add_space(4.0);
                    ui.label(theme::text_regular(
                        "点击上方「打开模型文件夹」，放入包含 manifest.json 的 TinyASR 模型包后点击「重新扫描模型文件夹」。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                });
            return;
        }
        for (idx, row) in model.rows.iter().enumerate() {
            if idx > 0 {
                row_divider(ui);
            }
            render_model_row(ui, row, model, actions);
        }
    });

    ui.add_space(6.0);
    ui.label(theme::text_regular(
        "单活动模型常驻；切换走「重验校验和 → 后台加载 → 1 秒静音冒烟 → 原子切换 → 释放旧模型」，任一步失败自动回滚保留原模型。",
        theme::FONT_CAPTION,
        theme::TEXT_SECONDARY,
    ));

    section_heading(ui, "识别选项");
    card(ui, |ui| {
        setting_row(
            ui,
            "自动分段（tinypar）",
            Some("加载模型内 tinypar 段落组件为长段口述自动分段；修改后空闲时自动重载活动模型。"),
            |ui| {
                let mut on = model.config.models.auto_paragraph;
                ui.add_enabled_ui(!model.live_pipeline_active && !model.model_loading, |ui| {
                    if theme::toggle_switch(ui, &mut on).changed() {
                        model.config.models.auto_paragraph = on;
                        actions.push(SettingAction::SaveAutoParagraph);
                    }
                });
            },
        );
        row_divider(ui);
        setting_row(
            ui,
            "词表偏置强度",
            Some("控制 TinyASR 解码期 32 条热词偏置加分档位（下次识别会话生效）。"),
            |ui| {
                if theme::segmented_control(
                    ui,
                    &mut model.config.lexicon.bias_strength,
                    &[
                        (BiasStrength::Off, "关闭"),
                        (BiasStrength::Standard, "标准"),
                        (BiasStrength::Strong, "强"),
                    ],
                ) {
                    actions.push(SettingAction::SaveBiasStrength);
                }
            },
        );
    });
}

fn render_model_row(
    ui: &mut egui::Ui,
    row: &Row,
    model: &SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    let source = if row.builtin { "内置" } else { "用户目录" };
    let file_name = row.path.file_name().unwrap_or_default().to_string_lossy();

    let (glyph, title, subtitle) = match &row.status {
        Status::Ready(pkg) => {
            let badge = match pkg.default_lang.as_str() {
                l if l.starts_with("zh") => "普",
                "yue" => "粤",
                "en" => "EN",
                _ => "语",
            };
            let langs_text = if pkg.languages.is_empty() {
                pkg.default_lang.clone()
            } else {
                pkg.languages.join(" / ")
            };
            (
                badge,
                format!("{}（{}）", pkg.display_name, pkg.id),
                format!(
                    "{source} · 语种 {langs_text} · {} · {} 个文件",
                    format_bytes(pkg.total_bytes),
                    pkg.files.len()
                ),
            )
        }
        Status::Waiting => (
            "…",
            file_name.to_string(),
            format!("{source} · 等待文件写入稳定（1 秒）"),
        ),
        Status::Rejected(Reason::UnknownEngine) => (
            "?",
            file_name.to_string(),
            format!("{source} · 非 tinyasr 引擎，可放入但不可启用"),
        ),
        Status::Rejected(_) => ("!", file_name.to_string(), format!("{source} · 校验未通过")),
    };

    egui::Frame::new()
        .inner_margin(Margin::symmetric(16, 13))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.horizontal(|ui| {
                ui.set_width(width);
                egui::Frame::new()
                    .fill(theme::BG_PANEL_SUBTLE)
                    .stroke(Stroke::new(1.0, theme::BORDER_LINE))
                    .corner_radius(CornerRadius::same(10))
                    .show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::splat(38.0),
                            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                            |ui| {
                                ui.label(theme::text_semibold(
                                    glyph,
                                    theme::FONT_BODY,
                                    theme::MODEL_BADGE_FG,
                                ));
                            },
                        );
                    });

                ui.add_space(6.0);

                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.set_max_width((width - 270.0).max(200.0));
                    ui.label(theme::text_medium(
                        title,
                        theme::FONT_BODY,
                        theme::TEXT_PRIMARY,
                    ));
                    ui.label(theme::text_regular(
                        subtitle,
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                    if let Status::Rejected(reason) = &row.status {
                        let (code, msg) = reason.description();
                        let color = if *reason == Reason::UnknownEngine {
                            theme::TAG_NEUTRAL_FG
                        } else {
                            theme::STATUS_BAD_FG
                        };
                        let line = if let Some(detail) = &row.detail {
                            format!("{code}  {detail}")
                        } else {
                            format!("{code}  {msg}")
                        };
                        ui.add(
                            egui::Label::new(theme::text_regular(line, theme::FONT_CAPTION, color))
                                .wrap(),
                        );
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    match &row.status {
                        Status::Ready(pkg) => {
                            let is_active = model.active_model_id == Some(pkg.id.as_str())
                                && model.active_model_builtin.is_none_or(|b| b == row.builtin);
                            if is_active {
                                theme::tag_pill(
                                    ui,
                                    "使用中（活动）",
                                    theme::STATUS_GOOD_FG,
                                    theme::STATUS_GOOD_BG,
                                );
                            } else {
                                let can_switch = !model.live_pipeline_active && !model.model_loading;
                                let btn_text = if row.builtin { "切回内置" } else { "启用" };
                                if theme::action_button(ui, btn_text, None, false, can_switch)
                                    .clicked()
                                {
                                    actions.push(SettingAction::ActivateModel {
                                        pkg: pkg.clone(),
                                        builtin: row.builtin,
                                    });
                                }
                                theme::tag_pill(
                                    ui,
                                    "已发现 · 可启用",
                                    theme::TAG_NEUTRAL_FG,
                                    theme::TAG_NEUTRAL_BG,
                                );
                            }
                        }
                        Status::Waiting => {
                            theme::tag_pill(
                                ui,
                                "等待稳定…",
                                theme::STATUS_WARN_FG,
                                theme::STATUS_WARN_BG,
                            );
                        }
                        Status::Rejected(Reason::UnknownEngine) => {
                            theme::tag_pill(
                                ui,
                                "不可启用",
                                theme::TAG_NEUTRAL_FG,
                                theme::TAG_NEUTRAL_BG,
                            );
                        }
                        Status::Rejected(_) => {
                            theme::tag_pill(
                                ui,
                                "已拒绝",
                                theme::STATUS_BAD_FG,
                                theme::STATUS_BAD_BG,
                            );
                        }
                    }
                });
            });
        });
}

// ============================================================================
// 4. 词表页
// ============================================================================
fn page_lexicon(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    // 1. 内置法律词库与 17 板块偏置多选
    card(ui, |ui| {
        let selected_count = model.config.lexicon.enabled_sectors.len();
        let total_sectors = model.all_sectors.len();
        let builtin_desc = format!(
            "内置 chinese-legal-terms {} 词条 / {} 个板块 · {} 署名（作者 SenryLee，{}）。勾选常用领域优先进入 32 短语解码偏置与上下文加权。",
            model.lexicon_stats.raw_term_count,
            model.lexicon_stats.sector_count,
            LEXICON_LICENSE,
            &LEXICON_SOURCE_COMMIT[..8]
        );
        setting_row(ui, "内置法律词库（CC BY 4.0）", Some(&builtin_desc), |ui| {
            let label = if model.ui_state.show_sector_picker {
                format!("收起板块（{selected_count}/{total_sectors}）")
            } else {
                format!("参与偏置（{selected_count}/{total_sectors}）")
            };
            if theme::action_button(ui, &label, None, false, true).clicked() {
                model.ui_state.show_sector_picker = !model.ui_state.show_sector_picker;
            }
        });

        if model.ui_state.show_sector_picker {
            row_divider(ui);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(10.0, 6.0);
                        for sector in model.all_sectors {
                            let mut checked =
                                model.config.lexicon.enabled_sectors.iter().any(|s| s == sector);
                            if ui.checkbox(&mut checked, sector).changed() {
                                if checked {
                                    if !model.config.lexicon.enabled_sectors.contains(sector) {
                                        model.config.lexicon.enabled_sectors.push(sector.clone());
                                    }
                                } else {
                                    model
                                        .config
                                        .lexicon
                                        .enabled_sectors
                                        .retain(|s| s != sector);
                                }
                                actions.push(SettingAction::SaveLexiconConfig);
                            }
                        }
                    });
                });
        }
    });

    // 2. 口语整理与上屏前处理（每项可独立开关，关闭即直通）
    section_heading(ui, "口语整理与上屏前处理（每项可独立开关，关闭即直通）");
    card(ui, |ui| {
        setting_row(
            ui,
            "口语整理强度",
            Some("保守清理句首/句中填充词（嗯/呃/那个/就是说）、口吃叠字与重复短语，保护法律词条与条号。推荐「轻度」。"),
            |ui| {
                if theme::segmented_control(
                    ui,
                    &mut model.config.lexicon.spoken_polish_strength,
                    &[
                        (SpokenPolishStrength::Off, "关闭"),
                        (SpokenPolishStrength::Light, "轻度（推荐）"),
                        (SpokenPolishStrength::Standard, "标准"),
                    ],
                ) {
                    model.config.lexicon.filler_removal_enabled =
                        model.config.lexicon.spoken_polish_strength != SpokenPolishStrength::Off;
                    actions.push(SettingAction::SaveLexiconConfig);
                }
            },
        );
        row_divider(ui);
        setting_row(ui, "法律同音/近音纠错", None, |ui| {
            if theme::toggle_switch(ui, &mut model.config.lexicon.homophone_correction_enabled)
                .changed()
            {
                actions.push(SettingAction::SaveLexiconConfig);
            }
        });
        row_divider(ui);
        setting_row(ui, "英文专名别名纠错", None, |ui| {
            if theme::toggle_switch(ui, &mut model.config.lexicon.alias_correction_enabled)
                .changed()
            {
                actions.push(SettingAction::SaveLexiconConfig);
            }
        });
        row_divider(ui);
        setting_row(
            ui,
            "短词保护",
            Some("2 字常见日常词（如「方法」「权利」）默认不纠，防止日常句误伤。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.lexicon.short_word_protection)
                    .changed()
                {
                    actions.push(SettingAction::SaveLexiconConfig);
                }
            },
        );
        row_divider(ui);
        setting_row(
            ui,
            "数字格式处理",
            Some("默认保文书原貌并将法律条号「第356条」还原为「第三百五十六条」；日期/案号/金额不改。"),
            |ui| {
                if theme::segmented_control(
                    ui,
                    &mut model.config.lexicon.number_mode,
                    &[
                        (NumberNormMode::PreserveLegal, "保文书原貌"),
                        (NumberNormMode::Off, "关闭直通"),
                        (NumberNormMode::ArabicDigits, "转阿拉伯数字"),
                    ],
                ) {
                    actions.push(SettingAction::SaveLexiconConfig);
                }
            },
        );
    });

    // 3. 自定义词条管理（新增 / 编辑 / 删除 / 启停 / 优先级排序）
    section_heading(ui, "自定义词条（优先级高于内置法律词库，修改后下一句即生效）");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::text_medium("标准词：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.term_input)
                            .desired_width(140.0)
                            .hint_text("如：表见代理"),
                    );
                    ui.label(theme::text_medium("同音别名：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.term_aliases_input)
                            .desired_width(170.0)
                            .hint_text("逗号分隔，可选"),
                    );
                    ui.label(theme::text_medium("权重：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::DragValue::new(&mut model.ui_state.term_weight)
                            .range(0.5..=5.0)
                            .speed(0.1)
                            .fixed_decimals(1),
                    );
                    ui.checkbox(&mut model.ui_state.term_enabled, "启用");

                    let save_label = if model.ui_state.editing_term_id.is_some() {
                        "保存修改"
                    } else {
                        "新增词条"
                    };
                    if theme::compact_button(ui, save_label, true, true).clicked() {
                        let term = model.ui_state.term_input.trim().to_owned();
                        if term.is_empty() {
                            model.ui_state.lexicon_feedback =
                                Some((false, "请先填写标准词再保存。".into()));
                        } else {
                            let aliases: Vec<String> = model
                                .ui_state
                                .term_aliases_input
                                .split([',', '，', ';', '；'])
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .collect();
                            let scope = if model.ui_state.term_scope_sector.trim().is_empty() {
                                LexiconScope::Global
                            } else {
                                LexiconScope::Sector(model.ui_state.term_scope_sector.trim().to_owned())
                            };
                            let entry = UserLexiconEntry::new_term(term)
                                .with_aliases(aliases)
                                .with_weight(model.ui_state.term_weight)
                                .with_enabled(model.ui_state.term_enabled)
                                .with_scope(scope);
                            actions.push(SettingAction::UpsertUserTerm {
                                id: model.ui_state.editing_term_id.take(),
                                entry,
                            });
                            model.ui_state.term_input.clear();
                            model.ui_state.term_aliases_input.clear();
                            model.ui_state.term_weight = 1.8;
                            model.ui_state.term_enabled = true;
                        }
                    }
                    if model.ui_state.editing_term_id.is_some()
                        && theme::compact_button(ui, "取消编辑", false, true).clicked()
                    {
                        model.ui_state.editing_term_id = None;
                        model.ui_state.term_input.clear();
                        model.ui_state.term_aliases_input.clear();
                    }
                });
            });

        let mut custom_terms: Vec<&UserLexiconEntry> = model
            .user_entries
            .iter()
            .filter(|e| !e.is_english_alias())
            .collect();
        custom_terms.sort_by(|a, b| {
            b.weight
                .total_cmp(&a.weight)
                .then_with(|| a.term.cmp(&b.term))
        });

        if custom_terms.is_empty() {
            row_divider(ui);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.label(theme::text_regular(
                        "暂无自定义中文词条；添加后即自动进入偏置池与纠错索引。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                });
        } else {
            for entry in custom_terms {
                row_divider(ui);
                let alias_desc = if entry.aliases.is_empty() {
                    "无显式别名（按拼音同音匹配）".to_owned()
                } else {
                    format!("别名：{}", entry.aliases.join("、"))
                };
                let sub = format!(
                    "{alias_desc} · 权重 {:.1} · {}",
                    entry.weight,
                    if entry.enabled { "已启用" } else { "已停用" }
                );
                setting_row(ui, &entry.term, Some(&sub), |ui| {
                    if theme::danger_button(ui, "删除", true).clicked() {
                        actions.push(SettingAction::RemoveUserTerm(entry.id.clone()));
                    }
                    if theme::compact_button(ui, "编辑", false, true).clicked() {
                        model.ui_state.editing_term_id = Some(entry.id.clone());
                        model.ui_state.term_input = entry.term.clone();
                        model.ui_state.term_aliases_input = entry.aliases.join(",");
                        model.ui_state.term_weight = entry.weight;
                        model.ui_state.term_enabled = entry.enabled;
                        model.ui_state.term_scope_sector = match &entry.scope {
                            LexiconScope::Global => String::new(),
                            LexiconScope::Sector(s) => s.clone(),
                        };
                    }
                    if theme::compact_button(ui, "降权", false, entry.weight > 0.6).clicked() {
                        actions.push(SettingAction::SetUserTermWeight {
                            id: entry.id.clone(),
                            weight: (entry.weight - 0.5).max(0.5),
                        });
                    }
                    if theme::compact_button(ui, "提权", false, entry.weight < 5.0).clicked() {
                        actions.push(SettingAction::SetUserTermWeight {
                            id: entry.id.clone(),
                            weight: (entry.weight + 0.5).min(5.0),
                        });
                    }
                    let mut en = entry.enabled;
                    if theme::toggle_switch(ui, &mut en).changed() {
                        actions.push(SettingAction::ToggleUserTerm {
                            id: entry.id.clone(),
                            enabled: en,
                        });
                    }
                });
            }
        }
    });

    // 3. 英文专名别名管理（spec §6.6）
    section_heading(ui, "英文专名别名（spec §6.6：仅还原已登记专名，不支持句内自由混说）");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::text_medium("英文标准形：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.alias_canonical_input)
                            .desired_width(120.0)
                            .hint_text("如：Codex"),
                    );
                    ui.label(theme::text_medium("误识汉字串：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.alias_readings_input)
                            .desired_width(210.0)
                            .hint_text("如：扣德克斯,考德克斯"),
                    );
                    if theme::compact_button(ui, "登记专名", true, true).clicked() {
                        let canonical = model.ui_state.alias_canonical_input.trim().to_owned();
                        let aliases: Vec<String> = model
                            .ui_state
                            .alias_readings_input
                            .split([',', '，', ';', '；'])
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect();
                        if canonical.is_empty() || aliases.is_empty() {
                            model.ui_state.lexicon_feedback = Some((
                                false,
                                "请同时填写英文标准形与至少一个误识汉字串。".into(),
                            ));
                        } else {
                            let entry = UserLexiconEntry::new_english_alias(canonical, aliases)
                                .with_weight(1.8);
                            actions.push(SettingAction::UpsertUserTerm { id: None, entry });
                            model.ui_state.alias_canonical_input.clear();
                            model.ui_state.alias_readings_input.clear();
                        }
                    }
                });
            });

        let alias_entries: Vec<&UserLexiconEntry> = model
            .user_entries
            .iter()
            .filter(|e| e.is_english_alias())
            .collect();
        if alias_entries.is_empty() {
            row_divider(ui);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.label(theme::text_regular(
                        "尚未登记英文专名别名。未登记的句内英文不支持还原，请整句切换英文模型口述。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                });
        } else {
            for entry in alias_entries {
                row_divider(ui);
                let sub = format!(
                    "误识串：{} · {}",
                    entry.aliases.join("、"),
                    if entry.enabled { "已启用" } else { "已停用" }
                );
                setting_row(ui, entry.canonical_output(), Some(&sub), |ui| {
                    if theme::danger_button(ui, "删除", true).clicked() {
                        actions.push(SettingAction::RemoveUserTerm(entry.id.clone()));
                    }
                    let mut en = entry.enabled;
                    if theme::toggle_switch(ui, &mut en).changed() {
                        actions.push(SettingAction::ToggleUserTerm {
                            id: entry.id.clone(),
                            enabled: en,
                        });
                    }
                });
            }
        }
    });

    // 4. 导入与导出（原生选择器 + 可测路径输入双模式，行级错误反馈）
    section_heading(ui, "词表导入与导出（支持 JSON 与 TXT，导入异常提供行级错误）");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::text_medium("格式：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    theme::segmented_control(
                        ui,
                        &mut model.ui_state.import_format_json,
                        &[(true, "JSON（完整元数据）"), (false, "TXT（每行一词）")],
                    );
                    ui.add_space(8.0);
                    ui.label(theme::text_medium("导入模式：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    theme::segmented_control(
                        ui,
                        &mut model.ui_state.import_replace_mode,
                        &[(false, "合并更新"), (true, "覆盖替换")],
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(theme::text_medium("文件路径：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.import_export_path)
                            .desired_width((ui.available_width() - 320.0).max(200.0)),
                    );
                    if theme::compact_button(ui, "选导入文件…", false, true).clicked() {
                        actions.push(SettingAction::PickLexiconImportPath);
                    }
                    if theme::compact_button(ui, "选导出路径…", false, true).clicked() {
                        actions.push(SettingAction::PickLexiconExportPath);
                    }
                });
                ui.horizontal(|ui| {
                    if theme::action_button(ui, "导入词表", None, true, true).clicked() {
                        let p = PathBuf::from(model.ui_state.import_export_path.trim());
                        let mode = if model.ui_state.import_replace_mode {
                            ImportMode::Replace
                        } else {
                            ImportMode::Merge
                        };
                        actions.push(SettingAction::ImportLexicon {
                            path: p,
                            is_json: model.ui_state.import_format_json,
                            mode,
                        });
                    }
                    if theme::action_button(ui, "导出词表", None, false, true).clicked() {
                        let p = PathBuf::from(model.ui_state.import_export_path.trim());
                        actions.push(SettingAction::ExportLexicon {
                            path: p,
                            is_json: model.ui_state.import_format_json,
                        });
                    }
                });
            });
    });

    if let Some((ok, msg)) = &model.ui_state.lexicon_feedback {
        ui.add_space(8.0);
        notice_banner(
            ui,
            msg,
            if *ok {
                theme::STATUS_GOOD_FG
            } else {
                theme::STATUS_BAD_FG
            },
            if *ok {
                theme::STATUS_GOOD_BG
            } else {
                theme::STATUS_BAD_BG
            },
        );
    }

    // 5. 黑名单管理
    section_heading(ui, "禁用词条（纠错黑名单，命中后永不自动替换）");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::text_medium("原词：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.blacklist_source_input)
                            .desired_width(140.0)
                            .hint_text("如：赠予"),
                    );
                    ui.label(theme::text_medium("仅禁改为（可选）：", theme::FONT_CAPTION, theme::TEXT_PRIMARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.blacklist_target_input)
                            .desired_width(130.0)
                            .hint_text("留空=全局禁用"),
                    );
                    if theme::compact_button(ui, "加入黑名单", true, true).clicked() {
                        let src = model.ui_state.blacklist_source_input.trim().to_owned();
                        let tgt = model.ui_state.blacklist_target_input.trim().to_owned();
                        if !src.is_empty() {
                            actions.push(SettingAction::AddBlacklist {
                                source: src,
                                target: if tgt.is_empty() { None } else { Some(tgt) },
                                reason: Some("用户在设置页手动添加".into()),
                            });
                            model.ui_state.blacklist_source_input.clear();
                            model.ui_state.blacklist_target_input.clear();
                        }
                    }
                });
            });
        for item in model.blacklist {
            row_divider(ui);
            let title = match &item.target_term {
                Some(t) => format!("{}  ≠→  {}", item.source_text, t),
                None => format!("{}（全局禁止替换）", item.source_text),
            };
            setting_row(ui, &title, item.reason.as_deref(), |ui| {
                if theme::danger_button(ui, "移除", true).clicked() {
                    actions.push(SettingAction::RemoveBlacklist {
                        source: item.source_text.clone(),
                        target: item.target_term.clone(),
                    });
                }
            });
        }
    });
}

// ============================================================================
// 5. 输入与上屏页
// ============================================================================
fn page_input(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    card(ui, |ui| {
        let mode_desc = match model.config.injection.mode {
            InjectionMode::Keystroke => {
                if cfg!(windows) {
                    "每句定稿后通过 SendInput(KEYEVENTF_UNICODE) 逐字键入当前应用，已上屏内容不回改。"
                } else {
                    "每句定稿后通过 CGEventPost Unicode 逐字键入当前应用，已上屏内容不回改。"
                }
            }
            InjectionMode::ClipboardPaste => {
                "备选模式：将定稿句写入剪贴板并合成粘贴快捷键，适合对逐字键入不兼容的应用。"
            }
        };
        setting_row(ui, "上屏方式", Some(mode_desc), |ui| {
            if theme::segmented_control(
                ui,
                &mut model.config.injection.mode,
                &[
                    (InjectionMode::Keystroke, "逐句键入（默认）"),
                    (InjectionMode::ClipboardPaste, "剪贴板粘贴备选"),
                ],
            ) {
                actions.push(SettingAction::SaveInjectionConfig);
            }
        });
        if model.config.injection.mode == InjectionMode::ClipboardPaste {
            row_divider(ui);
            setting_row(
                ui,
                "保存并恢复剪贴板",
                Some("粘贴完成后自动恢复用户原有剪贴板文本内容。"),
                |ui| {
                    if theme::toggle_switch(ui, &mut model.config.injection.restore_clipboard)
                        .changed()
                    {
                        actions.push(SettingAction::SaveInjectionConfig);
                    }
                },
            );
        }
        row_divider(ui);
        setting_row(
            ui,
            "无辅助功能权限时降级写入剪贴板",
            Some("缺少权限无法合成键入时，自动将纠错后文本写入剪贴板并保留在待重试队列供手动粘贴。"),
            |ui| {
                if theme::toggle_switch(
                    ui,
                    &mut model
                        .config
                        .injection
                        .fallback_to_clipboard_on_no_permission,
                )
                .changed()
                {
                    actions.push(SettingAction::SaveInjectionConfig);
                }
            },
        );
    });

    section_heading(ui, "输入与上屏所需系统权限（实时状态）");
    card(ui, |ui| {
        let ax_granted = model.accessibility_permission.is_granted();
        setting_row(
            ui,
            "辅助功能权限（逐句键入 / Cmd+V 粘贴）",
            Some(&model.accessibility_permission.summary()),
            |ui| {
                if theme::action_button(ui, "打开系统设置", None, false, true).clicked() {
                    actions.push(SettingAction::OpenSystemSettings(
                        SystemSettingsPane::Accessibility,
                    ));
                }
                if !cfg!(windows)
                    && !ax_granted
                    && theme::compact_button(ui, "请求授权", true, true).clicked()
                {
                    actions.push(SettingAction::RequestAccessibilityPermission);
                }
                theme::tag_pill(
                    ui,
                    if ax_granted { "已授权" } else { "未授权" },
                    if ax_granted {
                        theme::STATUS_GOOD_FG
                    } else {
                        theme::STATUS_BAD_FG
                    },
                    if ax_granted {
                        theme::STATUS_GOOD_BG
                    } else {
                        theme::STATUS_BAD_BG
                    },
                );
            },
        );
        row_divider(ui);

        let im_granted = model.input_monitoring_trusted;
        let im_desc = if cfg!(windows) {
            "Windows 无需单独授予输入监控权限。"
        } else if im_granted {
            "已授权（CGEventTap 可监听全局 Fn / Option + Space 热键）。"
        } else {
            "未授权：请前往「系统设置 → 隐私与安全性 → 输入监控」勾选 LexVox，否则按 Fn 无反应。"
        };
        setting_row(
            ui,
            "输入监控权限（全局热键 CGEventTap）",
            Some(im_desc),
            |ui| {
                if theme::action_button(ui, "打开系统设置", None, false, true).clicked() {
                    actions.push(SettingAction::OpenSystemSettings(
                        SystemSettingsPane::InputMonitoring,
                    ));
                }
                if !cfg!(windows)
                    && !im_granted
                    && theme::compact_button(ui, "请求授权", true, true).clicked()
                {
                    actions.push(SettingAction::RequestInputMonitoringPermission);
                }
                theme::tag_pill(
                    ui,
                    if im_granted { "已授权" } else { "未授权" },
                    if im_granted {
                        theme::STATUS_GOOD_FG
                    } else {
                        theme::STATUS_BAD_FG
                    },
                    if im_granted {
                        theme::STATUS_GOOD_BG
                    } else {
                        theme::STATUS_BAD_BG
                    },
                );
            },
        );
        row_divider(ui);

        let mic_ok = matches!(
            model.mic_permission,
            MicPermissionStatus::Authorized | MicPermissionStatus::Unknown
        );
        setting_row(
            ui,
            "麦克风权限（语音采集）",
            Some(&model.mic_health.detail()),
            |ui| {
                if theme::action_button(ui, "打开系统设置", None, false, true).clicked() {
                    actions.push(SettingAction::OpenSystemSettings(
                        SystemSettingsPane::Microphone,
                    ));
                }
                if !mic_ok && theme::compact_button(ui, "请求授权", true, true).clicked() {
                    actions.push(SettingAction::RequestMicrophonePermission);
                }
                if theme::compact_button(ui, "刷新全部", false, true).clicked() {
                    actions.push(SettingAction::RefreshPermissions);
                }
                theme::tag_pill(
                    ui,
                    model.mic_permission.label(),
                    if mic_ok {
                        theme::STATUS_GOOD_FG
                    } else {
                        theme::STATUS_BAD_FG
                    },
                    if mic_ok {
                        theme::STATUS_GOOD_BG
                    } else {
                        theme::STATUS_BAD_BG
                    },
                );
            },
        );
    });

    section_heading(ui, "上屏边界说明（定稿口径 D4 + D9）");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add(
                    egui::Label::new(theme::text_regular(
                        "• 首版采用「悬浮窗流式预览 + 逐句定稿上屏、已上屏不回改」策略，避免在聊天或协作文档中回删错位。",
                        theme::FONT_CAPTION,
                        theme::TEXT_PRIMARY,
                    ))
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(theme::text_regular(
                        "• 普通话包流式分块为 640 ms（物理下限），悬浮窗预览按批跟进；按 Esc 取消仅丢弃尚未上屏的当前预览句。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(theme::text_regular(
                        "• macOS 检测到密码框安全输入（IsSecureEventInputEnabled）或 Windows 遇管理员窗口 UIPI 拦截时，自动拒绝键入并保留队列与审计历史。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
            });
    });
}

// ============================================================================
// 6. 录音时长页
// ============================================================================
fn page_duration(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    card(ui, |ui| {
        setting_row(
            ui,
            "单段时长软上限",
            Some("可设 10 至 600 秒（默认 120 秒），到期前 5 秒悬浮窗倒计时提醒；时长上限是质量闸门而非性能上限。"),
            |ui| {
                ui.label(theme::text_regular(
                    "秒",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
                let slider_resp = ui.add(
                    egui::Slider::new(&mut model.config.duration.soft_limit_secs, 10..=600)
                        .show_value(true),
                );
                if slider_resp.changed() {
                    actions.push(SettingAction::SaveDurationConfig);
                }
            },
        );
        row_divider(ui);
        setting_row(
            ui,
            "达软上限后行为",
            Some("自动续段将在句末定稿后无缝新开会话，减少长时间口述的误差累积与话题漂移。"),
            |ui| {
                if theme::segmented_control(
                    ui,
                    &mut model.config.duration.auto_continue,
                    &[(true, "自动续段（默认）"), (false, "停止录音")],
                ) {
                    actions.push(SettingAction::SaveDurationConfig);
                }
            },
        );
    });

    section_heading(ui, "静音处理");
    card(ui, |ui| {
        setting_row(
            ui,
            "无声自动停录",
            Some("口述停顿思考场景多，默认关闭以防误停；开启后连续静音达阈值自动结束会话。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.duration.auto_stop_on_silence)
                    .changed()
                {
                    actions.push(SettingAction::SaveDurationConfig);
                }
            },
        );
        if model.config.duration.auto_stop_on_silence {
            row_divider(ui);
            setting_row(
                ui,
                "连续静音时长",
                Some("可设 5 至 30 秒（默认 10 秒），下次录音会话生效。"),
                |ui| {
                    ui.label(theme::text_regular(
                        "秒",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                    let resp = ui.add(
                        egui::Slider::new(
                            &mut model.config.duration.auto_stop_silence_secs,
                            5..=30,
                        )
                        .show_value(true),
                    );
                    if resp.changed() {
                        actions.push(SettingAction::SaveDurationConfig);
                    }
                },
            );
        }
    });

    ui.add_space(10.0);
    ui.label(theme::text_regular(
        "单次连续录音硬顶 3600 秒（60 分钟，防忘关失控），续段前已上屏文字保持不变。",
        theme::FONT_CAPTION,
        theme::TEXT_SECONDARY,
    ));
}

// ============================================================================
// 7. 缓存与历史页
// ============================================================================
fn page_cache(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    card(ui, |ui| {
        setting_row(
            ui,
            "保存录音缓存",
            Some("默认关闭（仅内存 10 秒环形缓冲，不落盘）；开启后每次定稿保存 16kHz PCM16 WAV 并按下方五维规则自动清理。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.cache.enabled).changed() {
                    actions.push(SettingAction::SaveCacheConfig);
                }
            },
        );
    });

    ui.add_space(10.0);
    notice_banner(
        ui,
        "隐私提醒：录音缓存为未加密明文 WAV 文件，请勿放入云同步或共享目录；更改目录即时生效，旧目录已有文件不会自动迁移。",
        theme::STATUS_WARN_FG,
        theme::STATUS_WARN_BG,
    );

    section_heading(ui, "缓存目录与清理规则（五项规则同时生效、取最严）");
    card(ui, |ui| {
        let effective_dir = resolve_cache_dir(model.store_dirs, &model.config.cache);
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(theme::text_medium(
                    "存放目录（可输入路径校验，或点「浏览…」调用系统选择器）",
                    theme::FONT_BODY,
                    theme::TEXT_PRIMARY,
                ));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.cache_dir_input)
                            .desired_width((ui.available_width() - 260.0).max(200.0)),
                    );
                    if theme::compact_button(ui, "浏览…", false, true).clicked() {
                        actions.push(SettingAction::PickCacheDir);
                    }
                    if theme::compact_button(ui, "应用并校验", true, true).clicked() {
                        let p = PathBuf::from(model.ui_state.cache_dir_input.trim());
                        actions.push(SettingAction::ApplyCacheDir(p));
                    }
                    if theme::compact_button(ui, "打开", false, true).clicked() {
                        actions.push(SettingAction::OpenCacheDir);
                    }
                });
                ui.label(
                    RichText::new(format!("当前生效目录：{}", effective_dir.display()))
                        .font(theme::font_mono(theme::FONT_CAPTION))
                        .color(theme::TEXT_SECONDARY),
                );
            });

        row_divider(ui);
        setting_row(
            ui,
            "保留天数",
            Some("超过该天数的最早缓存文件将被自动删除（1–90 天，或勾选不限）。"),
            |ui| {
                let mut unlimited = model.config.cache.retention_days.is_none();
                if ui.checkbox(&mut unlimited, "不限").changed() {
                    model.config.cache.retention_days = if unlimited { None } else { Some(3) };
                    actions.push(SettingAction::SaveCacheConfig);
                }
                if let Some(days) = model.config.cache.retention_days.as_mut() {
                    ui.label(theme::text_regular("天", theme::FONT_CAPTION, theme::TEXT_SECONDARY));
                    if ui.add(egui::DragValue::new(days).range(1..=90)).changed() {
                        actions.push(SettingAction::SaveCacheConfig);
                    }
                }
            },
        );

        row_divider(ui);
        setting_row(
            ui,
            "总大小上限",
            Some("超出上限时按时间从旧到新清理。"),
            |ui| {
                ui.label(theme::text_regular("MB", theme::FONT_CAPTION, theme::TEXT_SECONDARY));
                if ui
                    .add(egui::DragValue::new(&mut model.config.cache.max_size_mb).range(1..=10_000))
                    .changed()
                {
                    actions.push(SettingAction::SaveCacheConfig);
                }
            },
        );

        row_divider(ui);
        setting_row(
            ui,
            "条数上限",
            Some("最多保留的录音缓存文件数量。"),
            |ui| {
                ui.label(theme::text_regular("条", theme::FONT_CAPTION, theme::TEXT_SECONDARY));
                if ui
                    .add(egui::DragValue::new(&mut model.config.cache.max_entries).range(1..=10_000))
                    .changed()
                {
                    actions.push(SettingAction::SaveCacheConfig);
                }
            },
        );

        row_divider(ui);
        setting_row(
            ui,
            "退出时清除全部录音缓存",
            Some("开启后每次退出（及下次启动）自动清空缓存目录。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.cache.clear_on_exit).changed() {
                    actions.push(SettingAction::SaveCacheConfig);
                }
            },
        );

        row_divider(ui);
        let usage_sub = format!(
            "当前缓存占用：{} 个文件，共 {}（仅统计目录内 WAV 缓存）。",
            model.cache_usage.file_count,
            format_bytes(model.cache_usage.total_bytes)
        );
        setting_row(ui, "缓存占用与手动清理", Some(&usage_sub), |ui| {
            if model.ui_state.confirm_clear_cache {
                if theme::compact_button(ui, "取消", false, true).clicked() {
                    model.ui_state.confirm_clear_cache = false;
                }
                if theme::danger_button(ui, "确认清空全部", true).clicked() {
                    model.ui_state.confirm_clear_cache = false;
                    actions.push(SettingAction::ClearAllCache);
                }
            } else {
                if theme::danger_button(
                    ui,
                    "立即清空全部缓存",
                    model.cache_usage.file_count > 0,
                )
                .clicked()
                {
                    model.ui_state.confirm_clear_cache = true;
                }
                if theme::compact_button(
                    ui,
                    "按规则清理",
                    false,
                    model.cache_usage.file_count > 0,
                )
                .clicked()
                {
                    actions.push(SettingAction::RunCacheCleanup);
                }
            }
        });

        if !model.cache_entries.is_empty() {
            for entry in model.cache_entries.iter().rev().take(8) {
                row_divider(ui);
                let sub = format!("大小 {}", format_bytes(entry.size_bytes));
                setting_row(ui, &entry.file_name, Some(&sub), |ui| {
                    if theme::danger_button(ui, "删除", true).clicked() {
                        actions.push(SettingAction::DeleteCacheEntry(entry.file_name.clone()));
                    }
                });
            }
        }
    });

    if let Some((ok, msg)) = &model.ui_state.cache_feedback {
        ui.add_space(8.0);
        notice_banner(
            ui,
            msg,
            if *ok {
                theme::STATUS_GOOD_FG
            } else {
                theme::STATUS_BAD_FG
            },
            if *ok {
                theme::STATUS_GOOD_BG
            } else {
                theme::STATUS_BAD_BG
            },
        );
    }

    // 审计四文本文字历史
    section_heading(ui, "文字历史与审计四文本（仅含文本与纠错记录，不含原始录音）");
    card(ui, |ui| {
        setting_row(
            ui,
            "保存本地审计历史",
            Some("每次上屏保存四份文本（原始定稿 / 纠错后 / 润色后 / 实际上屏）与纠错明细，关缓存时仍完整可用。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.history.enabled).changed() {
                    actions.push(SettingAction::SaveHistoryConfig);
                }
            },
        );
        if model.config.history.enabled {
            row_divider(ui);
            setting_row(ui, "最多保留条数", Some("超出上限时自动滚动裁剪最早记录。"), |ui| {
                ui.label(theme::text_regular("条", theme::FONT_CAPTION, theme::TEXT_SECONDARY));
                if ui
                    .add(
                        egui::DragValue::new(&mut model.config.history.max_entries)
                            .range(10..=100_000)
                            .speed(50),
                    )
                    .changed()
                {
                    actions.push(SettingAction::SaveHistoryConfig);
                }
            });
        }
        row_divider(ui);
        let hist_sub = format!("当前已保存 {} 条审计记录。", model.audit_records.len());
        setting_row(ui, "历史记录管理", Some(&hist_sub), |ui| {
            if model.ui_state.confirm_clear_history {
                if theme::compact_button(ui, "取消", false, true).clicked() {
                    model.ui_state.confirm_clear_history = false;
                }
                if theme::danger_button(ui, "确认清空历史", true).clicked() {
                    model.ui_state.confirm_clear_history = false;
                    actions.push(SettingAction::ClearAllHistory);
                }
            } else {
                if theme::danger_button(ui, "清空全部历史", !model.audit_records.is_empty())
                    .clicked()
                {
                    model.ui_state.confirm_clear_history = true;
                }
                if theme::compact_button(ui, "刷新", false, true).clicked() {
                    actions.push(SettingAction::ReloadAuditHistory);
                }
            }
        });

        row_divider(ui);
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(theme::text_medium("筛选：", theme::FONT_CAPTION, theme::TEXT_SECONDARY));
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.history_search)
                            .desired_width(260.0)
                            .hint_text("按文本关键词搜索历史"),
                    );
                });
            });

        let query = model.ui_state.history_search.trim();
        let filtered: Vec<&AuditRecord> = model
            .audit_records
            .iter()
            .rev()
            .filter(|r| {
                query.is_empty()
                    || r.raw_commit.contains(query)
                    || r.after_polish.contains(query)
                    || r.injected_text.contains(query)
            })
            .take(15)
            .collect();

        if filtered.is_empty() {
            row_divider(ui);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.label(theme::text_regular(
                        "暂无匹配的文字历史记录。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                });
        } else {
            for rec in filtered {
                row_divider(ui);
                let expanded = model.ui_state.expanded_audit_id == Some(rec.id);
                let status_txt = if rec.injection_succeeded {
                    "上屏成功"
                } else {
                    "上屏失败/降级"
                };
                let title = if rec.after_polish.chars().count() > 42 {
                    let s: String = rec.after_polish.chars().take(42).collect();
                    format!("{s}…")
                } else {
                    rec.after_polish.clone()
                };
                let sub = format!(
                    "#{} · {} · {} · {} · 纠错 {} 处",
                    rec.id,
                    rec.lang,
                    rec.injection_mode,
                    status_txt,
                    rec.edits.len()
                );
                setting_row(ui, &title, Some(&sub), |ui| {
                    if theme::danger_button(ui, "删除", true).clicked() {
                        actions.push(SettingAction::DeleteAuditRecord(rec.id));
                    }
                    let toggle_lbl = if expanded { "收起四文本" } else { "查看四文本" };
                    if theme::compact_button(ui, toggle_lbl, false, true).clicked() {
                        model.ui_state.expanded_audit_id =
                            if expanded { None } else { Some(rec.id) };
                    }
                });
                if expanded {
                    egui::Frame::new()
                        .fill(theme::BG_PANEL_SUBTLE)
                        .inner_margin(Margin::symmetric(20, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.add(
                                egui::Label::new(theme::text_regular(
                                    format!("① 原始定稿：{}", rec.raw_commit),
                                    theme::FONT_CAPTION,
                                    theme::TEXT_SECONDARY,
                                ))
                                .wrap(),
                            );
                            ui.add(
                                egui::Label::new(theme::text_regular(
                                    format!("② 纠错后：{}", rec.after_correction),
                                    theme::FONT_CAPTION,
                                    theme::TEXT_PRIMARY,
                                ))
                                .wrap(),
                            );
                            ui.add(
                                egui::Label::new(theme::text_regular(
                                    format!("③ 润色后：{}", rec.after_polish),
                                    theme::FONT_CAPTION,
                                    theme::TEXT_PRIMARY,
                                ))
                                .wrap(),
                            );
                            let inj_disp = if rec.injected_text.is_empty() {
                                format!(
                                    "（未注入：{}）",
                                    rec.injection_error.as_deref().unwrap_or("无权限或已降级")
                                )
                            } else {
                                rec.injected_text.clone()
                            };
                            ui.add(
                                egui::Label::new(theme::text_regular(
                                    format!("④ 实际上屏：{inj_disp}"),
                                    theme::FONT_CAPTION,
                                    if rec.injection_succeeded {
                                        theme::STATUS_GOOD_FG
                                    } else {
                                        theme::STATUS_BAD_FG
                                    },
                                ))
                                .wrap(),
                            );
                            for edit in &rec.edits {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(theme::text_regular(
                                        format!(
                                            "  • 「{}」→「{}」（{}，置信 {:.2}）",
                                            edit.source, edit.target, edit.reason, edit.confidence
                                        ),
                                        theme::FONT_MICRO,
                                        theme::TEXT_SECONDARY,
                                    ));
                                    if theme::compact_button(ui, "拉黑此纠错", false, true).clicked()
                                    {
                                        actions.push(SettingAction::AddBlacklist {
                                            source: edit.source.clone(),
                                            target: Some(edit.target.clone()),
                                            reason: Some(format!("由审计记录 #{} 一键拉黑", rec.id)),
                                        });
                                    }
                                });
                            }
                        });
                }
            }
        }
    });
}

// ============================================================================
// 8. 高级页
// ============================================================================
fn page_advanced(
    ui: &mut egui::Ui,
    model: &mut SettingsModel<'_>,
    actions: &mut Vec<SettingAction>,
) {
    // 顶部实时诊断区（1 分钟自查，托盘「权限与诊断…」直达；绝不含录音与转写内容）
    ui.label(theme::text_semibold(
        "实时权限与链路诊断（1 分钟自查 · 不含录音与转写内容）",
        theme::FONT_SECTION_TITLE,
        theme::TEXT_PRIMARY,
    ));
    ui.add_space(8.0);
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;

                // 三项权限速览条
                ui.horizontal_wrapped(|ui| {
                    let mic_ok = matches!(
                        model.mic_permission,
                        MicPermissionStatus::Authorized | MicPermissionStatus::Unknown
                    );
                    theme::tag_pill(
                        ui,
                        &format!("麦克风：{}", model.mic_permission.label()),
                        if mic_ok {
                            theme::STATUS_GOOD_FG
                        } else {
                            theme::STATUS_BAD_FG
                        },
                        if mic_ok {
                            theme::STATUS_GOOD_BG
                        } else {
                            theme::STATUS_BAD_BG
                        },
                    );
                    theme::tag_pill(
                        ui,
                        if model.input_monitoring_trusted {
                            "输入监控：已授权"
                        } else {
                            "输入监控：未授权"
                        },
                        if model.input_monitoring_trusted {
                            theme::STATUS_GOOD_FG
                        } else {
                            theme::STATUS_BAD_FG
                        },
                        if model.input_monitoring_trusted {
                            theme::STATUS_GOOD_BG
                        } else {
                            theme::STATUS_BAD_BG
                        },
                    );
                    let ax_ok = model.accessibility_permission.is_granted();
                    theme::tag_pill(
                        ui,
                        if ax_ok {
                            "辅助功能：已授权"
                        } else {
                            "辅助功能：未授权"
                        },
                        if ax_ok {
                            theme::STATUS_GOOD_FG
                        } else {
                            theme::STATUS_BAD_FG
                        },
                        if ax_ok {
                            theme::STATUS_GOOD_BG
                        } else {
                            theme::STATUS_BAD_BG
                        },
                    );
                    let tap_ok = model.hotkey_diagnostics.simulated_only
                        || model.hotkey_diagnostics.is_effectively_active();
                    theme::tag_pill(
                        ui,
                        &format!("热键 Tap：{}", model.hotkey_diagnostics.tap_state_label()),
                        if tap_ok {
                            theme::STATUS_GOOD_FG
                        } else {
                            theme::STATUS_BAD_FG
                        },
                        if tap_ok {
                            theme::STATUS_GOOD_BG
                        } else {
                            theme::STATUS_BAD_BG
                        },
                    );
                });

                // 三个核心诊断计数速览条（总原始事件 / 物理 Fn 计数 / 备用键计数）
                let hd = model.hotkey_diagnostics;
                ui.horizontal_wrapped(|ui| {
                    theme::tag_pill(
                        ui,
                        &format!(
                            "原始事件：FlagsChanged {} / KeyDown {} / KeyUp {}",
                            hd.raw_flags_changed_count, hd.raw_key_down_count, hd.raw_key_up_count
                        ),
                        theme::TEXT_PRIMARY,
                        theme::BG_PANEL_SUBTLE,
                    );
                    theme::tag_pill(
                        ui,
                        &format!("物理 Fn 计数：{}", hd.fn_event_count),
                        if hd.fn_event_count > 0 {
                            theme::STATUS_GOOD_FG
                        } else {
                            theme::STATUS_WARN_FG
                        },
                        if hd.fn_event_count > 0 {
                            theme::STATUS_GOOD_BG
                        } else {
                            theme::STATUS_WARN_BG
                        },
                    );
                    theme::tag_pill(
                        ui,
                        &format!("备用键计数：{}", hd.fallback_event_count),
                        if hd.fallback_event_count > 0 {
                            theme::STATUS_GOOD_FG
                        } else {
                            theme::TEXT_SECONDARY
                        },
                        if hd.fallback_event_count > 0 {
                            theme::STATUS_GOOD_BG
                        } else {
                            theme::BG_PANEL_SUBTLE
                        },
                    );
                    theme::tag_pill(
                        ui,
                        &format!("Tap 被禁次数：{}", hd.total_disabled_count()),
                        if hd.total_disabled_count() == 0 {
                            theme::STATUS_GOOD_FG
                        } else {
                            theme::STATUS_BAD_FG
                        },
                        if hd.total_disabled_count() == 0 {
                            theme::STATUS_GOOD_BG
                        } else {
                            theme::STATUS_BAD_BG
                        },
                    );
                });

                if let Some(copy_warn) = model.multi_copy_warning {
                    notice_banner(ui, copy_warn, theme::STATUS_WARN_FG, theme::STATUS_WARN_BG);
                }

                // 自动判定口径：其他键/备用键可送达但物理 Fn 恒为 0 -> 提示该键盘/系统不向第三方 Tap 投递 Fn 并提供一键切换
                if !cfg!(windows)
                    && (hd.raw_flags_changed_count + hd.raw_key_down_count) > 0
                    && hd.fallback_event_count > 0
                    && hd.fn_event_count == 0
                {
                    theme::notice_frame(theme::STATUS_BAD_BG, theme::STATUS_BAD_FG).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::text_regular(
                                "诊断判定：已收到其他按键与备用键事件，但 Fn 事件计数仍为 0，说明当前键盘或系统路径未向第三方 Tap 投递 Fn，建议切换默认触发键：",
                                theme::FONT_CONTROL,
                                theme::STATUS_BAD_FG,
                            ));
                            if theme::compact_button(ui, "切至 Option + Space", true, true)
                                .clicked()
                            {
                                actions.push(SettingAction::SwitchPrimaryTo(
                                    TriggerKeySetting::MacOptionSpace,
                                ));
                            }
                            if theme::compact_button(ui, "切至 Right Option", false, true).clicked()
                            {
                                actions.push(SettingAction::SwitchPrimaryTo(
                                    TriggerKeySetting::MacRightOption,
                                ));
                            }
                        });
                    });
                }

                // 快捷操作栏
                ui.horizontal_wrapped(|ui| {
                    if theme::compact_button(ui, "刷新并重连热键", true, true).clicked() {
                        actions.push(SettingAction::RefreshPermissions);
                    }
                    if theme::compact_button(ui, "合成 Fn 自测", false, true).clicked() {
                        actions.push(SettingAction::RunSyntheticFnSelfTest {
                            dispatch_to_pipeline: false,
                        });
                    }
                    if theme::compact_button(
                        ui,
                        "合成 Fn 触发录音测试",
                        false,
                        !model.live_pipeline_active,
                    )
                    .clicked()
                    {
                        actions.push(SettingAction::RunSyntheticFnSelfTest {
                            dispatch_to_pipeline: true,
                        });
                    }
                    if theme::compact_button(
                        ui,
                        if model.mic_monitor_snapshot.running {
                            "停止测音"
                        } else {
                            "测麦克风电平"
                        },
                        model.mic_monitor_snapshot.running,
                        !model.live_pipeline_active,
                    )
                    .clicked()
                    {
                        actions.push(SettingAction::ToggleMicMonitor);
                    }
                    if theme::compact_button(ui, "一键复制诊断文本", false, true).clicked() {
                        actions.push(SettingAction::CopyDiagnosticSummary);
                    }
                    if !cfg!(windows)
                        && theme::compact_button(ui, "复制 TCC 重置命令", false, true).clicked()
                    {
                        actions.push(SettingAction::CopyTccResetCommand);
                    }
                    if theme::compact_button(ui, "打开日志目录", false, true).clicked() {
                        actions.push(SettingAction::OpenLogsFolder);
                    }
                });

                if !cfg!(windows) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::text_regular(
                            "直达系统设置：",
                            theme::FONT_CAPTION,
                            theme::TEXT_SECONDARY,
                        ));
                        if theme::compact_button(ui, "麦克风", false, true).clicked() {
                            actions.push(SettingAction::OpenSystemSettings(
                                SystemSettingsPane::Microphone,
                            ));
                        }
                        if theme::compact_button(ui, "输入监控", false, true).clicked() {
                            actions.push(SettingAction::OpenSystemSettings(
                                SystemSettingsPane::InputMonitoring,
                            ));
                        }
                        if theme::compact_button(ui, "辅助功能", false, true).clicked() {
                            actions.push(SettingAction::OpenSystemSettings(
                                SystemSettingsPane::Accessibility,
                            ));
                        }
                    });
                }

                // 详细诊断文本块（纯状态数据，不含录音与转写）
                let hd = model.hotkey_diagnostics;
                let mon = model.mic_monitor_snapshot;
                let mode_str = match model.config.listen.activation_mode {
                    ActivationModeSetting::PushToTalk => "按住说话 (PushToTalk)".to_owned(),
                    ActivationModeSetting::Toggle => "点按切换 (Toggle)".to_owned(),
                    ActivationModeSetting::HoldOrToggle => format!(
                        "混合模式 (HoldOrToggle, 阈值 {} ms)",
                        model.config.listen.hold_threshold_ms
                    ),
                };
                let last_ev_time = hd
                    .last_event_unix_ms
                    .map(|ms| format!("unix_ms={ms}"))
                    .unwrap_or_else(|| "无".to_owned());
                let cur_rms = if model.live_pipeline_active {
                    model.live_audio_level
                } else {
                    mon.rms
                };
                let cur_db = if model.live_pipeline_active || mon.running {
                    rms_to_dbfs(cur_rms)
                } else {
                    -60.0
                };
                let last_raw_line = hd
                    .last_raw_event
                    .as_ref()
                    .map(|s| s.short_summary())
                    .unwrap_or_else(|| "尚未收到任何原始 Tap 按键事件".to_owned());
                let raw_log_path = hd
                    .event_log_path
                    .as_deref()
                    .unwrap_or("未启用");
                let diag_rows = [
                    format!(
                        "权限三态：麦克风={} | 输入监控={} | 辅助功能={}",
                        model.mic_permission.label(),
                        if model.input_monitoring_trusted {
                            "已授权"
                        } else {
                            "未授权"
                        },
                        if model.accessibility_permission.is_granted() {
                            "已授权"
                        } else {
                            "未授权"
                        }
                    ),
                    format!(
                        "热键 Tap：{}（placement={} mask={} add={} run={} created={} running={} enabled={} perm={} ticks={} 禁用超时={} 禁用输入={} 重启成功={} 重启失败={}）",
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
                        hd.reenable_failed_count
                    ),
                    format!(
                        "原始事件计数：FlagsChanged={} | KeyDown={} | KeyUp={} | 物理Fn={} | 备用键={} | 日志丢弃={}",
                        hd.raw_flags_changed_count,
                        hd.raw_key_down_count,
                        hd.raw_key_up_count,
                        hd.fn_event_count,
                        hd.fallback_event_count,
                        hd.raw_dropped_log_count
                    ),
                    format!("最近原始事件：{last_raw_line}"),
                    format!(
                        "最近解码事件（{}）：{}",
                        last_ev_time, hd.last_event_summary
                    ),
                    format!("最近状态机迁移：{}", model.last_sm_transition),
                    format!(
                        "最近捕获目标：{}（流式修订 {} 次，重打 {} 字，首响应 {}）",
                        model.captured_target_summary,
                        model.streaming_revision_count,
                        model.streaming_retyped_chars,
                        model
                            .hotkey_to_listening_ms
                            .map(|ms| format!("{ms:.1} ms"))
                            .unwrap_or_else(|| "暂无".to_owned()),
                    ),
                    format!("小机器人锚定位置（底部居中固定）：{}", model.caret_anchor_summary),
                    format!(
                        "触发配置：主键={} | 备用={} | 模式={} | FnLock反转自适应={}",
                        model.config.listen.primary_key.label(),
                        model.config.listen.fallback_key.label(),
                        mode_str,
                        if hd.fn_lock_inverted_detected {
                            "已启用反转兼容"
                        } else {
                            "正常"
                        }
                    ),
                    format!(
                        "麦克风链路：{}（{}）| 电平：{:.1} dBFS (RMS {:.4}, Peak {:.4}, 帧 {} / 有效 {})",
                        model.mic_health.short_label(),
                        model.mic_health.detail(),
                        cur_db,
                        cur_rms,
                        mon.peak,
                        mon.frames_received,
                        mon.non_zero_frames
                    ),
                    format!("原始事件日志：{raw_log_path}"),
                    format!(
                        "应用身份：LexVox v{} | Bundle ID={} | CDHash={} | 可执行文件={}",
                        env!("CARGO_PKG_VERSION"),
                        model.bundle_id,
                        model.app_cdhash,
                        model.exe_path
                    ),
                ];

                egui::Frame::new()
                    .fill(theme::BG_PANEL_SUBTLE)
                    .stroke(Stroke::new(1.0, theme::BORDER_LINE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for line in diag_rows {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line)
                                        .font(theme::font_mono(theme::FONT_CAPTION))
                                        .color(theme::TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                        }
                        if let Some(err) = &hd.last_error {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("热键错误：{err}"))
                                        .font(theme::font_mono(theme::FONT_CAPTION))
                                        .color(theme::STATUS_BAD_FG),
                                )
                                .wrap(),
                            );
                        }
                        if let Some(st) = model.last_self_test {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("合成 Fn 自测：{}", st.summary))
                                        .font(theme::font_mono(theme::FONT_CAPTION))
                                        .color(theme::STATUS_GOOD_FG),
                                )
                                .wrap(),
                            );
                        }
                        if let Some(guard) = model.stream_guard_notice {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("流式防串扰守卫：{guard}"))
                                        .font(theme::font_mono(theme::FONT_CAPTION))
                                        .color(theme::STATUS_WARN_FG),
                                )
                                .wrap(),
                            );
                        }
                        if !model.dismissed_errors.is_empty() {
                            ui.add_space(4.0);
                            ui.label(theme::text_medium(
                                format!(
                                    "已关闭浮窗错误留痕（共 {} 条，点击浮窗 × 后转入此处备查）：",
                                    model.dismissed_errors.len()
                                ),
                                theme::FONT_CAPTION,
                                theme::STATUS_BAD_FG,
                            ));
                            for entry in model.dismissed_errors.iter().rev().take(6) {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("• {entry}"))
                                            .font(theme::font_mono(theme::FONT_CAPTION))
                                            .color(theme::STATUS_BAD_FG),
                                    )
                                    .wrap(),
                                );
                            }
                        }
                    });
            });
    });

    section_heading(ui, "引擎与性能");
    card(ui, |ui| {
        setting_row(
            ui,
            "低功耗模式（low_cpu）",
            Some("直接作用于 TinyASR 会话。开启（默认）将长句流式 RTF 控制在 ~0.12（首字约 657ms）；关闭可降低部分首字延迟但长句 RTF 升高，下次会话生效。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.engine.low_cpu).changed() {
                    actions.push(SettingAction::SaveEngineLowCpu);
                }
            },
        );
        row_divider(ui);
        setting_row(
            ui,
            "识别线程数",
            Some("自动模式默认取性能核上限 4；空闲时修改将立即重载活动模型以生效。"),
            |ui| {
                ui.add_enabled_ui(!model.live_pipeline_active && !model.model_loading, |ui| {
                    if theme::segmented_control(
                        ui,
                        &mut model.config.engine.threads,
                        &[(0, "自动"), (1, "1"), (2, "2"), (4, "4"), (8, "8")],
                    ) {
                        actions.push(SettingAction::SaveEngineThreads);
                    }
                });
            },
        );
        row_divider(ui);
        let eff_score = model.config.lexicon.effective_bias_score();
        setting_row(
            ui,
            "偏置分数微调",
            Some(&format!(
                "当前生效分值：{eff_score:.2}（默认按档位：标准 1.3 / 强 1.7；下次识别会话生效）。"
            )),
            |ui| {
                if model.config.lexicon.bias_score_override.is_some()
                    && theme::compact_button(ui, "恢复档位默认", false, true).clicked()
                {
                    model.config.lexicon.bias_score_override = None;
                    actions.push(SettingAction::SaveLexiconConfig);
                }
                let mut val = model
                    .config
                    .lexicon
                    .bias_score_override
                    .unwrap_or_else(|| model.config.lexicon.bias_strength.default_score().max(0.5));
                if ui
                    .add(
                        egui::DragValue::new(&mut val)
                            .range(0.1..=5.0)
                            .speed(0.1)
                            .fixed_decimals(1),
                    )
                    .changed()
                {
                    model.config.lexicon.bias_score_override = Some(val);
                    actions.push(SettingAction::SaveLexiconConfig);
                }
            },
        );
    });

    section_heading(ui, "诊断与审计");
    card(ui, |ui| {
        setting_row(
            ui,
            "诊断日志级别",
            Some("写入本地滚动诊断日志，始终不记录音频与转写内容。"),
            |ui| {
                if theme::segmented_control(
                    ui,
                    &mut model.config.advanced.log_level,
                    &[
                        (LogLevel::Error, "ERROR"),
                        (LogLevel::Warn, "WARN"),
                        (LogLevel::Info, "INFO"),
                        (LogLevel::Debug, "DEBUG"),
                    ],
                ) {
                    actions.push(SettingAction::SaveLogLevel);
                }
            },
        );
        row_divider(ui);
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(theme::text_medium(
                    "导出脱敏诊断日志（导出前自动将路径中的用户名替换为 <USER>）",
                    theme::FONT_BODY,
                    theme::TEXT_PRIMARY,
                ));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut model.ui_state.diag_export_path)
                            .desired_width((ui.available_width() - 210.0).max(200.0)),
                    );
                    if theme::compact_button(ui, "浏览…", false, true).clicked() {
                        actions.push(SettingAction::PickDiagExportPath);
                    }
                    if theme::compact_button(ui, "导出日志", true, true).clicked() {
                        let dest = PathBuf::from(model.ui_state.diag_export_path.trim());
                        actions.push(SettingAction::ExportDiagnosticLog(dest));
                    }
                });
            });
        row_divider(ui);
        let audit_sub = format!(
            "当前共 {} 条审计四文本记录（不含任何原始录音）。",
            model.audit_records.len()
        );
        setting_row(ui, "审计日志查看与清空", Some(&audit_sub), |ui| {
            if model.ui_state.confirm_clear_audit_in_adv {
                if theme::compact_button(ui, "取消", false, true).clicked() {
                    model.ui_state.confirm_clear_audit_in_adv = false;
                }
                if theme::danger_button(ui, "确认清空", true).clicked() {
                    model.ui_state.confirm_clear_audit_in_adv = false;
                    actions.push(SettingAction::ClearAllHistory);
                }
            } else {
                if theme::danger_button(ui, "清空审计日志", !model.audit_records.is_empty())
                    .clicked()
                {
                    model.ui_state.confirm_clear_audit_in_adv = true;
                }
                if theme::compact_button(ui, "查看详情", false, true).clicked() {
                    *model.tab = Tab::Cache;
                }
            }
        });
        row_divider(ui);
        // 诊断版本信息（应用、引擎、锁定 rev、活动模型、词库版本）
        egui::Frame::new()
            .fill(theme::BG_PANEL_SUBTLE)
            .inner_margin(Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                let active_disp = if model.active_model_label.is_empty() {
                    "未加载".to_owned()
                } else {
                    format!(
                        "{}（id={}）",
                        model.active_model_label,
                        model.active_model_id.unwrap_or("未知")
                    )
                };
                let diag_lines = [
                    format!("应用版本：LexVox v{}", env!("CARGO_PKG_VERSION")),
                    format!(
                        "识别引擎：TinyASR API v{}（锁定 rev {}）",
                        tinyasr_api_version(),
                        TINYASR_LOCKED_REV
                    ),
                    format!("当前模型：{active_disp}"),
                    format!(
                        "内置词库：chinese-legal-terms@{}（{} 词 / {} 板块）",
                        &LEXICON_SOURCE_COMMIT[..8],
                        model.lexicon_stats.raw_term_count,
                        model.lexicon_stats.sector_count
                    ),
                    format!("数据目录：{}", model.store_dirs.root.display()),
                ];
                for line in diag_lines {
                    ui.label(
                        RichText::new(line)
                            .font(theme::font_mono(theme::FONT_CAPTION))
                            .color(theme::TEXT_SECONDARY),
                    );
                }
            });
    });

    if let Some((ok, msg)) = &model.ui_state.diag_feedback {
        ui.add_space(8.0);
        notice_banner(
            ui,
            msg,
            if *ok {
                theme::STATUS_GOOD_FG
            } else {
                theme::STATUS_BAD_FG
            },
            if *ok {
                theme::STATUS_GOOD_BG
            } else {
                theme::STATUS_BAD_BG
            },
        );
    }

    section_heading(ui, "本地转写脚本（transcription hook，spec §7.4）");
    card(ui, |ui| {
        setting_row(
            ui,
            "启用本地转写脚本",
            Some("默认关闭；启用后润色定稿将经 stdin 传入该本地可执行脚本并读取 stdout，超时（3 秒）或失败自动回退原文。"),
            |ui| {
                if theme::toggle_switch(ui, &mut model.config.advanced.hook_enabled).changed() {
                    actions.push(SettingAction::SaveHookConfig);
                }
            },
        );
        if model.config.advanced.hook_enabled {
            row_divider(ui);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    notice_banner(
                        ui,
                        "隐私提示：启用本地脚本即意味着转写文本将离开本应用进程，请仅指向您信任的本机脚本。",
                        theme::STATUS_WARN_FG,
                        theme::STATUS_WARN_BG,
                    );
                    ui.horizontal(|ui| {
                        ui.label(theme::text_medium(
                            "脚本路径：",
                            theme::FONT_CAPTION,
                            theme::TEXT_PRIMARY,
                        ));
                        ui.add(
                            egui::TextEdit::singleline(&mut model.ui_state.hook_path_input)
                                .desired_width((ui.available_width() - 210.0).max(200.0))
                                .hint_text("输入可执行脚本绝对路径"),
                        );
                        if theme::compact_button(ui, "浏览…", false, true).clicked() {
                            actions.push(SettingAction::PickHookPath);
                        }
                        if theme::compact_button(ui, "应用", true, true).clicked() {
                            model.config.advanced.hook_path =
                                model.ui_state.hook_path_input.trim().to_owned();
                            actions.push(SettingAction::SaveHookConfig);
                        }
                    });
                });
        }
    });
}

// ============================================================================
// 9. 关于页
// ============================================================================
fn page_about(ui: &mut egui::Ui, model: &SettingsModel<'_>) {
    ui.vertical_centered(|ui| {
        ui.add_space(10.0);
        ui.add(egui::Image::new(&model.textures.mascot_a).fit_to_exact_size(Vec2::splat(108.0)));
        ui.add_space(10.0);
        ui.label(theme::text_semibold(
            "法锤语音输入法",
            19.0,
            theme::TEXT_PRIMARY,
        ));
        ui.add_space(2.0);
        ui.label(theme::text_regular(
            format!(
                "LexVox v{} · 全本地实时法律语音输入工具",
                env!("CARGO_PKG_VERSION")
            ),
            theme::FONT_CAPTION,
            theme::TEXT_SECONDARY,
        ));
    });

    section_heading(ui, "识别引擎与锁定版本");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(theme::text_medium(
                    format!(
                        "TinyASR · API v{} · Apache-2.0（TelegramMessenger / dkaraush）",
                        tinyasr_api_version()
                    ),
                    theme::FONT_CONTROL,
                    theme::TEXT_PRIMARY,
                ));
                ui.label(
                    RichText::new(format!("锁定提交：{TINYASR_LOCKED_REV}"))
                        .font(theme::font_mono(theme::FONT_CAPTION))
                        .color(theme::TEXT_SECONDARY),
                );
                ui.label(
                    RichText::new("https://github.com/dkaraush/tinyasr")
                        .font(theme::font_mono(theme::FONT_CAPTION))
                        .color(theme::TEXT_SECONDARY),
                );
                ui.label(theme::text_regular(
                    "关联数据与组件署名：YODAS v3 · CC BY 3.0　|　Silero VAD · MIT",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
            });
    });

    section_heading(ui, "词库来源与开源依赖许可署名");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(theme::text_medium(
                    format!(
                        "chinese-legal-terms · {}（作者 SenryLee，{} 词条 / {} 板块）",
                        LEXICON_LICENSE,
                        model.lexicon_stats.raw_term_count,
                        model.lexicon_stats.sector_count
                    ),
                    theme::FONT_CONTROL,
                    theme::TEXT_PRIMARY,
                ));
                ui.label(
                    RichText::new(format!(
                        "{LEXICON_SOURCE_URL}（锁定 commit {LEXICON_SOURCE_COMMIT}）"
                    ))
                    .font(theme::font_mono(theme::FONT_CAPTION))
                    .color(theme::TEXT_SECONDARY),
                );
                ui.add(
                    egui::Label::new(theme::text_regular(
                        "修改说明：依据 CC BY 4.0 署名并声明修改——构建期去重清洗为 TSV 索引，运行时对少数非规范异形（如「赠予」→「赠与」）叠加可审计法定用语规范层。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
            });
        row_divider(ui);
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(theme::text_medium(
                    "pinyin crate · v0.11.0 · MIT 许可证（mozillazg/rust-pinyin）",
                    theme::FONT_CONTROL,
                    theme::TEXT_PRIMARY,
                ));
                ui.label(theme::text_regular(
                    "用于离线构建普通话全拼、带声调与多音字同音/近音索引。",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
            });
    });

    section_heading(ui, "隐私与离线运行口径");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    egui::Label::new(theme::text_regular(
                        "本应用为纯本地离线语音输入工具：不上传音频或文本、无云端识别、无账号体系、无遥测，亦不连接联网自动更新服务。",
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ))
                    .wrap(),
                );
            });
    });
}

/// 绘制实时麦克风输入电平条（-60..0 dBFS，绿→黄→红分段）。
fn paint_mic_level_bar(ui: &mut egui::Ui, rms: f32, peak: f32, active: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(150.0, 14.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), theme::BG_PANEL_SUBTLE);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, theme::BORDER_LINE),
        egui::StrokeKind::Inside,
    );
    if !active {
        return;
    }
    let db = rms_to_dbfs(rms);
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    let fill_w = (rect.width() - 4.0) * frac;
    if fill_w > 1.0 {
        let color = if db > -6.0 {
            theme::STATUS_BAD_FG
        } else if db > -18.0 {
            theme::STATUS_WARN_FG
        } else {
            theme::STATUS_GOOD_FG
        };
        let fill_rect = Rect::from_min_size(
            Pos2::new(rect.min.x + 2.0, rect.min.y + 2.0),
            Vec2::new(fill_w, rect.height() - 4.0),
        );
        painter.rect_filled(fill_rect, CornerRadius::same(3), color);
    }
    let peak_db = rms_to_dbfs(peak);
    let peak_frac = ((peak_db + 60.0) / 60.0).clamp(0.0, 1.0);
    if peak_frac > 0.02 {
        let px = rect.min.x + 2.0 + (rect.width() - 4.0) * peak_frac;
        painter.line_segment(
            [Pos2::new(px, rect.min.y + 1.0), Pos2::new(px, rect.max.y - 1.0)],
            Stroke::new(1.5, theme::TEXT_PRIMARY),
        );
    }
}

fn platform_trigger_key_settings() -> &'static [TriggerKeySetting] {
    if cfg!(windows) {
        &[
            TriggerKeySetting::WinRightCtrl,
            TriggerKeySetting::WinCtrlSpace,
        ]
    } else {
        &[
            TriggerKeySetting::MacFn,
            TriggerKeySetting::MacOptionSpace,
            TriggerKeySetting::MacRightOption,
        ]
    }
}

/// 将存储层触发键配置转换为热键运行时枚举。
pub fn to_hotkey_key(setting: TriggerKeySetting) -> TriggerKey {
    match setting {
        TriggerKeySetting::MacFn => TriggerKey::MacFn,
        TriggerKeySetting::MacOptionSpace => TriggerKey::MacOptionSpace,
        TriggerKeySetting::MacRightOption => TriggerKey::MacRightOption,
        TriggerKeySetting::WinRightCtrl => TriggerKey::WinRightCtrl,
        TriggerKeySetting::WinCtrlSpace => TriggerKey::WinCtrlSpace,
    }
}

/// 将热键运行时枚举转换为存储层触发键配置。
pub fn from_hotkey_key(key: TriggerKey) -> TriggerKeySetting {
    match key {
        TriggerKey::MacFn => TriggerKeySetting::MacFn,
        TriggerKey::MacOptionSpace => TriggerKeySetting::MacOptionSpace,
        TriggerKey::MacRightOption => TriggerKeySetting::MacRightOption,
        TriggerKey::WinRightCtrl => TriggerKeySetting::WinRightCtrl,
        TriggerKey::WinCtrlSpace => TriggerKeySetting::WinCtrlSpace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_groups_cover_all_nine_prototype_tabs() {
        let count: usize = NAV_GROUPS.iter().map(|(_, tabs)| tabs.len()).sum();
        assert_eq!(count, 9);
    }

    #[test]
    fn settings_geometry_clamps_to_screen_visible_area() {
        let (sz, pos) = clamp_settings_geometry([1200.0, 900.0], Some([1000.0, 800.0]), (1280.0, 800.0));
        assert!(sz[0] <= 1280.0 - 32.0);
        assert!(sz[1] <= 800.0 - 64.0);
        let p = pos.unwrap();
        assert!(p[0] >= 12.0 && p[0] + sz[0] <= 1280.0 - 12.0 + 0.1);
        assert!(p[1] >= 32.0 && p[1] + sz[1] <= 800.0 - 16.0 + 0.1);
    }

    #[test]
    fn cli_tab_parser_covers_all_nine_tabs() {
        for (name, expected) in [
            ("general", Tab::General),
            ("listen", Tab::Listen),
            ("models", Tab::Models),
            ("lexicon", Tab::Lexicon),
            ("input", Tab::Input),
            ("duration", Tab::Duration),
            ("cache", Tab::Cache),
            ("advanced", Tab::Advanced),
            ("about", Tab::About),
        ] {
            assert_eq!(Tab::from_cli_name(name), Some(expected));
        }
    }
}
