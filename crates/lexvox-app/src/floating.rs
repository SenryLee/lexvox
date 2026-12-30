//! 悬浮窗视图：按 `assets/design/voice-icon/SPEC.md` 呈现五态视觉，接入实时流式预览与待上屏定稿区。
//!
//! 明确区分两种文本视觉态（V2 验收项）：
//! - **「预览中」**：暖色高亮标签 + 实时闪烁光标 `▍`，仅作流式预览、绝不上屏；
//! - **「已定稿 · 待上屏」**：翠绿语义标签 + 稳态正文 + 待上屏队列条数，等待 V3 上屏消费。

use crate::{
    platform::SystemSettingsPane,
    theme,
    voice_icon::{self, VoiceAnimConfig, VoiceState},
};
use eframe::egui::{self, CornerRadius, Margin, Sense, Stroke, Vec2, ViewportCommand};
use lexvox_core::{PipelineSnapshot, PreviewDisplayMode};
use lexvox_store::FloatingDisplayMode;

pub const FLOATING_SIZE: [f32; 2] = [264.0, 44.0];
pub const FLOATING_COMPACT_LISTENING_SIZE: [f32; 2] = [348.0, 44.0];
pub const FLOATING_WARN_SIZE: [f32; 2] = [468.0, 128.0];
pub const FLOATING_EXPANDED_SIZE: [f32; 2] = [468.0, 164.0];
pub const FLOATING_ERROR_SIZE: [f32; 2] = [468.0, 214.0];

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
    pub display_mode: FloatingDisplayMode,
    pub permission_warning: Option<&'a FloatingPermissionWarning>,
}

pub struct FloatingOutput {
    pub open_settings: bool,
    pub open_diagnostics: bool,
    pub open_system_settings: Option<SystemSettingsPane>,
    pub cycle_preview_state: bool,
    pub retry_injection: bool,
    pub desired_size: [f32; 2],
}

pub fn show(ctx: &egui::Context, model: &FloatingModel<'_>) -> FloatingOutput {
    if model.state.is_animated() {
        ctx.request_repaint_after(model.anim.frame_interval());
    }

    let has_detail = model.state != VoiceState::Idle
        || !model.snapshot.preview_text.is_empty()
        || !model.snapshot.all_committed_text.is_empty()
        || !model.snapshot.last_injected_text.is_empty()
        || model.snapshot.error_message.is_some();

    let show_perm_banner =
        model.state == VoiceState::Idle && !has_detail && model.permission_warning.is_some();

    let show_detail = model.state == VoiceState::Error
        || show_perm_banner
        || (model.display_mode == FloatingDisplayMode::WaveAndText && has_detail);

    let desired_size = if model.state == VoiceState::Error {
        FLOATING_ERROR_SIZE
    } else if show_perm_banner {
        FLOATING_WARN_SIZE
    } else if show_detail {
        FLOATING_EXPANDED_SIZE
    } else if model.state == VoiceState::Listening {
        FLOATING_COMPACT_LISTENING_SIZE
    } else {
        FLOATING_SIZE
    };

    let mut output = FloatingOutput {
        open_settings: false,
        open_diagnostics: false,
        open_system_settings: None,
        cycle_preview_state: false,
        retry_injection: false,
        desired_size,
    };

    let radius = if show_detail {
        16
    } else {
        theme::RADIUS_FLOATING
    };

    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(theme::BG_FLOATING)
                .stroke(Stroke::new(1.0, theme::BORDER_FLOATING))
                .corner_radius(CornerRadius::same(radius))
                .inner_margin(Margin::symmetric(13, 8)),
        )
        .show(ctx, |ui| {
            let full_rect = ui.max_rect();
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 7.0;

                // 顶栏：五态图标 + 状态指示 + 波形/倒计时 + 设置按钮
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                    voice_icon::paint_voice_icon_with_level(
                        ui.painter(),
                        icon_rect,
                        model.state,
                        model.anim,
                        model.elapsed_secs,
                        model.live_audio_level,
                    );

                    match model.state {
                        VoiceState::Idle => {
                            ui.label(theme::text_semibold("LexVox", 13.5, theme::TEXT_PRIMARY));
                            let (sep, _) =
                                ui.allocate_exact_size(Vec2::new(1.0, 12.0), Sense::hover());
                            ui.painter().line_segment(
                                [sep.center_top(), sep.center_bottom()],
                                Stroke::new(1.0, theme::BORDER_LINE),
                            );
                            if let Some(warn) = model.permission_warning {
                                theme::tag_pill(
                                    ui,
                                    &warn.badge,
                                    theme::STATUS_BAD_FG,
                                    theme::STATUS_BAD_BG,
                                );
                            } else {
                                ui.label(theme::text_regular("待机", 12.5, theme::TEXT_SECONDARY));
                            }
                            if model.snapshot.pending_queue_len > 0 {
                                theme::tag_pill(
                                    ui,
                                    &format!("待上屏 {}", model.snapshot.pending_queue_len),
                                    theme::STATUS_GOOD_FG,
                                    theme::STATUS_GOOD_BG,
                                );
                            }
                        }
                        VoiceState::Listening => {
                            let (dot_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                            ui.painter()
                                .circle_filled(dot_rect.center(), 3.5, theme::BRAND_RED);
                            ui.label(theme::text_medium(
                                model.state.label(),
                                13.0,
                                model.state.accent_color(),
                            ));
                            let (wave_rect, _) =
                                ui.allocate_exact_size(Vec2::new(66.0, 22.0), Sense::hover());
                            voice_icon::paint_wave_strip_with_level(
                                ui.painter(),
                                wave_rect,
                                model.anim,
                                model.elapsed_secs,
                                11,
                                model.live_audio_level,
                            );

                            // 已用 / 剩余时长与 5 秒倒计时提醒（SPEC.md + spec §8.1）
                            let timer = format!(
                                "{} / 剩 {}",
                                format_mmss(model.snapshot.segment_elapsed_ms),
                                format_mmss(model.snapshot.remaining_ms)
                            );
                            let timer_color = if model.snapshot.countdown_warning {
                                theme::STATUS_BAD_FG
                            } else {
                                theme::TEXT_SECONDARY
                            };
                            ui.label(theme::text_regular(timer, 11.5, timer_color));

                            if model.snapshot.rollover_flash {
                                theme::tag_pill(
                                    ui,
                                    &format!("已续段 #{}", model.snapshot.segment_index),
                                    theme::STATUS_WARN_FG,
                                    theme::STATUS_WARN_BG,
                                );
                            }
                        }
                        VoiceState::Processing => {
                            ui.label(theme::text_medium(
                                "识别中…",
                                13.0,
                                model.state.accent_color(),
                            ));
                            ui.label(theme::text_regular(
                                "句末全上下文重解码",
                                11.5,
                                theme::TEXT_SECONDARY,
                            ));
                        }
                        VoiceState::Done => {
                            ui.label(theme::text_medium(
                                "已完成",
                                13.0,
                                model.state.accent_color(),
                            ));
                            if model.snapshot.pending_queue_len > 0 {
                                theme::tag_pill(
                                    ui,
                                    &format!(
                                        "待上屏 · {} 句",
                                        model.snapshot.pending_queue_len
                                    ),
                                    theme::STATUS_WARN_FG,
                                    theme::STATUS_WARN_BG,
                                );
                            } else if model.snapshot.injected_count > 0 {
                                theme::tag_pill(
                                    ui,
                                    &format!("已上屏 · {} 句", model.snapshot.injected_count),
                                    theme::STATUS_GOOD_FG,
                                    theme::STATUS_GOOD_BG,
                                );
                            }
                        }
                        VoiceState::Error => {
                            ui.label(theme::text_medium("出错", 13.0, model.state.accent_color()));
                            if model.snapshot.pending_queue_len > 0 {
                                theme::tag_pill(
                                    ui,
                                    &format!("队列保留 {} 句", model.snapshot.pending_queue_len),
                                    theme::STATUS_BAD_FG,
                                    theme::STATUS_BAD_BG,
                                );
                            }
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let resp = egui::Frame::new()
                            .fill(theme::BG_PANEL_SUBTLE)
                            .stroke(Stroke::new(1.0, theme::BORDER_ROW))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(theme::text_medium(
                                        "设置",
                                        11.5,
                                        theme::TEXT_SECONDARY,
                                    ))
                                    .sense(Sense::click()),
                                )
                            })
                            .inner;
                        if resp.clicked() {
                            output.open_settings = true;
                        }
                    });
                });

                // 底栏：区分「预览中」「已定稿待上屏」「已上屏完成」「出错」四种语义视觉区
                if show_detail {
                    render_detail_strip(ui, model, &mut output);
                }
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

fn render_detail_strip(
    ui: &mut egui::Ui,
    model: &FloatingModel<'_>,
    output: &mut FloatingOutput,
) {
    let snap = model.snapshot;

    if model.state == VoiceState::Error {
        let msg = snap
            .error_message
            .as_deref()
            .or(snap.last_injection_error.as_deref())
            .unwrap_or("发生未知错误，请打开设置检查模型与麦克风/辅助功能权限。");
        egui::Frame::new()
            .fill(theme::STATUS_BAD_BG)
            .stroke(Stroke::new(1.0, theme::STATUS_BAD_FG.linear_multiply(0.35)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::tag_pill(ui, "上屏/管线错误", theme::STATUS_BAD_FG, theme::BG_MAIN);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(warn) = model.permission_warning {
                            let sys_resp = ui.add(
                                egui::Button::new(theme::text_medium(
                                    &warn.button_label,
                                    11.0,
                                    theme::STATUS_BAD_FG,
                                ))
                                .fill(theme::BG_MAIN)
                                .corner_radius(CornerRadius::same(8)),
                            );
                            if sys_resp.clicked() {
                                output.open_system_settings = Some(warn.target_pane);
                            }
                        }
                        if snap.pending_queue_len > 0 {
                            let retry_resp = ui.add(
                                egui::Button::new(theme::text_medium(
                                    "重试上屏",
                                    11.0,
                                    theme::BG_MAIN,
                                ))
                                .fill(theme::STATUS_BAD_FG)
                                .corner_radius(CornerRadius::same(8)),
                            );
                            if retry_resp.clicked() {
                                output.retry_injection = true;
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(theme::text_regular(
                        truncate_tail(msg, 88),
                        11.5,
                        theme::STATUS_BAD_FG,
                    ))
                    .wrap(),
                );
                if !snap.all_committed_text.is_empty() {
                    ui.add_space(3.0);
                    ui.add(
                        egui::Label::new(theme::text_medium(
                            format!("待重试：{}", truncate_tail(&snap.all_committed_text, 48)),
                            12.0,
                            theme::TEXT_PRIMARY,
                        ))
                        .wrap(),
                    );
                }
            });
        return;
    }

    match snap.display_mode {
        PreviewDisplayMode::StreamingPreview => {
            // 「预览中」：暖底红边 + 预览中徽标 + 闪烁光标，明确标示仅预览、不上屏
            egui::Frame::new()
                .fill(theme::BG_HERO)
                .stroke(Stroke::new(1.0, theme::BORDER_HERO))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        theme::tag_pill(ui, "预览中", theme::PRIMARY_ACTION, theme::BG_NAV_ACTIVE);
                        if snap.pending_queue_len > 0 {
                            theme::tag_pill(
                                ui,
                                &format!("前序已定稿 {}", snap.pending_queue_len),
                                theme::STATUS_GOOD_FG,
                                theme::STATUS_GOOD_BG,
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(theme::text_regular(
                                "流式预览 · 暂不上屏",
                                11.0,
                                theme::TEXT_SECONDARY,
                            ));
                        });
                    });
                    ui.add_space(4.0);
                    let display = format!("{}▍", truncate_tail(&snap.preview_text, 54));
                    ui.add(
                        egui::Label::new(theme::text_medium(display, 13.5, theme::TEXT_PRIMARY))
                            .wrap(),
                    );
                });
        }
        PreviewDisplayMode::FinalizedPending => {
            // 「已定稿待上屏」：暖黄/绿标 + 稳态正文 + 待上屏队列标注
            egui::Frame::new()
                .fill(theme::STATUS_WARN_BG)
                .stroke(Stroke::new(
                    1.0,
                    theme::STATUS_WARN_FG.linear_multiply(0.32),
                ))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        theme::tag_pill(ui, "已定稿待上屏", theme::STATUS_WARN_FG, theme::BG_MAIN);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let retry_resp = ui.add(
                                egui::Button::new(theme::text_medium(
                                    format!("重试 ({})", snap.pending_queue_len),
                                    11.0,
                                    theme::STATUS_WARN_FG,
                                ))
                                .fill(theme::BG_MAIN)
                                .corner_radius(CornerRadius::same(8)),
                            );
                            if retry_resp.clicked() {
                                output.retry_injection = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let text = if !snap.all_committed_text.is_empty() {
                        &snap.all_committed_text
                    } else {
                        &snap.latest_committed_text
                    };
                    ui.add(
                        egui::Label::new(theme::text_medium(
                            truncate_tail(text, 58),
                            13.5,
                            theme::TEXT_PRIMARY,
                        ))
                        .wrap(),
                    );
                });
        }
        PreviewDisplayMode::InjectedDone => {
            // 「已上屏完成」：翠绿语义卡片 + 纠错润色后的最终定稿文本
            egui::Frame::new()
                .fill(theme::STATUS_GOOD_BG)
                .stroke(Stroke::new(
                    1.0,
                    theme::STATUS_GOOD_FG.linear_multiply(0.32),
                ))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        theme::tag_pill(ui, "已纠错上屏", theme::STATUS_GOOD_FG, theme::BG_MAIN);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(theme::text_regular(
                                format!("累计 {} 句 · 已上屏不回改", snap.injected_count),
                                11.0,
                                theme::STATUS_GOOD_FG,
                            ));
                        });
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(theme::text_medium(
                            truncate_tail(&snap.last_injected_text, 58),
                            13.5,
                            theme::TEXT_PRIMARY,
                        ))
                        .wrap(),
                    );
                });
        }
        PreviewDisplayMode::Empty => {
            if model.state == VoiceState::Idle
                && let Some(warn) = model.permission_warning
            {
                egui::Frame::new()
                    .fill(theme::STATUS_WARN_BG)
                    .stroke(Stroke::new(
                        1.0,
                        theme::STATUS_WARN_FG.linear_multiply(0.35),
                    ))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            theme::tag_pill(ui, &warn.badge, theme::STATUS_WARN_FG, theme::BG_MAIN);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let diag_resp = ui.add(
                                        egui::Button::new(theme::text_medium(
                                            "诊断",
                                            11.0,
                                            theme::TEXT_SECONDARY,
                                        ))
                                        .fill(theme::BG_MAIN)
                                        .corner_radius(CornerRadius::same(8)),
                                    );
                                    if diag_resp.clicked() {
                                        output.open_diagnostics = true;
                                    }
                                    let open_resp = ui.add(
                                        egui::Button::new(theme::text_medium(
                                            &warn.button_label,
                                            11.0,
                                            theme::BG_MAIN,
                                        ))
                                        .fill(theme::STATUS_WARN_FG)
                                        .corner_radius(CornerRadius::same(8)),
                                    );
                                    if open_resp.clicked() {
                                        output.open_system_settings = Some(warn.target_pane);
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(theme::text_regular(
                                truncate_tail(&warn.message, 84),
                                11.5,
                                theme::STATUS_WARN_FG,
                            ))
                            .wrap(),
                        );
                    });
                return;
            }
            let hint = match model.state {
                VoiceState::Listening => "正在聆听…（普通话约每 640 ms 刷新一批流式预览）",
                VoiceState::Processing => "正在执行全上下文重解码并定稿…",
                VoiceState::Done => "本次录音已完成，未检测到有效语音。",
                _ => "就绪",
            };
            egui::Frame::new()
                .fill(theme::BG_PANEL_SUBTLE)
                .stroke(Stroke::new(1.0, theme::BORDER_LINE))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(theme::text_regular(hint, 12.0, theme::TEXT_SECONDARY));
                });
        }
    }
}

fn format_mmss(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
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
    fn timer_and_tail_truncation_preserve_utf8_boundaries() {
        assert_eq!(format_mmss(0), "00:00");
        assert_eq!(format_mmss(125_000), "02:05");
        assert_eq!(
            truncate_tail("民法典第三百五十六条", 20),
            "民法典第三百五十六条"
        );
        assert_eq!(truncate_tail("中华人民共和国民法典", 5), "…国民法典");
    }
}
