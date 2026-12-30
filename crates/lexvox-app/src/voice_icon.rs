//! 五态语音状态图标与声波动画（规格来源：assets/design/voice-icon/SPEC.md）。
//! 聆听态为参数化帧率即时绘制动画，接入音频后按平滑电平调制柱高（静音收为短柱）；
//! 待机、识别中、已完成、出错为静态态切换，不空转刷新。

use crate::theme;
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use lexvox_core::PipelinePhase;
use std::time::Duration;

const GRID: f32 = 24.0;
const WAVE_SEQ: [u8; 12] = [1, 2, 4, 5, 3, 2, 3, 5, 4, 3, 1, 2];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceState {
    #[default]
    Idle,
    Listening,
    Processing,
    Done,
    Error,
}

impl From<PipelinePhase> for VoiceState {
    fn from(value: PipelinePhase) -> Self {
        match value {
            PipelinePhase::Idle => Self::Idle,
            PipelinePhase::Listening => Self::Listening,
            PipelinePhase::Processing => Self::Processing,
            PipelinePhase::Done => Self::Done,
            PipelinePhase::Error => Self::Error,
        }
    }
}

impl VoiceState {
    pub const ALL: [Self; 5] = [
        Self::Idle,
        Self::Listening,
        Self::Processing,
        Self::Done,
        Self::Error,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "待机",
            Self::Listening => "聆听中",
            Self::Processing => "识别中",
            Self::Done => "已完成",
            Self::Error => "出错",
        }
    }

    pub fn accent_color(self) -> Color32 {
        match self {
            Self::Idle => theme::TEXT_PRIMARY,
            Self::Listening => theme::PRIMARY_ACTION,
            Self::Processing => theme::BRAND_WINE,
            Self::Done => theme::STATUS_GOOD_FG,
            Self::Error => theme::STATUS_BAD_FG,
        }
    }

    pub fn is_animated(self) -> bool {
        matches!(self, Self::Listening)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceAnimConfig {
    pub fps: u32,
    pub period_secs: f32,
}

impl Default for VoiceAnimConfig {
    fn default() -> Self {
        Self {
            fps: 12,
            period_secs: 1.0,
        }
    }
}

impl VoiceAnimConfig {
    pub const PRESET_FPS: [u32; 3] = [6, 12, 24];

    pub fn frame_interval(self) -> Duration {
        let fps = self.fps.max(1) as f64;
        Duration::from_secs_f64(1.0 / fps)
    }

    /// 将经过时间换算为采样点再映射到 12 帧聆听周期（SPEC.md 时间与状态规则）。
    pub fn listening_frame(self, elapsed_secs: f64) -> usize {
        let fps = self.fps.max(1) as f64;
        let period = f64::from(self.period_secs.max(0.1));
        let sample_index = (elapsed_secs.max(0.0) * fps).floor();
        let t = sample_index / fps / period;
        ((t * 12.0).floor() as usize) % 12
    }

    /// 返回五根声柱高度（24 格母版高度范围 2..=6）。
    #[cfg(test)]
    pub fn listening_bar_heights(self, elapsed_secs: f64) -> [u8; 5] {
        self.listening_bar_heights_with_level(elapsed_secs, None)
    }

    /// 带实时音频平滑电平调制的声柱高度（`Some(0.0)` 静音收为短柱 2；`None` 走纯演示序列）。
    pub fn listening_bar_heights_with_level(
        self,
        elapsed_secs: f64,
        audio_level: Option<f32>,
    ) -> [u8; 5] {
        let frame = self.listening_frame(elapsed_secs);
        let mut out = [0u8; 5];
        for (idx, offset) in (-2isize..=2).enumerate() {
            let seq_idx = ((frame as isize + 2 * offset).rem_euclid(12)) as usize;
            let raw = WAVE_SEQ[seq_idx];
            out[idx] = match audio_level {
                None => raw + 1,
                Some(lv) => {
                    let clamped = lv.clamp(0.0, 1.0);
                    if clamped <= 0.02 {
                        2
                    } else {
                        let scaled = (f32::from(raw) * (0.28 + 0.72 * clamped)).round() as u8;
                        (scaled + 1).clamp(2, 6)
                    }
                }
            };
        }
        out
    }
}

/// 按 24 格母版在给定逻辑矩形内绘制五态法槌图标（无电平调制版本）。
pub fn paint_voice_icon(
    painter: &egui::Painter,
    rect: Rect,
    state: VoiceState,
    anim: VoiceAnimConfig,
    elapsed_secs: f64,
) {
    paint_voice_icon_with_level(painter, rect, state, anim, elapsed_secs, None);
}

/// 按 24 格母版在给定逻辑矩形内绘制五态法槌图标，左上角对齐物理像素网格。
pub fn paint_voice_icon_with_level(
    painter: &egui::Painter,
    rect: Rect,
    state: VoiceState,
    anim: VoiceAnimConfig,
    elapsed_secs: f64,
    audio_level: Option<f32>,
) {
    let ppp = painter.ctx().pixels_per_point();
    let origin = Pos2::new(
        (rect.min.x * ppp).round() / ppp,
        (rect.min.y * ppp).round() / ppp,
    );
    let cell = ((rect.width().min(rect.height()) * ppp) / GRID)
        .floor()
        .max(1.0)
        / ppp;

    let dot = |x: i32, y: i32, w: i32, h: i32, color: Color32| {
        let min = origin + Vec2::new(x as f32 * cell, y as f32 * cell);
        let size = Vec2::new(w as f32 * cell, h as f32 * cell);
        painter.rect_filled(Rect::from_min_size(min, size), 0.0, color);
    };

    // 槌头主体（与 voice-icon/index.html 24 格母版逐格一致）
    dot(4, 5, 16, 11, theme::BRAND_DARK_WINE);
    dot(3, 6, 18, 9, theme::BRAND_DARK_WINE);
    dot(5, 6, 14, 9, theme::BRAND_CREAM);
    dot(6, 7, 12, 7, theme::BRAND_RED);
    // 两侧端头
    dot(1, 8, 2, 5, theme::BRAND_DARK_WINE);
    dot(21, 8, 2, 5, theme::BRAND_DARK_WINE);
    // 左立柱
    dot(3, 4, 2, 13, theme::BRAND_DARK_WINE);
    dot(2, 5, 4, 11, theme::BRAND_DARK_WINE);
    dot(3, 5, 2, 11, theme::BRAND_RED);
    dot(3, 5, 1, 8, theme::BRAND_LIGHT_RED);
    // 右立柱
    dot(19, 4, 2, 13, theme::BRAND_DARK_WINE);
    dot(18, 5, 4, 11, theme::BRAND_DARK_WINE);
    dot(19, 5, 2, 11, theme::BRAND_RED);
    dot(19, 5, 1, 8, theme::BRAND_LIGHT_RED);

    // 眼睛：出错态切感叹号，其余态为奶白十字眼
    if state == VoiceState::Error {
        for x in [9, 15] {
            dot(x, 8, 2, 3, theme::BRAND_CREAM);
            dot(x, 12, 2, 1, theme::BRAND_CREAM);
        }
    } else {
        dot(8, 8, 2, 5, theme::BRAND_CREAM);
        dot(7, 10, 4, 1, theme::BRAND_CREAM);
        dot(14, 8, 2, 5, theme::BRAND_CREAM);
        dot(13, 10, 4, 1, theme::BRAND_CREAM);
    }

    // 槌柄区域五态指示（中心 x=12，基准 y=19）
    let mid = 12;
    let base_y = 19;
    match state {
        VoiceState::Idle => {
            dot(mid - 2, base_y, 4, 1, theme::BRAND_DARK_WINE);
        }
        VoiceState::Listening => {
            let heights = anim.listening_bar_heights_with_level(elapsed_secs, audio_level);
            for (idx, a) in (-2..=2).enumerate() {
                let h = heights[idx] as i32;
                let x = mid + 2 * a - i32::from(a <= 0);
                let y = base_y - h / 2;
                let w = if a == 0 { 2 } else { 1 };
                dot(x, y, w, h, theme::BRAND_RED);
            }
        }
        VoiceState::Processing => {
            dot(mid - 4, base_y, 2, 2, theme::VOICE_DOT_INACTIVE);
            dot(mid - 1, base_y - 1, 2, 2, theme::BRAND_RED);
            dot(mid + 2, base_y, 2, 2, theme::VOICE_DOT_INACTIVE);
        }
        VoiceState::Done => {
            const CHECK_POINTS: [(i32, i32); 8] = [
                (-4, 0),
                (-3, 1),
                (-2, 2),
                (-1, 1),
                (0, 0),
                (1, -1),
                (2, -2),
                (3, -3),
            ];
            for (dx, dy) in CHECK_POINTS {
                dot(mid + dx, base_y + dy, 2, 2, theme::BRAND_WINE);
            }
        }
        VoiceState::Error => {
            for a in -3..=3 {
                dot(mid + a - 1, base_y + a, 2, 1, theme::BRAND_RED);
                dot(mid - a - 1, base_y + a, 2, 1, theme::BRAND_RED);
            }
        }
    }
}

/// 悬浮窗聆听态横向声波条动画（支持实时平滑电平调制，静音收为短柱）。
#[allow(dead_code)]
pub fn paint_wave_strip_with_level(
    painter: &egui::Painter,
    rect: Rect,
    anim: VoiceAnimConfig,
    elapsed_secs: f64,
    bar_count: usize,
    audio_level: Option<f32>,
) {
    if bar_count == 0 || rect.width() <= 4.0 || rect.height() <= 4.0 {
        return;
    }
    let frame = anim.listening_frame(elapsed_secs);
    let bar_w = 3.0;
    let gap = 3.0;
    let total_w = bar_count as f32 * bar_w + (bar_count.saturating_sub(1) as f32) * gap;
    let start_x = rect.min.x + ((rect.width() - total_w) * 0.5).max(0.0);
    let center_y = rect.center().y;
    let max_h = (rect.height() - 4.0).max(4.0);

    for i in 0..bar_count {
        let base_level = WAVE_SEQ[(frame + i * 2) % WAVE_SEQ.len()] as f32 / 5.0;
        let level = match audio_level {
            None => base_level,
            Some(lv) => {
                let c = lv.clamp(0.0, 1.0);
                if c <= 0.02 {
                    0.08
                } else {
                    base_level * (0.22 + 0.78 * c)
                }
            }
        };
        let h = (4.0 + level * (max_h - 4.0)).round();
        let x = start_x + i as f32 * (bar_w + gap);
        let bar_rect = Rect::from_min_size(Pos2::new(x, center_y - h * 0.5), Vec2::new(bar_w, h));
        painter.rect_filled(bar_rect, 1.5, theme::BRAND_RED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listening_state_requests_continuous_animation() {
        assert!(!VoiceState::Idle.is_animated());
        assert!(VoiceState::Listening.is_animated());
        assert!(!VoiceState::Processing.is_animated());
        assert!(!VoiceState::Done.is_animated());
        assert!(!VoiceState::Error.is_animated());
    }

    #[test]
    fn listening_frame_respects_fps_and_period() {
        let cfg = VoiceAnimConfig {
            fps: 12,
            period_secs: 1.0,
        };
        assert_eq!(cfg.listening_frame(0.0), 0);
        assert_eq!(cfg.listening_frame(0.5), 6);
        assert_eq!(cfg.listening_frame(1.0), 0);

        let slow = VoiceAnimConfig {
            fps: 6,
            period_secs: 2.0,
        };
        assert_eq!(slow.listening_frame(0.5), 3);
    }

    #[test]
    fn listening_bar_heights_stay_within_spec_bounds() {
        let cfg = VoiceAnimConfig::default();
        for step in 0..12 {
            let heights = cfg.listening_bar_heights(step as f64 / 12.0);
            assert!(heights.iter().all(|&h| (2..=6).contains(&h)));
        }
        // 静音电平应收敛为短柱（2 格）
        assert_eq!(
            cfg.listening_bar_heights_with_level(0.25, Some(0.0)),
            [2, 2, 2, 2, 2]
        );
    }
}
