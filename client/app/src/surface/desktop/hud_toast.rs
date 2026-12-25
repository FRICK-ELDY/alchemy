//! Lightweight Desktop screen-space HUD toast for in-world feedback (issue #407).
//!
//! Guarantees:
//! - Timed single-slot toast (`Warning` / `Hint`) with deterministic expiry at `now`.
//! - `Warning` (e.g. host Grab reject) is never overwritten by a lower-priority `Hint`
//!   while active; `Warning` may replace `Hint`.
//! - Cached [`AdaptedLayout`] reused across frames while the active toast and canvas size
//!   are unchanged (layout is cached and pixel-snapped at build time; transient 1-line GPU
//!   packing runs per visible frame).
//! - Pure layout builder into [`AdaptedLayout`] for the existing Desktop screen-space
//!   `SpatialLensGpu` overlay path (no new shaders or dependencies).
//!
//! Non-guarantees:
//! - Multi-toast stacking or queue history.
//! - XR head-locked toast rendering (Desktop-only for #407).

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::time::{Duration, Instant};

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};

/// Shown when the host rejects a Desktop Grab attempt (issue #407).
pub(super) const GRAB_HOST_REJECT_MSG: &str =
    "Grab rejected by host (too far, held by another user, or not allowed)";

/// Shown when the user presses Grab without aiming at a grabbable box (issue #407).
pub(super) const GRAB_MISS_HINT_MSG: &str =
    "Aim at a floor box until it brightens, then hold RMB to grab";

pub(super) const GRAB_HOST_REJECT_DURATION: Duration = Duration::from_millis(3500);
pub(super) const GRAB_MISS_HINT_DURATION: Duration = Duration::from_millis(2500);
pub(super) const DEV_TOOL_EQUIPPED_MSG: &str =
    "Dev Tool equipped — LMB select, I / R / Context Inspector, 1 unequip";
pub(super) const DEV_TOOL_UNEQUIPPED_MSG: &str = "Dev Tool unequipped (press 2 to equip)";
pub(super) const DEV_TOOL_SELECTED_MSG: &str =
    "Dev Tool target selected — press I / R or Context > Open Inspector";
pub(super) const DEV_TOOL_ROOT_SELECTED_MSG: &str =
    "Dev Tool selection cleared (Root) — press I / R or Context > Open Inspector";
pub(super) const DEV_TOOL_CREATE_ENTITY_REQUESTED_MSG: &str = "Dev Tool: New Entity requested";
pub(super) const DEV_TOOL_CREATE_ENTITY_UNAVAILABLE_MSG: &str =
    "Dev Tool: New Entity needs Live session with edit permission";
pub(super) const FLUX_TOOL_EQUIPPED_MSG: &str =
    "Flux Tool equipped — LMB select node, Context radial for Node actions, 1 unequip";
pub(super) const FLUX_TOOL_UNEQUIPPED_MSG: &str = "Flux Tool unequipped (press 3 to equip)";
pub(super) const FLUX_TOOL_SELECTED_MSG: &str =
    "Flux Tool target selected — open Context radial for Pack/Unpack or Delete";
pub(super) const FLUX_TOOL_CLEARED_MSG: &str = "Flux Tool selection cleared";
pub(super) const DEV_TOOL_TOAST_DURATION: Duration = Duration::from_millis(2500);
pub(super) const AVATAR_IMPORT_TOAST_DURATION: Duration = Duration::from_millis(4500);
pub(super) const AVATAR_HOVER_TOAST_DURATION: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HudToastKind {
    Warning,
    Hint,
}

#[derive(Clone, Debug)]
struct ActiveToast {
    kind: HudToastKind,
    message: Cow<'static, str>,
    expires_at: Instant,
    generation: u64,
}

/// Single-slot timed HUD toast state for Desktop 3D view.
#[derive(Default)]
pub(super) struct HudToastState {
    active: Option<ActiveToast>,
    next_generation: u64,
    cached_layout: AdaptedLayout,
    cached_key: Option<(u64, u32, u32)>,
}

impl HudToastState {
    fn bump_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        self.next_generation
    }

    fn set_toast(
        &mut self,
        kind: HudToastKind,
        message: Cow<'static, str>,
        duration: Duration,
        now: Instant,
    ) {
        if let Some(cur) = self.active.as_mut() {
            if cur.kind == kind && cur.message == message {
                cur.expires_at = now + duration;
                return;
            }
        }
        let generation = self.bump_generation();
        self.active = Some(ActiveToast {
            kind,
            message,
            expires_at: now + duration,
            generation,
        });
    }

    /// Show a high-priority warning toast (replaces any active toast).
    pub(super) fn show_warning(
        &mut self,
        message: impl Into<Cow<'static, str>>,
        duration: Duration,
        now: Instant,
    ) {
        self.set_toast(HudToastKind::Warning, message.into(), duration, now);
    }

    /// Show a lower-priority hint toast unless an unexpired `Warning` is currently active.
    pub(super) fn show_hint(
        &mut self,
        message: impl Into<Cow<'static, str>>,
        duration: Duration,
        now: Instant,
    ) {
        if let Some(cur) = self.active.as_ref() {
            if cur.kind == HudToastKind::Warning && now < cur.expires_at {
                return;
            }
        }
        self.set_toast(HudToastKind::Hint, message.into(), duration, now);
    }

    /// Clear any active toast immediately.
    pub(super) fn clear(&mut self) {
        self.active = None;
    }

    /// Clear the active toast only when it is a `Hint` whose message matches `expected`
    /// (preserves active `Warning` toasts and unrelated hints).
    pub(super) fn clear_matching_hint(&mut self, expected: &str) {
        if let Some(cur) = self.active.as_ref() {
            if cur.kind == HudToastKind::Hint && cur.message.as_ref() == expected {
                self.active = None;
            }
        }
    }

    /// Return the active toast at `now`, clearing it if expired.
    #[cfg(test)]
    pub(super) fn active_at(&mut self, now: Instant) -> Option<(HudToastKind, &str)> {
        if self.active.as_ref().is_some_and(|c| now >= c.expires_at) {
            self.active = None;
            return None;
        }
        self.active.as_ref().map(|c| (c.kind, c.message.as_ref()))
    }

    /// Return a cached, centered bottom-bar [`AdaptedLayout`] when a toast is active at `now`.
    pub(super) fn layout_at(
        &mut self,
        now: Instant,
        canvas_w: f32,
        canvas_h: f32,
    ) -> Option<&AdaptedLayout> {
        if self.active.as_ref().is_some_and(|c| now >= c.expires_at) {
            self.active = None;
            return None;
        }
        let cur = self.active.as_ref()?;
        let key = (cur.generation, canvas_w.to_bits(), canvas_h.to_bits());
        if self.cached_key != Some(key) {
            self.cached_layout.clear();
            build_toast_layout_into(
                &mut self.cached_layout,
                cur.kind,
                cur.message.as_ref(),
                canvas_w,
                canvas_h,
            );
            self.cached_key = Some(key);
        }
        if self.cached_layout.paint.prims.is_empty() {
            return None;
        }
        Some(&self.cached_layout)
    }
}

fn build_toast_layout_into(
    layout: &mut AdaptedLayout,
    kind: HudToastKind,
    message: &str,
    canvas_w: f32,
    canvas_h: f32,
) {
    if !(canvas_w.is_finite() && canvas_h.is_finite()) {
        return;
    }
    let max_w = (canvas_w - 16.0).max(0.0);
    if !(max_w >= 32.0 && canvas_h >= 32.0) {
        return;
    }
    let bar_w = (canvas_w - 96.0)
        .clamp(0.0, 760.0)
        .max(max_w.min(360.0))
        .min(max_w)
        .round();
    let bar_h = 44.0_f32.min(canvas_h).round();
    let x = ((canvas_w - bar_w) * 0.5).max(0.0).round();
    let y = (canvas_h - bar_h - 48.0)
        .clamp(0.0, (canvas_h - bar_h).max(0.0))
        .round();

    let (bg, accent, text_color) = match kind {
        HudToastKind::Warning => (
            Color::rgba(0.14, 0.08, 0.08, 0.92),
            Color::rgba(0.95, 0.42, 0.28, 1.0),
            Color::rgba(1.0, 0.93, 0.90, 1.0),
        ),
        HudToastKind::Hint => (
            Color::rgba(0.08, 0.11, 0.16, 0.88),
            Color::rgba(0.38, 0.68, 0.98, 1.0),
            Color::rgba(0.90, 0.95, 1.0, 1.0),
        ),
    };

    let mut p = AdaptedViewBuilder::new(layout);
    p.push_rect(Rect::new(x, y, bar_w, bar_h), bg);
    p.push_rect(Rect::new(x, y, 5.0, bar_h), accent);
    let text_w = (bar_w - 32.0).max(0.0);
    p.with_clip(Rect::new(x + 16.0, y, text_w, bar_h), |p| {
        p.push_label(
            Rect::new(x + 16.0, y + 12.0, text_w, 20.0),
            message,
            text_color,
            1.0,
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_expires_at_deadline() {
        let t0 = Instant::now();
        let mut toast = HudToastState::default();
        toast.show_warning(GRAB_HOST_REJECT_MSG, Duration::from_secs(3), t0);
        assert_eq!(
            toast.active_at(t0 + Duration::from_secs(2)),
            Some((HudToastKind::Warning, GRAB_HOST_REJECT_MSG))
        );
        assert_eq!(toast.active_at(t0 + Duration::from_secs(3)), None);
        assert_eq!(toast.active_at(t0 + Duration::from_secs(4)), None);
    }

    #[test]
    fn hint_does_not_override_active_warning() {
        let t0 = Instant::now();
        let mut toast = HudToastState::default();
        toast.show_warning(GRAB_HOST_REJECT_MSG, Duration::from_secs(3), t0);
        toast.show_hint(
            GRAB_MISS_HINT_MSG,
            Duration::from_secs(2),
            t0 + Duration::from_secs(1),
        );
        assert_eq!(
            toast.active_at(t0 + Duration::from_secs(1)),
            Some((HudToastKind::Warning, GRAB_HOST_REJECT_MSG))
        );
    }

    #[test]
    fn warning_replaces_hint_and_clear_removes_toast() {
        let t0 = Instant::now();
        let mut toast = HudToastState::default();
        toast.show_hint(GRAB_MISS_HINT_MSG, Duration::from_secs(2), t0);
        assert_eq!(
            toast.active_at(t0),
            Some((HudToastKind::Hint, GRAB_MISS_HINT_MSG))
        );
        toast.show_warning(
            GRAB_HOST_REJECT_MSG,
            Duration::from_secs(3),
            t0 + Duration::from_millis(500),
        );
        assert_eq!(
            toast.active_at(t0 + Duration::from_millis(500)),
            Some((HudToastKind::Warning, GRAB_HOST_REJECT_MSG))
        );
        toast.clear();
        assert_eq!(toast.active_at(t0 + Duration::from_millis(500)), None);
    }

    #[test]
    fn layout_emits_background_accent_and_label_and_stays_in_narrow_canvas() {
        let t0 = Instant::now();
        let mut toast = HudToastState::default();
        toast.show_warning(GRAB_HOST_REJECT_MSG, Duration::from_secs(3), t0);
        let layout = toast
            .layout_at(t0, 1280.0, 720.0)
            .expect("active toast must build layout");
        assert_eq!(layout.paint.prims.len(), 3);

        let narrow = toast
            .layout_at(t0, 240.0, 180.0)
            .expect("narrow canvas must still build layout");
        assert_eq!(narrow.paint.prims.len(), 3);
        let bg = narrow.paint.prims[0].rect;
        assert!(bg[0] >= 0.0 && bg[0] + bg[2] <= 240.0);
        assert!(bg[1] >= 0.0 && bg[1] + bg[3] <= 180.0);

        assert!(toast.layout_at(t0, 16.0, 180.0).is_none());
        assert!(toast.layout_at(t0, 1280.0, f32::NAN).is_none());
    }

    #[test]
    fn toast_layout_stays_within_responsive_viewport_matrix() {
        let matrix = [
            (480.0_f32, 800.0_f32),
            (960.0, 540.0),
            (1280.0, 720.0),
            (1920.0, 1080.0),
            (3440.0, 1440.0),
        ];
        let t0 = Instant::now();
        let mut toast = HudToastState::default();
        toast.show_warning(GRAB_HOST_REJECT_MSG, Duration::from_secs(3), t0);
        for (w, h) in matrix {
            let layout = toast
                .layout_at(t0, w, h)
                .unwrap_or_else(|| panic!("toast layout at {w}x{h}"));
            assert_eq!(layout.paint.prims.len(), 3);
            for prim in &layout.paint.prims {
                let [x, y, rw, rh] = prim.rect;
                assert!(
                    x >= -1.0 && y >= -1.0 && x + rw <= w + 1.0 && y + rh <= h + 1.0,
                    "toast prim {prim:?} escaped {w}x{h}"
                );
            }
        }
    }
}
