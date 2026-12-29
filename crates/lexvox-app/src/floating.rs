//! 悬浮窗视图：按 voice-icon/SPEC.md 与 ui/floating.png 呈现五态视觉，保留 V0 拖动与点击开设置行为。

use crate::{
    theme,
    voice_icon::{self, VoiceAnimConfig, VoiceState},
};
use eframe::egui::{self, CornerRadius, Margin, Sense, Stroke, Vec2, ViewportCommand};

pub const FLOATING_SIZE: [f32; 2] = [264.0, 44.0];

pub struct FloatingOutput {
    pub open_settings: bool,
    pub cycle_preview_state: bool,
}

pub fn show(
    ctx: &egui::Context,
    state: VoiceState,
    anim: VoiceAnimConfig,
    elapsed_secs: f64,
) -> FloatingOutput {
    if state.is_animated() {
        ctx.request_repaint_after(anim.frame_interval());
    }

    let mut output = FloatingOutput {
        open_settings: false,
        cycle_preview_state: false,
    };

    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(theme::BG_FLOATING)
                .stroke(Stroke::new(1.0, theme::BORDER_FLOATING))
                .corner_radius(CornerRadius::same(theme::RADIUS_FLOATING))
                .inner_margin(Margin::symmetric(13, 8)),
        )
        .show(ctx, |ui| {
            let full_rect = ui.max_rect();
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                voice_icon::paint_voice_icon(ui.painter(), icon_rect, state, anim, elapsed_secs);

                match state {
                    VoiceState::Idle => {
                        ui.label(theme::text_semibold("LexVox", 13.5, theme::TEXT_PRIMARY));
                        // 细竖分隔线，比悬浮点更对齐
                        let (sep, _) = ui.allocate_exact_size(Vec2::new(1.0, 12.0), Sense::hover());
                        ui.painter().line_segment(
                            [sep.center_top(), sep.center_bottom()],
                            Stroke::new(1.0, theme::BORDER_LINE),
                        );
                        ui.label(theme::text_regular("待机", 12.5, theme::TEXT_SECONDARY));
                    }
                    VoiceState::Listening => {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot_rect.center(), 3.5, theme::BRAND_RED);
                        ui.label(theme::text_medium(
                            state.label(),
                            13.0,
                            state.accent_color(),
                        ));
                        let (wave_rect, _) =
                            ui.allocate_exact_size(Vec2::new(66.0, 22.0), Sense::hover());
                        voice_icon::paint_wave_strip(
                            ui.painter(),
                            wave_rect,
                            anim,
                            elapsed_secs,
                            11,
                        );
                    }
                    VoiceState::Processing | VoiceState::Done | VoiceState::Error => {
                        let text = match state {
                            VoiceState::Processing => "识别中…",
                            VoiceState::Done => "已完成",
                            VoiceState::Error => "出错",
                            _ => unreachable!(),
                        };
                        ui.label(theme::text_medium(text, 13.0, state.accent_color()));
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::Frame::new()
                        .fill(theme::BG_PANEL_SUBTLE)
                        .stroke(Stroke::new(1.0, theme::BORDER_ROW))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(theme::text_medium("设置", 11.5, theme::TEXT_SECONDARY));
                        });
                });
            });

            let response = ui.interact(
                full_rect,
                ui.id().with("floating-drag"),
                Sense::click_and_drag(),
            );
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if response.clicked() {
                output.open_settings = true;
            }
            if response.secondary_clicked() {
                output.cycle_preview_state = true;
            }
        });

    output
}
