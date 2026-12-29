//! 全局色板、字体家族、矢量小图标与视觉样式单一入口
//! （来源：assets/design/DESIGN.md 与 ui/settings.html）。
//! 后续美术微调色值或字号只需改本模块，页面与组件禁止散落硬编码色值。

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, RichText, Stroke, Style,
    Vec2, Visuals,
};

// 品牌主色（法槌机器人与五态语音图标）
pub const BRAND_RED: Color32 = Color32::from_rgb(0xED, 0x33, 0x3B);
pub const BRAND_DARK_WINE: Color32 = Color32::from_rgb(0x52, 0x15, 0x25);
pub const BRAND_CREAM: Color32 = Color32::from_rgb(0xFF, 0xF3, 0xD9);
pub const BRAND_WINE: Color32 = Color32::from_rgb(0x98, 0x19, 0x32);
pub const BRAND_LIGHT_RED: Color32 = Color32::from_rgb(0xFF, 0x69, 0x60);
pub const VOICE_DOT_INACTIVE: Color32 = Color32::from_rgb(0xD7, 0xAE, 0xA3);
pub const HERO_WAVE_BAR: Color32 = Color32::from_rgb(0xF2, 0x9B, 0x88);

// 界面交互与中性色
pub const PRIMARY_ACTION: Color32 = Color32::from_rgb(0xBF, 0x23, 0x36);
pub const PRIMARY_ACTION_HOVER: Color32 = Color32::from_rgb(0xA3, 0x1B, 0x2D);
pub const PRIMARY_ACTION_BORDER: Color32 = Color32::from_rgb(0xAC, 0x1E, 0x30);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0x2E, 0x27, 0x28);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0x75, 0x6D, 0x6B);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x88, 0x7E, 0x7C);
pub const TEXT_NAV_IDLE: Color32 = Color32::from_rgb(0x4E, 0x48, 0x46);
pub const TEXT_NAV_ICON: Color32 = Color32::from_rgb(0x6D, 0x64, 0x62);
pub const TEXT_NAV_ACTIVE: Color32 = Color32::from_rgb(0xA9, 0x1D, 0x2E);
pub const TEXT_ON_PRIMARY: Color32 = Color32::WHITE;

// 背景与容器表面
pub const BG_MAIN: Color32 = Color32::WHITE;
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(0xF7, 0xF5, 0xF2);
pub const BG_PANEL_SUBTLE: Color32 = Color32::from_rgb(0xFA, 0xF9, 0xF7);
pub const BG_CONTROL: Color32 = Color32::WHITE;
pub const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(0xF6, 0xF3, 0xEF);
pub const BG_NAV_ACTIVE: Color32 = Color32::from_rgb(0xF7, 0xE0, 0xDC);
pub const BG_NAV_HOVER: Color32 = Color32::from_rgb(0xEE, 0xEA, 0xE6);
pub const BG_HERO: Color32 = Color32::from_rgb(0xFF, 0xF6, 0xEE);
pub const BG_KEYCAP: Color32 = Color32::from_rgb(0xFF, 0xFD, 0xF9);
pub const BG_FLOATING: Color32 = Color32::from_rgb(0xFF, 0xFE, 0xFC);

// 边框与分隔线
pub const BORDER_LINE: Color32 = Color32::from_rgb(0xE7, 0xE2, 0xDE);
pub const BORDER_ROW: Color32 = Color32::from_rgb(0xEE, 0xEA, 0xE7);
pub const BORDER_CONTROL: Color32 = Color32::from_rgb(0xDE, 0xD8, 0xD4);
pub const BORDER_HERO: Color32 = Color32::from_rgb(0xF2, 0xD7, 0xCF);
pub const BORDER_KEYCAP: Color32 = Color32::from_rgb(0xDD, 0xC9, 0xBE);
pub const BORDER_FLOATING: Color32 = Color32::from_rgb(0xDF, 0xD9, 0xD3);

// 状态语义色（文字 + 浅底）
pub const STATUS_GOOD_FG: Color32 = Color32::from_rgb(0x21, 0x71, 0x5B);
pub const STATUS_GOOD_BG: Color32 = Color32::from_rgb(0xE8, 0xF4, 0xED);
pub const STATUS_WARN_FG: Color32 = Color32::from_rgb(0x8E, 0x5A, 0x10);
pub const STATUS_WARN_BG: Color32 = Color32::from_rgb(0xFF, 0xF4, 0xDC);
pub const STATUS_BAD_FG: Color32 = Color32::from_rgb(0xAA, 0x24, 0x31);
pub const STATUS_BAD_BG: Color32 = Color32::from_rgb(0xFF, 0xED, 0xEB);
pub const TAG_NEUTRAL_FG: Color32 = Color32::from_rgb(0x71, 0x66, 0x61);
pub const TAG_NEUTRAL_BG: Color32 = Color32::from_rgb(0xEF, 0xEF, 0xEC);
pub const MODEL_BADGE_FG: Color32 = Color32::from_rgb(0x8D, 0x37, 0x3D);

// 排版字号（DESIGN.md：页标题 26、组标题和正文 14、控件 13、说明 12）
pub const FONT_PAGE_TITLE: f32 = 25.0;
pub const FONT_SECTION_TITLE: f32 = 14.0;
pub const FONT_BODY: f32 = 14.0;
pub const FONT_CONTROL: f32 = 13.0;
pub const FONT_CAPTION: f32 = 12.0;
pub const FONT_MICRO: f32 = 11.5;

// 字体家族名（由 main.rs 挂载系统 PingFang SC / 微软雅黑 字重）
pub const FAMILY_MEDIUM: &str = "medium";
pub const FAMILY_SEMIBOLD: &str = "semibold";

// 圆角与间距
pub const RADIUS_CARD: u8 = 13;
pub const RADIUS_CONTROL: u8 = 8;
pub const RADIUS_TAG: u8 = 6;
pub const RADIUS_FLOATING: u8 = 22;
pub const SIDEBAR_WIDTH: f32 = 224.0;

pub fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn font_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_MEDIUM.into()))
}

pub fn font_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_SEMIBOLD.into()))
}

pub fn font_mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn text_regular(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(font_regular(size)).color(color)
}

pub fn text_medium(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(font_medium(size)).color(color)
}

pub fn text_semibold(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text).font(font_semibold(size)).color(color)
}

pub fn apply_settings_theme(ctx: &egui::Context) {
    let mut style = Style {
        visuals: Visuals::light(),
        ..Default::default()
    };

    let visuals = &mut style.visuals;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_MAIN;
    visuals.window_fill = BG_MAIN;
    visuals.extreme_bg_color = BG_PANEL_SUBTLE;
    visuals.faint_bg_color = BG_SIDEBAR;
    visuals.selection.bg_fill = BG_NAV_ACTIVE;
    visuals.selection.stroke = Stroke::new(1.0, PRIMARY_ACTION);
    visuals.error_fg_color = STATUS_BAD_FG;
    visuals.warn_fg_color = STATUS_WARN_FG;

    visuals.widgets.noninteractive.bg_fill = BG_MAIN;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL_SUBTLE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_LINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(RADIUS_CONTROL);

    visuals.widgets.inactive.bg_fill = BG_CONTROL;
    visuals.widgets.inactive.weak_bg_fill = BG_CONTROL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_CONTROL);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(RADIUS_CONTROL);

    visuals.widgets.hovered.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, PRIMARY_ACTION);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(RADIUS_CONTROL);

    visuals.widgets.active.bg_fill = BG_NAV_ACTIVE;
    visuals.widgets.active.weak_bg_fill = BG_NAV_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, PRIMARY_ACTION);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_NAV_ACTIVE);
    visuals.widgets.active.corner_radius = CornerRadius::same(RADIUS_CONTROL);

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(13.0, 6.0);
    style.spacing.interact_size.y = 32.0;

    ctx.set_style(style);
}

/// 卡片容器：零内边距，由内部行自行控制左右/上下内边距，保证行间分隔线齐边贯通。
pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_MAIN)
        .stroke(Stroke::new(1.0, BORDER_LINE))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(Margin::ZERO)
}

pub fn hero_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_HERO)
        .stroke(Stroke::new(1.0, BORDER_HERO))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(22, 18))
}

pub fn notice_frame(bg: Color32, fg: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0, fg.linear_multiply(0.24)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
}

pub fn tag_pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font_medium(FONT_MICRO), fg);
    let desired = Vec2::new((galley.size().x + 16.0).ceil(), 24.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(RADIUS_TAG), bg);
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, fg);
}

/// 只读信息胶囊（如界面语言等单值展示，比禁用按钮更柔和克制）。
pub fn value_chip(ui: &mut egui::Ui, label: &str) {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), font_regular(FONT_CONTROL), TEXT_SECONDARY);
    let desired = Vec2::new((galley.size().x + 22.0).ceil(), 30.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(RADIUS_CONTROL),
        BG_PANEL_SUBTLE,
        Stroke::new(1.0, BORDER_LINE),
        egui::StrokeKind::Inside,
    );
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, TEXT_SECONDARY);
}

pub fn action_button(
    ui: &mut egui::Ui,
    label: &str,
    icon: Option<Glyph>,
    primary: bool,
    enabled: bool,
) -> egui::Response {
    let text_color = if primary {
        if enabled {
            TEXT_ON_PRIMARY
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 190)
        }
    } else if enabled {
        TEXT_PRIMARY
    } else {
        TEXT_MUTED
    };

    let font = font_medium(FONT_CONTROL);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, text_color);
    let icon_space = if icon.is_some() { 15.0 + 6.0 } else { 0.0 };
    let desired = Vec2::new((galley.size().x + icon_space + 26.0).ceil(), 32.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired, sense);
    let hovered = enabled && response.hovered();
    let (fill, stroke) = if primary {
        let bg = if !enabled {
            PRIMARY_ACTION.linear_multiply(0.55)
        } else if hovered {
            PRIMARY_ACTION_HOVER
        } else {
            PRIMARY_ACTION
        };
        (bg, Stroke::new(1.0, PRIMARY_ACTION_BORDER))
    } else {
        let bg = if !enabled {
            BG_PANEL_SUBTLE
        } else if hovered {
            BG_CONTROL_HOVER
        } else {
            BG_CONTROL
        };
        let border = if hovered {
            BORDER_KEYCAP
        } else {
            BORDER_CONTROL
        };
        (bg, Stroke::new(1.0, border))
    };

    ui.painter().rect(
        rect,
        CornerRadius::same(RADIUS_CONTROL),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );

    let content_w = galley.size().x + icon_space;
    let mut x = rect.center().x - content_w * 0.5;
    if let Some(glyph) = icon {
        let icon_rect =
            Rect::from_center_size(Pos2::new(x + 7.5, rect.center().y), Vec2::splat(15.0));
        paint_glyph(ui.painter(), icon_rect, glyph, text_color);
        x += icon_space;
    }
    let text_pos = Pos2::new(x, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(text_pos, galley, text_color);

    if enabled && hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

pub fn keycap(ui: &mut egui::Ui, label: &str) {
    egui::Frame::new()
        .fill(BG_KEYCAP)
        .stroke(Stroke::new(1.0, BORDER_KEYCAP))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(11, 5))
        .show(ui, |ui| {
            ui.label(text_semibold(label, 14.0, BRAND_DARK_WINE));
        });
}

/// 胶囊拨动开关（对齐 settings.html `.switch`，激活态使用主操作深红 `#BF2336`）。
pub fn toggle_switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let desired = Vec2::new(38.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(desired, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let bg = if *on {
        if response.hovered() {
            PRIMARY_ACTION_HOVER
        } else {
            PRIMARY_ACTION
        }
    } else if response.hovered() {
        Color32::from_rgb(0xB4, 0xB0, 0xAE)
    } else {
        Color32::from_rgb(0xC8, 0xC5, 0xC3)
    };
    let radius = rect.height() * 0.5;
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius as u8), bg);
    let knob_r = 8.5;
    let knob_x = if *on {
        rect.right() - radius
    } else {
        rect.left() + radius
    };
    ui.painter()
        .circle_filled(Pos2::new(knob_x, rect.center().y), knob_r, Color32::WHITE);
    response
}

/// 分段单选控件（对齐 settings.html `.seg`），返回是否有变更。
pub fn segmented_control<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(Color32::from_rgb(0xF0, 0xEE, 0xEB))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for &(val, label) in options {
                    let active = *current == val;
                    let fg = if active { TEXT_PRIMARY } else { TEXT_NAV_ICON };
                    let font = if active {
                        font_medium(FONT_CONTROL)
                    } else {
                        font_regular(FONT_CONTROL)
                    };
                    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fg);
                    let desired = Vec2::new((galley.size().x + 20.0).ceil(), 28.0);
                    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                    if active {
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(7),
                            BG_MAIN,
                            Stroke::new(1.0, Color32::from_rgb(0xE6, 0xE0, 0xDB)),
                            egui::StrokeKind::Inside,
                        );
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(7), BG_NAV_HOVER);
                    }
                    let text_pos = Pos2::new(
                        rect.center().x - galley.size().x * 0.5,
                        rect.center().y - galley.size().y * 0.5,
                    );
                    ui.painter().galley(text_pos, galley, fg);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() && !active {
                        *current = val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// 危险操作按钮（清空缓存 / 清空历史 / 删除），红字浅边强调。
pub fn danger_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    let fg = if enabled { STATUS_BAD_FG } else { TEXT_MUTED };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_medium(FONT_CONTROL), fg);
    let desired = Vec2::new((galley.size().x + 22.0).ceil(), 30.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let hovered = enabled && resp.hovered();
    let bg = if !enabled {
        BG_PANEL_SUBTLE
    } else if hovered {
        STATUS_BAD_BG
    } else {
        BG_CONTROL
    };
    let border = if enabled {
        STATUS_BAD_FG.linear_multiply(0.35)
    } else {
        BORDER_LINE
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(RADIUS_CONTROL),
        bg,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, fg);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 列表行内紧凑按钮（26px 高度）。
pub fn compact_button(
    ui: &mut egui::Ui,
    label: &str,
    primary: bool,
    enabled: bool,
) -> egui::Response {
    let fg = if primary {
        if enabled {
            TEXT_ON_PRIMARY
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 185)
        }
    } else if enabled {
        TEXT_PRIMARY
    } else {
        TEXT_MUTED
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_medium(FONT_CAPTION), fg);
    let desired = Vec2::new((galley.size().x + 16.0).ceil(), 26.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let hovered = enabled && resp.hovered();
    let (fill, stroke) = if primary {
        let bg = if !enabled {
            PRIMARY_ACTION.linear_multiply(0.55)
        } else if hovered {
            PRIMARY_ACTION_HOVER
        } else {
            PRIMARY_ACTION
        };
        (bg, Stroke::new(1.0, PRIMARY_ACTION_BORDER))
    } else {
        let bg = if !enabled {
            BG_PANEL_SUBTLE
        } else if hovered {
            BG_CONTROL_HOVER
        } else {
            BG_CONTROL
        };
        (bg, Stroke::new(1.0, BORDER_CONTROL))
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(7),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, fg);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

#[derive(Clone, Copy, Debug)]
pub enum Glyph {
    General,
    Listen,
    Models,
    Lexicon,
    Input,
    Duration,
    Cache,
    Advanced,
    About,
    Shield,
    Folder,
    Rescan,
}

/// 极简线性矢量小图标（16×16 坐标系映射到目标矩形，呼应 settings.html SVG 语义）。
pub fn paint_glyph(painter: &egui::Painter, rect: Rect, glyph: Glyph, color: Color32) {
    let s = rect.width().min(rect.height()) / 16.0;
    let origin = rect.center() - Vec2::splat(8.0 * s);
    let pt = |x: f32, y: f32| origin + Vec2::new(x * s, y * s);
    let stroke = Stroke::new((1.4 * s).max(1.2), color);

    match glyph {
        Glyph::General => {
            // 三道滑块线 + 滑钮
            for (y, kx) in [(3.5, 6.0), (8.0, 10.5), (12.5, 5.5)] {
                painter.line_segment([pt(2.0, y), pt(14.0, y)], stroke);
                painter.circle_filled(pt(kx, y), 1.6 * s, color);
            }
        }
        Glyph::Listen => {
            // 五根声波竖线
            for (x, h) in [
                (2.5, 2.2),
                (5.25, 4.2),
                (8.0, 6.0),
                (10.75, 4.2),
                (13.5, 2.2),
            ] {
                painter.line_segment([pt(x, 8.0 - h), pt(x, 8.0 + h)], stroke);
            }
        }
        Glyph::Models => {
            // 叠层菱形（模型层）
            let top = [
                pt(8.0, 2.2),
                pt(14.0, 5.4),
                pt(8.0, 8.6),
                pt(2.0, 5.4),
                pt(8.0, 2.2),
            ];
            painter.line(top.to_vec(), stroke);
            painter.line(vec![pt(2.5, 8.5), pt(8.0, 11.4), pt(13.5, 8.5)], stroke);
            painter.line(vec![pt(2.5, 11.2), pt(8.0, 14.0), pt(13.5, 11.2)], stroke);
        }
        Glyph::Lexicon => {
            // 对开词典
            painter.rect_stroke(
                Rect::from_min_max(pt(2.0, 3.0), pt(14.0, 13.0)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([pt(8.0, 3.0), pt(8.0, 13.0)], stroke);
            painter.line_segment([pt(4.0, 6.2), pt(6.2, 6.2)], stroke);
            painter.line_segment([pt(9.8, 6.2), pt(12.0, 6.2)], stroke);
        }
        Glyph::Input => {
            // 键盘框与按键点
            painter.rect_stroke(
                Rect::from_min_max(pt(1.8, 3.5), pt(14.2, 12.5)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Middle,
            );
            for x in [4.5, 7.0, 9.5, 11.5] {
                painter.circle_filled(pt(x, 6.7), 0.85 * s, color);
            }
            painter.line_segment([pt(5.0, 10.0), pt(11.0, 10.0)], stroke);
        }
        Glyph::Duration => {
            // 计时器圆表盘 + 指针
            painter.circle_stroke(pt(8.0, 9.0), 5.2 * s, stroke);
            painter.line_segment([pt(6.2, 2.2), pt(9.8, 2.2)], stroke);
            painter.line_segment([pt(8.0, 9.0), pt(8.0, 6.0)], stroke);
            painter.line_segment([pt(8.0, 9.0), pt(10.5, 10.2)], stroke);
        }
        Glyph::Cache => {
            // 时钟回溯箭头
            painter.circle_stroke(pt(8.3, 8.3), 5.2 * s, stroke);
            painter.line_segment([pt(8.3, 5.4), pt(8.3, 8.4)], stroke);
            painter.line_segment([pt(8.3, 8.4), pt(10.8, 9.8)], stroke);
            painter.line_segment([pt(2.2, 4.2), pt(2.2, 7.2)], stroke);
            painter.line_segment([pt(2.2, 7.2), pt(5.0, 7.2)], stroke);
        }
        Glyph::Advanced => {
            // 三根竖向推子
            for (x, ky) in [(3.5, 9.5), (8.0, 5.8), (12.5, 10.5)] {
                painter.line_segment([pt(x, 2.2), pt(x, 13.8)], stroke);
                painter.rect_filled(
                    Rect::from_center_size(pt(x, ky), Vec2::new(3.2 * s, 2.4 * s)),
                    1.0,
                    color,
                );
            }
        }
        Glyph::About => {
            // 圆形信息 i
            painter.circle_stroke(pt(8.0, 8.0), 5.8 * s, stroke);
            painter.circle_filled(pt(8.0, 5.3), 0.9 * s, color);
            painter.line_segment([pt(8.0, 7.4), pt(8.0, 11.2)], stroke);
        }
        Glyph::Shield => {
            // 本地盾牌 + 对勾
            let shield = vec![
                pt(8.0, 1.8),
                pt(13.2, 3.8),
                pt(13.2, 8.2),
                pt(8.0, 14.0),
                pt(2.8, 8.2),
                pt(2.8, 3.8),
                pt(8.0, 1.8),
            ];
            painter.line(shield, stroke);
            painter.line(vec![pt(5.6, 8.0), pt(7.3, 9.8), pt(10.6, 6.2)], stroke);
        }
        Glyph::Folder => {
            // 文件夹
            let outline = vec![
                pt(2.0, 4.5),
                pt(6.2, 4.5),
                pt(7.6, 6.0),
                pt(14.0, 6.0),
                pt(14.0, 12.6),
                pt(2.0, 12.6),
                pt(2.0, 4.5),
            ];
            painter.line(outline, stroke);
        }
        Glyph::Rescan => {
            // 刷新双弧与箭头
            painter.circle_stroke(pt(8.0, 8.0), 4.8 * s, stroke);
            painter.line(vec![pt(11.0, 3.4), pt(13.6, 3.8), pt(12.8, 6.4)], stroke);
        }
    }
}
