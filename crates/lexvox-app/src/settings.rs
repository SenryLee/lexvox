//! 设置窗口九页视图（原型对照：assets/design/ui/settings.html 与 docs/spec.md §10.2）。
//! 仅「识别与模型」页的打开目录、重新扫描与校验列表接入真实后端；其余尚未接通项显式标注「即将推出」。

use crate::{
    assets::BrandTextures,
    theme::{self, Glyph},
    voice_icon::{self, VoiceAnimConfig, VoiceState},
};
use eframe::egui::{
    self, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use lexvox_models::{ModelDirs, Reason, Row, Status};

pub const SETTINGS_SIZE: [f32; 2] = [940.0, 690.0];
pub const SETTINGS_MIN_SIZE: [f32; 2] = [720.0, 520.0];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    General,
    Listen,
    #[default]
    Models,
    Lexicon,
    Input,
    Duration,
    Cache,
    Advanced,
    About,
}

impl Tab {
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

pub struct SettingsModel<'a> {
    pub tab: &'a mut Tab,
    pub dirs: &'a ModelDirs,
    pub rows: &'a [Row],
    pub scanning: bool,
    pub message: &'a str,
    pub textures: &'a BrandTextures,
    pub voice_state: &'a mut VoiceState,
    pub anim: &'a mut VoiceAnimConfig,
    pub elapsed_secs: f64,
    pub active_model_label: &'a str,
    pub hotkey_status_text: &'a str,
    pub audio_status_text: &'a str,
    pub pending_queue_len: usize,
    pub live_pipeline_active: bool,
}

pub struct SettingsActions {
    pub open_folder: bool,
    pub rescan: bool,
    pub simulate_trigger_tap: bool,
    pub clear_pending_queue: bool,
}

pub fn show(ctx: &egui::Context, model: &mut SettingsModel<'_>) -> SettingsActions {
    let mut actions = SettingsActions {
        open_folder: false,
        rescan: false,
        simulate_trigger_tap: false,
        clear_pending_queue: false,
    };

    if *model.tab == Tab::Listen && model.voice_state.is_animated() {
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
            // 右侧 1px 暖灰分隔线（替代默认黑线）
            let panel_rect = ui.max_rect().expand2(Vec2::new(14.0, 20.0));
            ui.painter().line_segment(
                [panel_rect.right_top(), panel_rect.right_bottom()],
                Stroke::new(1.0, theme::BORDER_LINE),
            );

            // 品牌头（A 稿全身形象）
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

            // 侧栏页签列表（左对齐 + 矢量图标 + 悬停态，底部留足状态栏高度）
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

            // 底部本地状态栏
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
                            "本地识别",
                            theme::FONT_CONTROL,
                            theme::TEXT_PRIMARY,
                        ));
                        let sub = if !model.active_model_label.is_empty() {
                            format!("已加载：{}", model.active_model_label)
                        } else if ready_count > 0 {
                            format!("已校验 {ready_count} 个模型 · 正在加载")
                        } else {
                            "未发现可用模型包".to_string()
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
            // 页头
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
                            &format!("悬浮窗当前：{}", model.voice_state.label()),
                            model.voice_state.accent_color(),
                            theme::BG_PANEL_SUBTLE,
                        );
                    }
                });
            });
            ui.add_space(18.0);

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match *model.tab {
                        Tab::General => page_general(ui, model.tab, ready_count),
                        Tab::Listen => page_listen(ui, model, &mut actions),
                        Tab::Models => page_models(ui, model, &mut actions),
                        Tab::Lexicon => page_lexicon(ui),
                        Tab::Input => page_input(ui),
                        Tab::Duration => page_duration(ui),
                        Tab::Cache => page_cache(ui),
                        Tab::Advanced => page_advanced(ui),
                        Tab::About => page_about(ui, model.textures),
                    }
                    ui.add_space(12.0);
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
    ui.add_space(20.0);
    ui.label(theme::text_semibold(
        title,
        theme::FONT_SECTION_TITLE,
        theme::TEXT_PRIMARY,
    ));
    ui.add_space(8.0);
}

fn coming_soon_tag(ui: &mut egui::Ui) {
    theme::tag_pill(ui, "即将推出", theme::STATUS_WARN_FG, theme::STATUS_WARN_BG);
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
    let row_h = if sub.is_some() { 40.0 } else { 32.0 };
    egui::Frame::new()
        .inner_margin(Margin::symmetric(18, 12))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(width, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.set_max_width((width - 240.0).max(200.0));
                        ui.label(theme::text_medium(
                            title,
                            theme::FONT_BODY,
                            theme::TEXT_PRIMARY,
                        ));
                        if let Some(desc) = sub {
                            ui.label(theme::text_regular(
                                desc,
                                theme::FONT_CAPTION,
                                theme::TEXT_SECONDARY,
                            ));
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        control(ui);
                    });
                },
            );
        });
}

fn upcoming_row(ui: &mut egui::Ui, title: &str, sub: Option<&str>, planned_value: &str) {
    setting_row(ui, title, sub, |ui| {
        coming_soon_tag(ui);
        theme::value_chip(ui, planned_value);
    });
}

fn notice_banner(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    theme::notice_frame(bg, fg).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::text_regular(text, theme::FONT_CONTROL, fg));
    });
}

fn page_general(ui: &mut egui::Ui, current_tab: &mut Tab, ready_count: usize) {
    ui.label(theme::text_semibold(
        "启动与显示",
        theme::FONT_SECTION_TITLE,
        theme::TEXT_PRIMARY,
    ));
    ui.add_space(8.0);
    card(ui, |ui| {
        upcoming_row(
            ui,
            "开机启动",
            Some("登录后在后台运行，随时开始口述。"),
            "默认关闭",
        );
        row_divider(ui);
        upcoming_row(ui, "界面语言", None, "跟随系统（简体中文）");
    });

    section_heading(ui, "当前环境");
    card(ui, |ui| {
        let default_key = if cfg!(windows) { "Right Ctrl" } else { "Fn" };
        let key_desc = if cfg!(windows) {
            "Windows 默认使用右侧 Ctrl。"
        } else {
            "macOS 默认使用 Fn 或地球仪键，外接键盘可改备用键。"
        };
        setting_row(ui, "触发键", Some(key_desc), |ui| {
            if theme::action_button(ui, "前往查看", None, false, true).clicked() {
                *current_tab = Tab::Listen;
            }
            theme::keycap(ui, default_key);
        });
        row_divider(ui);
        let model_desc = if ready_count > 0 {
            format!("已发现 {ready_count} 个校验通过的模型包；单活动模型切换将在后续接入。")
        } else {
            "尚未发现可用模型包，可前往「识别与模型」打开模型文件夹。".to_string()
        };
        setting_row(ui, "识别模型", Some(&model_desc), |ui| {
            if theme::action_button(ui, "管理模型", None, false, true).clicked() {
                *current_tab = Tab::Models;
            }
        });
    });

    ui.add_space(14.0);
    notice_banner(
        ui,
        "当前版本已完成桌面壳、美术资产整合与模型目录校验；录音采集、实时转写与上屏将在后续版本接入。",
        theme::STATUS_GOOD_FG,
        theme::STATUS_GOOD_BG,
    );
}

fn page_listen(ui: &mut egui::Ui, model: &mut SettingsModel<'_>, actions: &mut SettingsActions) {
    let default_key = if cfg!(windows) { "Right Ctrl" } else { "Fn" };
    let platform_label = if cfg!(windows) { "Windows" } else { "macOS" };

    // Hero 引导区（C 稿扶耳机引导图）
    theme::hero_frame().show(ui, |ui| {
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            Vec2::new(width, 112.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.vertical(|ui| {
                    ui.label(theme::text_regular(
                        format!("{platform_label} 触发键 · 键盘检测即将推出"),
                        theme::FONT_CAPTION,
                        theme::TEXT_SECONDARY,
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        theme::keycap(ui, default_key);
                        ui.add_space(4.0);
                        ui.label(theme::text_semibold(
                            "点按或按住说话",
                            18.0,
                            theme::TEXT_PRIMARY,
                        ));
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        theme::action_button(ui, "测试触发键", None, true, false);
                        theme::action_button(ui, "更改按键", None, false, false);
                        coming_soon_tag(ui);
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Image::new(&model.textures.guide_c)
                            .fit_to_exact_size(Vec2::splat(96.0)),
                    );
                    let (wave_rect, _) =
                        ui.allocate_exact_size(Vec2::new(64.0, 44.0), Sense::hover());
                    let pattern = [6.0, 12.0, 20.0, 14.0, 28.0, 18.0, 10.0, 24.0, 14.0, 8.0];
                    let center_y = wave_rect.center().y;
                    for (i, h) in pattern.into_iter().enumerate() {
                        let x = wave_rect.min.x + i as f32 * 6.0;
                        let r = Rect::from_min_size(
                            Pos2::new(x, center_y - h * 0.5),
                            Vec2::new(3.0, h),
                        );
                        ui.painter().rect_filled(r, 1.5, theme::HERO_WAVE_BAR);
                    }
                });
            },
        );
    });

    section_heading(ui, "V2 实时听写管线状态与模拟触发");
    card(ui, |ui| {
        setting_row(ui, "热键监听", Some(model.hotkey_status_text), |ui| {
            let btn_label = if model.live_pipeline_active {
                "模拟停止"
            } else {
                "模拟触发聆听"
            };
            if theme::action_button(ui, btn_label, None, true, true).clicked() {
                actions.simulate_trigger_tap = true;
            }
        });
        row_divider(ui);
        setting_row(ui, "音频输入源", Some(model.audio_status_text), |ui| {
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
                actions.clear_pending_queue = true;
            }
        });
    });

    section_heading(ui, "悬浮窗五态预览（待机时可切换演示动画）");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                    voice_icon::paint_voice_icon(
                        ui.painter(),
                        icon_rect,
                        *model.voice_state,
                        *model.anim,
                        model.elapsed_secs,
                    );
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        ui.horizontal_wrapped(|ui| {
                            for state in VoiceState::ALL {
                                let active = *model.voice_state == state;
                                if theme::action_button(ui, state.label(), None, active, true)
                                    .clicked()
                                {
                                    *model.voice_state = state;
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(theme::text_regular(
                                "聆听波形帧率：",
                                theme::FONT_CAPTION,
                                theme::TEXT_SECONDARY,
                            ));
                            for fps in VoiceAnimConfig::PRESET_FPS {
                                let active = model.anim.fps == fps;
                                let label = format!("{fps} FPS");
                                if theme::action_button(ui, &label, None, active, true).clicked() {
                                    model.anim.fps = fps;
                                }
                            }
                            ui.label(theme::text_regular(
                                "（也可右键悬浮窗轮换状态）",
                                theme::FONT_CAPTION,
                                theme::TEXT_SECONDARY,
                            ));
                        });
                    });
                });
            });
    });

    section_heading(ui, "触发方式");
    card(ui, |ui| {
        upcoming_row(
            ui,
            "激活方式",
            Some("短按切换录音，长按松手即停（默认混合模式）。"),
            "混合模式",
        );
        row_divider(ui);
        upcoming_row(
            ui,
            "长按判定时间",
            Some("按住达到此时长后，松开按键即停录。"),
            "300 毫秒",
        );
    });

    section_heading(ui, "设备与提示");
    card(ui, |ui| {
        upcoming_row(ui, "麦克风", None, "跟随系统默认");
        row_divider(ui);
        upcoming_row(ui, "提示音", Some("开始和结束录音时播放短音。"), "关闭");
        row_divider(ui);
        upcoming_row(ui, "悬浮窗显示模式", None, "波形与实时文字");
    });
}

fn page_models(ui: &mut egui::Ui, model: &SettingsModel<'_>, actions: &mut SettingsActions) {
    card(ui, |ui| {
        upcoming_row(
            ui,
            "默认语种",
            Some("换语言时请先停顿，同一句不支持中英混说。"),
            "普通话（简体）",
        );
    });

    ui.add_space(22.0);
    let header_w = ui.available_width();
    ui.allocate_ui_with_layout(
        Vec2::new(header_w, 34.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(theme::text_semibold("本机模型", 16.0, theme::TEXT_PRIMARY));
            if model.scanning {
                ui.add_space(4.0);
                theme::tag_pill(ui, "校验中…", theme::STATUS_WARN_FG, theme::STATUS_WARN_BG);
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
                    actions.rescan = true;
                }
                if theme::action_button(ui, "打开模型文件夹", Some(Glyph::Folder), false, true)
                    .clicked()
                {
                    actions.open_folder = true;
                }
            });
        },
    );
    ui.add_space(10.0);

    // 用户模型目录路径栏
    egui::Frame::new()
        .fill(theme::BG_PANEL_SUBTLE)
        .stroke(Stroke::new(1.0, theme::BORDER_LINE))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(14, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::text_medium(
                    "模型目录",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
                ui.label(
                    RichText::new(model.dirs.user.display().to_string())
                        .font(theme::font_mono(theme::FONT_CAPTION))
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });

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
                        "点击右上角「打开模型文件夹」，放入包含 manifest.json 的模型目录后将自动校验。",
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
            render_model_row(ui, row);
        }
    });

    ui.add_space(8.0);
    ui.label(theme::text_regular(
        "当前版本已接入模型目录扫描与 SHA-256 校验；语音识别引擎与模型启用切换将在后续版本接入。",
        theme::FONT_CAPTION,
        theme::TEXT_SECONDARY,
    ));

    section_heading(ui, "识别选项");
    card(ui, |ui| {
        upcoming_row(ui, "粤语输出字形", None, "原样繁体");
        row_divider(ui);
        upcoming_row(
            ui,
            "自动分段",
            Some("使用 tinypar 为长段口述插入换行。"),
            "开启",
        );
        row_divider(ui);
        upcoming_row(ui, "词表偏置强度", None, "标准");
    });
}

fn render_model_row(ui: &mut egui::Ui, row: &Row) {
    let source = if row.builtin {
        "内置"
    } else {
        "用户目录"
    };
    let file_name = row.path.file_name().unwrap_or_default().to_string_lossy();

    let (glyph, title, subtitle) = match &row.status {
        Status::Ready(pkg) => {
            let badge = match pkg.default_lang.as_str() {
                l if l.starts_with("zh") => "普",
                "yue" => "粤",
                "en" => "EN",
                _ => "语",
            };
            (
                badge,
                format!("{}（{}）", pkg.display_name, pkg.id),
                format!(
                    "{source} · 默认语种 {} · {} 个文件",
                    pkg.default_lang,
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
            format!("{source} · 引擎尚未适配"),
        ),
        Status::Rejected(_) => ("!", file_name.to_string(), format!("{source} · 校验未通过")),
    };

    let row_h = if matches!(row.status, Status::Rejected(_)) {
        56.0
    } else {
        42.0
    };
    egui::Frame::new()
        .inner_margin(Margin::symmetric(16, 13))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(width, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    // 左侧语种/状态方框徽标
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
                            ui.label(theme::text_regular(
                                format!("{code}　{msg}"),
                                theme::FONT_CAPTION,
                                color,
                            ));
                        }
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        match &row.status {
                            Status::Ready(_) => {
                                theme::value_chip(ui, "启用 · 即将推出");
                                theme::tag_pill(
                                    ui,
                                    "已发现 · 校验通过",
                                    theme::STATUS_GOOD_FG,
                                    theme::STATUS_GOOD_BG,
                                );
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
                },
            );
        });
}

fn page_lexicon(ui: &mut egui::Ui) {
    card(ui, |ui| {
        upcoming_row(
            ui,
            "法律词表",
            Some("内置 chinese-legal-terms 23,762 词条，17 个法律领域。"),
            "参与偏置",
        );
        row_divider(ui);
        upcoming_row(
            ui,
            "自定义词表",
            Some("用户自建词条优先于内置法律词表。"),
            "管理词条",
        );
        row_divider(ui);
        upcoming_row(
            ui,
            "英文专名别名",
            Some("仅纠正已登记的专名，不支持句内自由混说。"),
            "登记专名",
        );
        row_divider(ui);
        upcoming_row(
            ui,
            "禁用词条",
            Some("跳过自动同音与别名纠错的黑名单。"),
            "管理黑名单",
        );
    });

    section_heading(ui, "上屏前处理");
    card(ui, |ui| {
        upcoming_row(ui, "法律同音纠错", None, "开启");
        row_divider(ui);
        upcoming_row(ui, "英文专名别名纠错", None, "开启");
        row_divider(ui);
        upcoming_row(
            ui,
            "去除口头语",
            Some("去掉“嗯”“那个”等语气词（默认关）。"),
            "关闭",
        );
        row_divider(ui);
        upcoming_row(
            ui,
            "数字归一",
            Some("关闭时保留“第三百五十六条”“五万元整”等原有写法。"),
            "关闭",
        );
    });
}

fn page_input(ui: &mut egui::Ui) {
    card(ui, |ui| {
        upcoming_row(
            ui,
            "上屏方式",
            Some("每句话结束后键入当前应用，已上屏内容不再回改。"),
            "逐句键入",
        );
        row_divider(ui);
        upcoming_row(
            ui,
            "整段替换实验",
            Some("切换窗口或手动编辑可能导致误覆盖，默认保持关闭。"),
            "关闭",
        );
    });

    section_heading(ui, "悬浮窗分句示意（样式参考，未接真实上屏）");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.horizontal(|ui| {
                    theme::tag_pill(ui, "已上屏", theme::TAG_NEUTRAL_FG, theme::TAG_NEUTRAL_BG);
                    ui.label(theme::text_regular(
                        "原告已提交付款凭证。",
                        theme::FONT_BODY,
                        theme::TEXT_SECONDARY,
                    ));
                });
                ui.horizontal(|ui| {
                    theme::tag_pill(ui, "预览", theme::PRIMARY_ACTION, theme::BG_NAV_ACTIVE);
                    ui.label(theme::text_medium(
                        "请核对合同约定的履行期限",
                        15.0,
                        theme::TEXT_PRIMARY,
                    ));
                });
            });
    });

    ui.add_space(10.0);
    ui.label(theme::text_regular(
        "普通话预览约每 640 毫秒更新一批；按 Esc 取消仅丢弃尚未上屏的文字。",
        theme::FONT_CAPTION,
        theme::TEXT_SECONDARY,
    ));
}

fn page_duration(ui: &mut egui::Ui) {
    card(ui, |ui| {
        upcoming_row(
            ui,
            "单段时长上限",
            Some("可设 10 至 600 秒，提前 5 秒悬浮窗倒计时。"),
            "120 秒",
        );
        row_divider(ui);
        upcoming_row(
            ui,
            "到时行为",
            Some("分段可减少长段口述的误差累积与话题漂移。"),
            "自动续段",
        );
    });

    section_heading(ui, "静音处理");
    card(ui, |ui| {
        upcoming_row(
            ui,
            "无声自动停录",
            Some("口述思考停顿场景多，默认关闭避免误停。"),
            "关闭",
        );
        row_divider(ui);
        upcoming_row(ui, "连续静音时长", None, "10 秒");
    });

    ui.add_space(10.0);
    ui.label(theme::text_regular(
        "单次录音硬顶 60 分钟，续段前已上屏文字保持不变。",
        theme::FONT_CAPTION,
        theme::TEXT_SECONDARY,
    ));
}

fn page_cache(ui: &mut egui::Ui) {
    card(ui, |ui| {
        upcoming_row(
            ui,
            "保存录音缓存",
            Some("默认关闭；仅在内存中短暂缓冲，不落盘。"),
            "关闭",
        );
    });

    ui.add_space(12.0);
    notice_banner(
        ui,
        "录音缓存开启后为未加密明文保存，请勿放入共享目录。支持保留天数、大小、条数与退出即清规则。",
        theme::STATUS_WARN_FG,
        theme::STATUS_WARN_BG,
    );

    section_heading(ui, "文字历史");
    card(ui, |ui| {
        upcoming_row(
            ui,
            "保存本地历史",
            Some("文字历史与录音缓存分开保存，最多保留 5000 条。"),
            "规划默认开",
        );
        row_divider(ui);
        upcoming_row(ui, "历史记录管理", None, "查看 / 清空");
    });
}

fn page_advanced(ui: &mut egui::Ui) {
    card(ui, |ui| {
        upcoming_row(ui, "识别线程数", Some("自动优先使用性能核。"), "自动");
        row_divider(ui);
        upcoming_row(ui, "偏置分数微调", None, "1.3");
    });

    section_heading(ui, "诊断");
    card(ui, |ui| {
        upcoming_row(ui, "日志级别", None, "INFO");
        row_divider(ui);
        upcoming_row(
            ui,
            "诊断日志",
            Some("默认不记录音频与转写内容，导出前脱敏路径用户名。"),
            "导出日志",
        );
    });

    section_heading(ui, "转写脚本");
    card(ui, |ui| {
        upcoming_row(
            ui,
            "启用本地脚本（transcription hook）",
            Some("默认关闭；启用后转写文本将离开本应用。"),
            "关闭",
        );
    });
}

fn page_about(ui: &mut egui::Ui, textures: &BrandTextures) {
    ui.vertical_centered(|ui| {
        ui.add_space(10.0);
        ui.add(egui::Image::new(&textures.mascot_a).fit_to_exact_size(Vec2::splat(112.0)));
        ui.add_space(10.0);
        ui.label(theme::text_semibold(
            "法锤语音输入法",
            19.0,
            theme::TEXT_PRIMARY,
        ));
        ui.add_space(2.0);
        ui.label(theme::text_regular(
            format!(
                "LexVox v{} · 桌面原型（模型校验已接通，识别引擎待接入）",
                env!("CARGO_PKG_VERSION")
            ),
            theme::FONT_CAPTION,
            theme::TEXT_SECONDARY,
        ));
    });

    section_heading(ui, "模型与词库署名");
    card(ui, |ui| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(theme::text_medium(
                    "TinyASR · Apache-2.0（TelegramMessenger / dkaraush）",
                    theme::FONT_CONTROL,
                    theme::TEXT_PRIMARY,
                ));
                ui.label(theme::text_regular(
                    "YODAS · CC BY 3.0　|　Silero VAD · MIT",
                    theme::FONT_CAPTION,
                    theme::TEXT_SECONDARY,
                ));
            });
        row_divider(ui);
        egui::Frame::new()
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(theme::text_medium(
                    "chinese-legal-terms · CC BY 4.0（作者 SenryLee，23,762 词条）",
                    theme::FONT_CONTROL,
                    theme::TEXT_PRIMARY,
                ));
                ui.label(
                    RichText::new("https://github.com/SenryLee/chinese-legal-terms")
                        .font(theme::font_mono(theme::FONT_CAPTION))
                        .color(theme::TEXT_SECONDARY),
                );
            });
    });

    section_heading(ui, "更新");
    card(ui, |ui| {
        upcoming_row(
            ui,
            "自动检查更新",
            Some("仅检查新版本，安装需手动完成。"),
            "关闭",
        );
        row_divider(ui);
        upcoming_row(ui, "版本更新", None, "检查更新");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_groups_cover_all_nine_prototype_tabs() {
        let count: usize = NAV_GROUPS.iter().map(|(_, tabs)| tabs.len()).sum();
        assert_eq!(count, 9);
    }
}
