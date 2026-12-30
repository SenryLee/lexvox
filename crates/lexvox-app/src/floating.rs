//! 紧凑型光标跟随麦克风指示窗（A 窗，2026-12-30 形态变更）：
//! - 取消大预览浮窗，听写与待机态缩减为 44×44 小体积红白像素法槌指示标，随当前输入框光标移动；
//! - 复用 `assets/design/voice-icon` 五态语义与参数化聆听声波动画；
//! - 非聆听展开态（出错、已完成、权限/模型告警）提供明确可点的 `×` 关闭按钮（命中区 24×24，与「设置」区分离），
//!   点击即收起回待机并将错误信息转入设置页诊断区留痕；
//! - 聆听态隐藏 `×` 按钮防止说话期间误关（聆听中通过触发键停录或 Esc 取消）。

use crate::{
    platform::SystemSettingsPane,
    theme,
    voice_icon::{self, VoiceAnimConfig, VoiceState},
};
use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Rect, Sense, Stroke, Vec2, ViewportCommand};
use lexvox_core::PipelineSnapshot;

/// 待机/聆听/处理中：44×44 小体积麦克风指示窗（在 24–48px 克制尺寸范围内）。
pub const FLOATING_MIC_SIZE: [f32; 2] = [44.0, 44.0];
/// 兼容保留别名（默认初始尺寸）。
pub const FLOATING_SIZE: [f32; 2] = FLOATING_MIC_SIZE;
/// 模型冷加载中轻量胶囊。
pub const FLOATING_LOADING_SIZE: [f32; 2] = [132.0, 40.0];
/// 完成态紧凑确认胶囊（含可点 × 关闭按钮）。
pub const FLOATING_DONE_SIZE: [f32; 2] = [116.0, 40.0];
/// 权限缺失提示紧凑条（含可点 × 关闭按钮）。
pub const FLOATING_WARN_SIZE: [f32; 2] = [356.0, 120.0];
/// 出错态紧凑提示条（展示真实原因 + 重试/设置/× 关闭，与「设置」不打架）。
pub const FLOATING_ERROR_SIZE: [f32; 2] = [376.0, 138.0];

/// 悬浮窗显式权限/热键缺失告警条（绝不静默伪装成正常待机）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FloatingPermissionWarning {
    pub badge: String,
    pub message: String,
    pub target_pane: SystemSettingsPane,
    pub button_label: String,
}

pub struct FloatingModel<'a> {
    pub state: VoiceState,
    pub anim: VoiceAnimConfig,
    pub elapsed_secs: f64,
    pub snapshot: &'a PipelineSnapshot,
    pub live_audio_level: Option<f32>,
    pub permission_warning: Option<&'a FloatingPermissionWarning>,
    pub model_loading: bool,
    pub model_error_detail: Option<&'a str>,
    pub warning_dismissed: bool,
}

pub struct FloatingOutput {
    pub open_settings: bool,
    pub open_diagnostics: bool,
    pub open_system_settings: Option<SystemSettingsPane>,
    pub cycle_preview_state: bool,
    pub retry_injection: bool,
    pub dismiss: bool,
    pub desired_size: [f32; 2],
}

/// 判断当前状态是否允许显示并触发关闭按钮 `×`（纯函数便于单测）。
///
/// 设计取舍：聆听中隐藏 `×` 防止说话期间误关；仅在出错态、完成态、待上屏态或权限告警展开态提供关闭入口。
pub fn can_dismiss_in_state(
    state: VoiceState,
    has_pending_or_warning: bool,
) -> bool {
    match state {
        VoiceState::Listening | VoiceState::Processing => false,
        VoiceState::Error | VoiceState::Done => true,
        VoiceState::Idle => has_pending_or_warning,
    }
}

pub fn show(ctx: &egui::Context, model: &FloatingModel<'_>) -> FloatingOutput {
    if model.state.is_animated() || model.model_loading {
        ctx.request_repaint_after(model.anim.frame_interval());
    }

    let show_perm_banner = model.state == VoiceState::Idle
        && !model.warning_dismissed
        && model.permission_warning.is_some();
    let show_loading_pill = model.state == VoiceState::Idle
        && model.model_loading
        && !show_perm_banner;
    let show_done_pill = model.state == VoiceState::Done;
    let show_error_card = model.state == VoiceState::Error;

    let desired_size = if show_error_card {
        FLOATING_ERROR_SIZE
    } else if show_perm_banner {
        FLOATING_WARN_SIZE
    } else if show_loading_pill {
        FLOATING_LOADING_SIZE
    } else if show_done_pill {
        FLOATING_DONE_SIZE
    } else {
        FLOATING_MIC_SIZE
    };

    let mut output = FloatingOutput {
        open_settings: false,
        open_diagnostics: false,
        open_system_settings: None,
        cycle_preview_state: false,
        retry_injection: false,
        dismiss: false,
        desired_size,
    };

    let allow_dismiss = can_dismiss_in_state(
        model.state,
        show_perm_banner || model.snapshot.pending_queue_len > 0,
    );

    // 仅当浮窗自身确实拥有键盘焦点且处于非聆听态时响应 Esc 关闭，绝不吞掉目标输入框的 Esc 语义。
    if allow_dismiss
        && ctx.input(|i| {
            i.viewport().focused == Some(true) && i.key_pressed(egui::Key::Escape)
        })
    {
        output.dismiss = true;
    }

    // 1. 紧凑 44×44 小体积麦克风指示窗（待机 / 聆听 / 处理中）
    if !show_error_card && !show_perm_banner && !show_loading_pill && !show_done_pill {
        let (fill, border_color) = match model.state {
            VoiceState::Listening => (
                theme::BG_HERO,
                theme::BRAND_RED.linear_multiply(0.85),
            ),
            VoiceState::Processing => (theme::BG_FLOATING, theme::BRAND_WINE),
            _ => (theme::BG_FLOATING, theme::BORDER_FLOATING),
        };
        let stroke_w = if model.state == VoiceState::Listening {
            1.6
        } else {
            1.0
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(stroke_w, border_color))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(6)),
            )
            .show(ctx, |ui| {
                let full_rect = ui.max_rect();
                let icon_size = Vec2::splat(28.0);
                let icon_rect = Rect::from_center_size(full_rect.center(), icon_size);
                voice_icon::paint_voice_icon_with_level(
                    ui.painter(),
                    icon_rect,
                    model.state,
                    model.anim,
                    model.elapsed_secs,
                    model.live_audio_level,
                );

                // 聆听态右上角加红点脉冲，增强 44×44 小窗一眼可辨度
                if model.state == VoiceState::Listening {
                    let pulse = ((model.elapsed_secs * 5.0).sin() * 0.5 + 0.5) as f32;
                    let r = 2.6 + pulse * 0.9;
                    ui.painter().circle_filled(
                        Pos2::new(full_rect.right() - 4.0, full_rect.top() + 4.0),
                        r,
                        theme::BRAND_RED,
                    );
                }

                let response = ui.interact(
                    full_rect,
                    ui.id().with("mic-badge-drag"),
                    Sense::click_and_drag(),
                );
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                if response.clicked() && model.state == VoiceState::Idle {
                    output.open_settings = true;
                }
                if response.secondary_clicked() {
                    output.cycle_preview_state = true;
                }
            });
        return output;
    }

    // 2. 轻量胶囊 / 出错与告警提示条（含明确可点 × 关闭按钮，命中区 24×24，与「设置」分区隔离）
    let (bg_fill, border_stroke, radius) = if show_error_card {
        (
            theme::BG_FLOATING,
            Stroke::new(1.2, theme::STATUS_BAD_FG.linear_multiply(0.55)),
            14,
        )
    } else if show_perm_banner {
        (
            theme::BG_FLOATING,
            Stroke::new(1.0, theme::STATUS_WARN_FG.linear_multiply(0.45)),
            14,
        )
    } else {
        (
            theme::BG_FLOATING,
            Stroke::new(1.0, theme::BORDER_FLOATING),
            16,
        )
    };

    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(bg_fill)
                .stroke(border_stroke)
                .corner_radius(CornerRadius::same(radius))
                .inner_margin(Margin::symmetric(10, 7)),
        )
        .show(ctx, |ui| {
            let full_rect = ui.max_rect();
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;

                // 顶栏：图标 + 状态 + [右对齐：× 关闭按钮（最右独立大命中区）+ 设置按钮]
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;

                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                    voice_icon::paint_voice_icon_with_level(
                        ui.painter(),
                        icon_rect,
                        if show_loading_pill {
                            VoiceState::Processing
                        } else {
                            model.state
                        },
                        model.anim,
                        model.elapsed_secs,
                        model.live_audio_level,
                    );

                    if show_loading_pill {
                        ui.label(theme::text_medium(
                            "加载模型…",
                            12.0,
                            theme::TEXT_SECONDARY,
                        ));
                    } else if show_done_pill {
                        ui.label(theme::text_medium(
                            "已完成",
                            12.5,
                            theme::STATUS_GOOD_FG,
                        ));
                    } else if show_error_card {
                        ui.label(theme::text_semibold("出错", 13.0, theme::STATUS_BAD_FG));
                        if model.snapshot.pending_queue_len > 0 {
                            theme::tag_pill(
                                ui,
                                &format!("待重试 {}", model.snapshot.pending_queue_len),
                                theme::STATUS_BAD_FG,
                                theme::STATUS_BAD_BG,
                            );
                        }
                    } else if let Some(warn) = model.permission_warning {
                        theme::tag_pill(
                            ui,
                            &warn.badge,
                            theme::STATUS_WARN_FG,
                            theme::STATUS_WARN_BG,
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        // 最右侧：独立 24×24 关闭按钮（×），位置与「设置」区明显间隔不打架
                        if allow_dismiss && close_icon_button(ui).clicked() {
                            output.dismiss = true;
                        }
                        if show_error_card || show_perm_banner {
                            let settings_resp = ui.add(
                                egui::Button::new(theme::text_medium(
                                    "设置",
                                    11.5,
                                    theme::TEXT_SECONDARY,
                                ))
                                .fill(theme::BG_PANEL_SUBTLE)
                                .stroke(Stroke::new(1.0, theme::BORDER_ROW))
                                .corner_radius(CornerRadius::same(8)),
                            );
                            if settings_resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if settings_resp.clicked() {
                                output.open_settings = true;
                            }
                        }
                    });
                });

                // 详情区（仅出错态 / 权限告警态显示真实原因与直达操作）
                if show_error_card {
                    render_error_body(ui, model, &mut output);
                } else if show_perm_banner
                    && let Some(warn) = model.permission_warning
                {
                    render_warning_body(ui, warn, &mut output);
                }
            });

            // 空白背景仅支持拖拽移动（不把误点空白劫持成打开设置，避免与 × 关闭冲突）
            let drag_resp = ui.interact(
                full_rect,
                ui.id().with("floating-card-drag"),
                Sense::drag(),
            );
            if drag_resp.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        });

    output
}

/// 明确的 24×24 命中区关闭按钮（×），带悬浮红底高亮与鼠标手型提示。
fn close_icon_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let hovered = resp.hovered();
    let bg = if hovered {
        theme::STATUS_BAD_BG
    } else {
        theme::BG_PANEL_SUBTLE
    };
    let fg = if hovered {
        theme::STATUS_BAD_FG
    } else {
        theme::TEXT_SECONDARY
    };
    let border = if hovered {
        theme::STATUS_BAD_FG.linear_multiply(0.45)
    } else {
        theme::BORDER_ROW
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(7),
        bg,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let c = rect.center();
    let d = 4.5;
    ui.painter().line_segment(
        [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
        Stroke::new(1.6, fg),
    );
    ui.painter().line_segment(
        [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
        Stroke::new(1.6, fg),
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text("关闭提示并回到待机（错误详情仍保留在设置 → 高级诊断区）")
}

fn render_error_body(
    ui: &mut egui::Ui,
    model: &FloatingModel<'_>,
    output: &mut FloatingOutput,
) {
    let snap = model.snapshot;
    let msg = snap
        .error_message
        .as_deref()
        .or(snap.last_injection_error.as_deref())
        .or(model.model_error_detail)
        .unwrap_or("发生未知错误，请点「设置」查看诊断详情。");

    egui::Frame::new()
        .fill(theme::STATUS_BAD_BG)
        .stroke(Stroke::new(1.0, theme::STATUS_BAD_FG.linear_multiply(0.32)))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(theme::text_regular(
                    truncate_tail(msg, 96),
                    11.5,
                    theme::STATUS_BAD_FG,
                ))
                .wrap(),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(theme::text_medium(
                            "查看诊断",
                            11.0,
                            theme::TEXT_SECONDARY,
                        ))
                        .fill(theme::BG_MAIN)
                        .corner_radius(CornerRadius::same(7)),
                    )
                    .clicked()
                {
                    output.open_diagnostics = true;
                }
                if let Some(warn) = model.permission_warning
                    && ui
                        .add(
                            egui::Button::new(theme::text_medium(
                                &warn.button_label,
                                11.0,
                                theme::STATUS_BAD_FG,
                            ))
                            .fill(theme::BG_MAIN)
                            .corner_radius(CornerRadius::same(7)),
                        )
                        .clicked()
                {
                    output.open_system_settings = Some(warn.target_pane);
                }
                if snap.pending_queue_len > 0
                    && ui
                        .add(
                            egui::Button::new(theme::text_medium(
                                "重试上屏",
                                11.0,
                                Color32::WHITE,
                            ))
                            .fill(theme::STATUS_BAD_FG)
                            .corner_radius(CornerRadius::same(7)),
                        )
                        .clicked()
                {
                    output.retry_injection = true;
                }
            });
        });
}

fn render_warning_body(
    ui: &mut egui::Ui,
    warn: &FloatingPermissionWarning,
    output: &mut FloatingOutput,
) {
    egui::Frame::new()
        .fill(theme::STATUS_WARN_BG)
        .stroke(Stroke::new(1.0, theme::STATUS_WARN_FG.linear_multiply(0.32)))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(theme::text_regular(
                    truncate_tail(&warn.message, 84),
                    11.5,
                    theme::STATUS_WARN_FG,
                ))
                .wrap(),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(theme::text_medium(
                            &warn.button_label,
                            11.0,
                            Color32::WHITE,
                        ))
                        .fill(theme::STATUS_WARN_FG)
                        .corner_radius(CornerRadius::same(7)),
                    )
                    .clicked()
                {
                    output.open_system_settings = Some(warn.target_pane);
                }
                if ui
                    .add(
                        egui::Button::new(theme::text_medium(
                            "诊断",
                            11.0,
                            theme::TEXT_SECONDARY,
                        ))
                        .fill(theme::BG_MAIN)
                        .corner_radius(CornerRadius::same(7)),
                    )
                    .clicked()
                {
                    output.open_diagnostics = true;
                }
            });
        });
}

fn truncate_tail(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let skip = count.saturating_sub(max_chars.saturating_sub(1));
    let tail: String = s.chars().skip(skip).collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismiss_button_is_hidden_while_listening_and_allowed_on_error_or_done() {
        assert!(!can_dismiss_in_state(VoiceState::Listening, true));
        assert!(!can_dismiss_in_state(VoiceState::Processing, true));
        assert!(can_dismiss_in_state(VoiceState::Error, false));
        assert!(can_dismiss_in_state(VoiceState::Done, false));
        assert!(!can_dismiss_in_state(VoiceState::Idle, false));
        assert!(can_dismiss_in_state(VoiceState::Idle, true));
    }

    #[test]
    fn mic_window_dimensions_are_compact_and_truncation_is_utf8_safe() {
        assert!((24.0..=48.0).contains(&FLOATING_MIC_SIZE[0]));
        assert!((24.0..=48.0).contains(&FLOATING_MIC_SIZE[1]));
        assert_eq!(
            truncate_tail("民法典第三百五十六条", 20),
            "民法典第三百五十六条"
        );
        assert_eq!(truncate_tail("中华人民共和国民法典", 5), "…国民法典");
    }
}
