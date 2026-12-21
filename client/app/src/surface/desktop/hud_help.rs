//! Lightweight Desktop screen-space idle controls hint HUD (issue #361 / s-700).
//!
//! Guarantees:
//! - Shows compact top-left keycap badges (`[Esc] Menu` · `[F5] POV` · `[1/2] Tool`) only when
//!   `eligible` is true (Dash closed, non-XR Desktop input ownership, Settings toggle ON, no keys
//!   held) and at least [`IDLE_SHOW_DELAY`] (3 seconds) has elapsed since the last user input or
//!   eligibility transition.
//! - Any user activity (`note_activity`) immediately hides the hint and restarts the
//!   3-second idle timer.
//! - Cached [`AdaptedLayout`] reused across frames while canvas size is unchanged.
//! - Pure layout builder into [`AdaptedLayout`] for the existing Desktop screen-space
//!   `SpatialLensGpu` overlay path (no new shaders or dependencies).
//!
//! Non-guarantees:
//! - XR head-locked HUD rendering (Desktop-only for #361).
//! - Full keybinding cheat sheet expansion (future extension).

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use crate::spatial_lens::{glass, prim::rounded_box_payload};
use crate::system_ui::paint::{to_ui_color, AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};

/// Idle duration without input before showing the Desktop controls hint HUD (#361).
pub(super) const IDLE_SHOW_DELAY: Duration = Duration::from_secs(3);

/// Desktop screen-space idle controls hint state.
#[derive(Default)]
pub(super) struct HudHelpState {
    last_activity: Option<Instant>,
    cached_layout: AdaptedLayout,
    cached_key: Option<(u32, u32)>,
}

impl HudHelpState {
    /// Record user input at `now`, immediately hiding the hint and restarting the idle timer.
    pub(super) fn note_activity(&mut self, now: Instant) {
        self.last_activity = Some(now);
    }

    /// Return a cached top-left hint [`AdaptedLayout`] when `eligible` and idle
    /// for at least [`IDLE_SHOW_DELAY`] at `now`.
    pub(super) fn layout_at(
        &mut self,
        eligible: bool,
        now: Instant,
        canvas_w: f32,
        canvas_h: f32,
    ) -> Option<&AdaptedLayout> {
        if !eligible {
            self.last_activity = None;
            return None;
        }
        let since = match self.last_activity {
            Some(ts) => ts,
            None => {
                // Start the idle countdown from the moment the HUD becomes eligible
                // (e.g. closing Dash or returning from XR).
                self.last_activity = Some(now);
                return None;
            }
        };
        if now.saturating_duration_since(since) < IDLE_SHOW_DELAY {
            return None;
        }
        let key = (canvas_w.to_bits(), canvas_h.to_bits());
        if self.cached_key != Some(key) {
            self.cached_layout.clear();
            build_help_layout_into(&mut self.cached_layout, canvas_w, canvas_h);
            self.cached_key = Some(key);
        }
        if self.cached_layout.paint.prims.is_empty() {
            return None;
        }
        Some(&self.cached_layout)
    }
}

fn push_key_badge(
    p: &mut AdaptedViewBuilder<'_>,
    x: f32,
    y: f32,
    key_label: &str,
    action: &str,
    key_w: f32,
) {
    const BADGE_H: f32 = 36.0;
    let action_w = 52.0;
    let badge_w = 8.0 + key_w + 10.0 + action_w + 8.0;
    let badge = Rect::new(x, y, badge_w, BADGE_H);
    let keycap = Rect::new(x + 8.0, y + 6.0, key_w, 24.0);
    let bg = Color::rgba(0.07, 0.09, 0.13, 0.86);
    let keycap_bg = Color::rgba(0.18, 0.22, 0.29, 0.96);
    let text_color = Color::rgba(0.92, 0.95, 1.0, 1.0);
    let keycap_text = Color::rgba(0.98, 0.99, 1.0, 1.0);

    p.push_rect_styled(
        badge,
        bg,
        Some(rounded_box_payload(8.0, 1.0, 0.0)),
        Some(glass::SHELL_BORDER.packed()),
    );
    p.push_rect_styled(
        keycap,
        keycap_bg,
        Some(rounded_box_payload(5.0, 1.0, 0.0)),
        Some(to_ui_color(Color::rgba(0.45, 0.52, 0.64, 0.90)).packed()),
    );
    p.with_clip(keycap, |p| {
        p.push_label(
            Rect::new(keycap.x + 4.0, keycap.y + 4.0, keycap.w - 8.0, 16.0),
            key_label,
            keycap_text,
            1.0,
        );
    });
    p.with_clip(badge, |p| {
        p.push_label(
            Rect::new(keycap.x + keycap.w + 10.0, badge.y + 10.0, action_w, 16.0),
            action,
            text_color,
            1.05,
        );
    });
}

fn build_help_layout_into(layout: &mut AdaptedLayout, canvas_w: f32, canvas_h: f32) {
    if !(canvas_w.is_finite() && canvas_h.is_finite()) {
        return;
    }
    const PAD_X: f32 = 16.0;
    const PAD_Y: f32 = 16.0;
    const GAP: f32 = 8.0;
    const ACTION_W: f32 = 52.0;
    const BADGE_H: f32 = 36.0;
    // badge_w = 8 + key_w + 10 + ACTION_W + 8
    let esc_key_w = 42.0_f32;
    let f5_key_w = 36.0_f32;
    let tool_key_w = 42.0_f32;
    let esc_badge_w = 8.0 + esc_key_w + 10.0 + ACTION_W + 8.0;
    let f5_badge_w = 8.0 + f5_key_w + 10.0 + ACTION_W + 8.0;
    let tool_badge_w = 8.0 + tool_key_w + 10.0 + ACTION_W + 8.0;
    let row_w = esc_badge_w + GAP + f5_badge_w + GAP + tool_badge_w;
    if canvas_w < PAD_X * 2.0 + row_w || canvas_h < PAD_Y * 2.0 + BADGE_H {
        return;
    }

    let mut p = AdaptedViewBuilder::new(layout);
    push_key_badge(&mut p, PAD_X, PAD_Y, "Esc", "Menu", esc_key_w);
    let f5_x = PAD_X + esc_badge_w + GAP;
    push_key_badge(&mut p, f5_x, PAD_Y, "F5", "POV", f5_key_w);
    push_key_badge(
        &mut p,
        f5_x + f5_badge_w + GAP,
        PAD_Y,
        "1/2",
        "Tool",
        tool_key_w,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_after_idle_delay_and_resets_on_activity() {
        let t0 = Instant::now();
        let mut help = HudHelpState::default();

        // First eligible frame starts the 3s countdown.
        assert!(help.layout_at(true, t0, 960.0, 540.0).is_none());
        assert!(help
            .layout_at(true, t0 + Duration::from_millis(2999), 960.0, 540.0)
            .is_none());

        let shown = match help.layout_at(true, t0 + IDLE_SHOW_DELAY, 960.0, 540.0) {
            Some(layout) => layout,
            None => panic!("hint must appear after 3s idle"),
        };
        // Three badges × (bg + keycap + 2 labels) = 12 prims.
        assert_eq!(shown.paint.prims.len(), 12);

        // Any input immediately hides the hint and restarts the 3s timer.
        let t_act = t0 + Duration::from_secs(4);
        help.note_activity(t_act);
        assert!(help.layout_at(true, t_act, 960.0, 540.0).is_none());
        assert!(help
            .layout_at(true, t_act + Duration::from_secs(2), 960.0, 540.0)
            .is_none());
        assert!(help
            .layout_at(true, t_act + IDLE_SHOW_DELAY, 960.0, 540.0)
            .is_some());
    }

    #[test]
    fn ineligible_clears_timer_and_restarts_countdown_on_return() {
        let t0 = Instant::now();
        let mut help = HudHelpState::default();

        assert!(help.layout_at(true, t0, 960.0, 540.0).is_none());
        assert!(help
            .layout_at(true, t0 + IDLE_SHOW_DELAY, 960.0, 540.0)
            .is_some());

        // Dash opened / XR mode / setting OFF hides immediately.
        let t_off = t0 + Duration::from_secs(5);
        assert!(help.layout_at(false, t_off, 960.0, 540.0).is_none());

        // Returning to eligible starts a fresh 3s countdown.
        let t_back = t0 + Duration::from_secs(10);
        assert!(help.layout_at(true, t_back, 960.0, 540.0).is_none());
        assert!(help
            .layout_at(true, t_back + Duration::from_secs(2), 960.0, 540.0)
            .is_none());
        assert!(help
            .layout_at(true, t_back + IDLE_SHOW_DELAY, 960.0, 540.0)
            .is_some());
    }

    #[test]
    fn layout_anchors_top_left_and_handles_tiny_or_nan_canvas() {
        let t0 = Instant::now();
        let mut help = HudHelpState::default();
        assert!(help.layout_at(true, t0, 960.0, 540.0).is_none());

        let layout = help
            .layout_at(true, t0 + IDLE_SHOW_DELAY, 960.0, 540.0)
            .expect("badge layout");
        let bg = layout.paint.prims[0].rect;
        assert_eq!(bg[0], 16.0);
        assert_eq!(bg[1], 16.0);
        assert!(bg[0] + bg[2] <= 960.0);
        assert!(bg[1] + bg[3] <= 540.0);

        assert!(help
            .layout_at(true, t0 + IDLE_SHOW_DELAY, 100.0, 540.0)
            .is_none());
        assert!(help
            .layout_at(true, t0 + IDLE_SHOW_DELAY, 960.0, f32::NAN)
            .is_none());
    }

    #[test]
    fn idle_hint_includes_f5_pov_and_tool_hotkey_badges() {
        let t0 = Instant::now();
        let mut help = HudHelpState::default();
        assert!(help.layout_at(true, t0, 960.0, 540.0).is_none());
        let layout = match help.layout_at(true, t0 + IDLE_SHOW_DELAY, 960.0, 540.0) {
            Some(layout) => layout,
            None => panic!("badge layout"),
        };
        assert_eq!(layout.paint.prims.len(), 12);
        // Esc badge_w = 8+42+10+52+8 = 120; F5 starts at 16+120+8 = 144.
        let second_bg = layout.paint.prims[4].rect;
        assert!(
            (second_bg[0] - 144.0).abs() < 1.0,
            "F5 badge x={}",
            second_bg[0]
        );
        // F5 badge_w = 8+36+10+52+8 = 114; 1/2 Tool starts at 144+114+8 = 266.
        let third_bg = layout.paint.prims[8].rect;
        assert!(
            (third_bg[0] - 266.0).abs() < 1.0,
            "1/2 Tool badge x={}",
            third_bg[0]
        );
    }
}
