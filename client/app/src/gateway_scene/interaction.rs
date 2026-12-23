//! Client-local onboarding garden interaction state machine (s-982 / s-983).
//!
//! Guarantees:
//! - Supports 3 equivalent paths to place the crystal on the pedestal, build the bridge
//!   sequentially, light the far beacon, and reversibly reset:
//!   1. Drag crystal to pedestal (see `pointer.rs`).
//!   2. Select crystal (click -> `FirstScaffoldSpawned`) then click pedestal (see `pointer.rs`).
//!   3. Keyboard only (`Tab` focus -> `Enter`/`Space` select -> `Enter`/`Space` place -> reset;
//!      `R`/`Backspace` always resets to `Idle`).
//! - Never leaves a stuck drag on mid-drag release, out-of-bounds release, cursor leave, window
//!   focus loss, resize, Dash click, or successful async boot restore.
//! - Honors `reduced_motion` by completing the bridge and lighting the far beacon immediately
//!   with unmistakable static visual changes.
//! - Measures input-to-first-visual-change reaction latency (`pending_visual_change_at` ->
//!   `complete_visual_change`).
//!
//! Non-guarantees:
//! - Automatic camera movement, forced tutorials, or blocking completion dialogs.
//! - Persisting garden state across sessions or exporting to shared `SceneStore`.

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use super::state::{
    GardenInputGate, GardenKey, GardenKeyOutcome, GardenTouchPhase, GardenVisualState,
    BRIDGE_SCAFFOLD_COUNT,
};

/// Step interval between sequential bridge scaffolds when `reduced_motion` is `false`.
pub const BRIDGE_STEP_INTERVAL: Duration = Duration::from_millis(140);

/// Client-local, non-persistent interaction state for the onboarding garden (s-982 / s-983).
#[derive(Clone, Debug, Default)]
pub struct GardenInteractionState {
    pub(super) phase: GardenTouchPhase,
    pub(super) hovered: bool,
    pub(super) pedestal_hovered: bool,
    pub(super) pressed: bool,
    pub(super) dragging: bool,
    pub(super) drag_moved: bool,
    pub(super) drag_start_pos: [f32; 2],
    pub(super) drag_origin_phase: GardenTouchPhase,
    pub(super) drag_world_pos: Option<[f32; 3]>,
    pub(super) keyboard_focused: bool,
    pub(super) reduced_motion: bool,
    bridge_step_started_at: Option<Instant>,
    pending_visual_change_at: Option<Instant>,
    last_reaction_ms: Option<f64>,
}

impl GardenInteractionState {
    /// Current discrete crystal/bridge phase.
    #[inline]
    pub const fn phase(&self) -> GardenTouchPhase {
        self.phase
    }

    /// True when the crystal is currently being dragged by the pointer.
    #[inline]
    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// True when the pointer is currently hovering the crystal.
    #[cfg(test)]
    #[inline]
    pub const fn is_hovered(&self) -> bool {
        self.hovered
    }

    /// True when the pointer is currently hovering the pedestal drop target.
    #[cfg(test)]
    #[inline]
    pub const fn is_pedestal_hovered(&self) -> bool {
        self.pedestal_hovered
    }

    /// True when the crystal is currently held down by the pointer.
    #[cfg(test)]
    #[inline]
    pub const fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// True when the garden holds keyboard focus.
    #[cfg(test)]
    #[inline]
    pub const fn is_keyboard_focused(&self) -> bool {
        self.keyboard_focused
    }

    /// Snapshot of visual state for CPU scene layout and GPU uniform caching.
    #[inline]
    pub const fn visual_state(&self) -> GardenVisualState {
        GardenVisualState {
            phase: self.phase,
            hovered: self.hovered,
            pedestal_hovered: self.pedestal_hovered,
            pressed: self.pressed,
            dragging: self.dragging,
            keyboard_focused: self.keyboard_focused,
            reduced_motion: self.reduced_motion,
            drag_world_pos: self.drag_world_pos,
        }
    }

    /// Most recently measured input-to-presented-visual-change latency in milliseconds.
    #[cfg(test)]
    #[inline]
    pub const fn last_reaction_ms(&self) -> Option<f64> {
        self.last_reaction_ms
    }

    /// True when a visual change has been queued and is awaiting its first presented frame.
    #[cfg(test)]
    #[inline]
    pub const fn has_pending_visual_change(&self) -> bool {
        self.pending_visual_change_at.is_some()
    }

    /// Enable or disable reduced-motion mode. If enabled while the bridge is mid-build, finishes
    /// the bridge immediately so completion is visually unmistakable without waiting for animation.
    pub fn set_reduced_motion(&mut self, reduced: bool, now: Instant) {
        if self.reduced_motion == reduced {
            return;
        }
        self.reduced_motion = reduced;
        if reduced && matches!(self.phase, GardenTouchPhase::BridgeBuilding { .. }) {
            self.phase = GardenTouchPhase::BridgeComplete;
            self.bridge_step_started_at = None;
            self.note_visual_change(now);
        }
    }

    /// Advance sequential bridge construction steps based on monotonic time.
    ///
    /// Returns `true` when the visible scaffold count or completion state changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let GardenTouchPhase::BridgeBuilding { built_scaffolds } = self.phase else {
            return false;
        };
        if self.reduced_motion {
            self.phase = GardenTouchPhase::BridgeComplete;
            self.bridge_step_started_at = None;
            return true;
        }
        let started = *self.bridge_step_started_at.get_or_insert(now);
        let step_ms = BRIDGE_STEP_INTERVAL.as_millis();
        let elapsed_ms = now.saturating_duration_since(started).as_millis();
        let steps = (elapsed_ms / step_ms.max(1)).min(u128::from(BRIDGE_SCAFFOLD_COUNT) + 1) as u8;
        if steps >= BRIDGE_SCAFFOLD_COUNT {
            self.phase = GardenTouchPhase::BridgeComplete;
            self.bridge_step_started_at = None;
            return true;
        }
        let next_scaffolds = (1 + steps).min(BRIDGE_SCAFFOLD_COUNT);
        if next_scaffolds != built_scaffolds {
            self.phase = GardenTouchPhase::BridgeBuilding {
                built_scaffolds: next_scaffolds,
            };
            return true;
        }
        false
    }

    /// Clear transient pointer hover, press, and active drag (e.g. cursor leaves window;
    /// preserves keyboard focus and non-dragged phase).
    pub fn clear_pointer_hover(&mut self) {
        self.cancel_drag_restore_origin();
        self.hovered = false;
        self.pedestal_hovered = false;
        self.pressed = false;
        self.pending_visual_change_at = None;
    }

    /// Clear transient hover / press / active drag / keyboard focus (on focus loss, resize,
    /// Dash click, or successful boot restore). Preserves completed or selected phase.
    pub fn clear_transient(&mut self) {
        self.cancel_drag_restore_origin();
        self.hovered = false;
        self.pedestal_hovered = false;
        self.pressed = false;
        self.keyboard_focused = false;
        self.pending_visual_change_at = None;
    }

    /// Clear all garden interaction state including `phase` (e.g. when entering a room).
    pub fn reset_all(&mut self) {
        self.phase = GardenTouchPhase::Idle;
        self.hovered = false;
        self.pedestal_hovered = false;
        self.pressed = false;
        self.clear_drag_fields();
        self.keyboard_focused = false;
        self.bridge_step_started_at = None;
        self.pending_visual_change_at = None;
    }

    pub(super) fn clear_drag_fields(&mut self) {
        self.dragging = false;
        self.drag_moved = false;
        self.drag_start_pos = [0.0, 0.0];
        self.drag_origin_phase = GardenTouchPhase::Idle;
        self.drag_world_pos = None;
    }

    pub(super) fn cancel_drag_restore_origin(&mut self) {
        if self.dragging {
            let origin = self.drag_origin_phase;
            let moved = self.drag_moved;
            self.clear_drag_fields();
            if moved {
                self.phase = origin;
            }
        }
    }

    /// Stable base visual state used for pointer hit-testing so hover lift/scale and press
    /// shrink never cause edge flicker during pointer hover/click.
    #[inline]
    pub(super) const fn hit_test_visual_state(&self) -> GardenVisualState {
        GardenVisualState {
            phase: self.phase,
            hovered: false,
            pedestal_hovered: false,
            pressed: false,
            dragging: false,
            keyboard_focused: false,
            reduced_motion: self.reduced_motion,
            drag_world_pos: None,
        }
    }

    pub(super) fn has_transient(&self) -> bool {
        self.hovered
            || self.pedestal_hovered
            || self.pressed
            || self.dragging
            || self.keyboard_focused
    }

    pub(super) fn note_visual_change(&mut self, now: Instant) {
        // Preserve the earliest pending input timestamp so rapid events never under-report latency.
        if self.pending_visual_change_at.is_none() {
            self.pending_visual_change_at = Some(now);
        }
    }

    pub(super) fn place_crystal_on_pedestal(&mut self, now: Instant) {
        self.clear_drag_fields();
        self.pedestal_hovered = false;
        if self.reduced_motion {
            self.phase = GardenTouchPhase::BridgeComplete;
            self.bridge_step_started_at = None;
        } else {
            self.phase = GardenTouchPhase::BridgeBuilding { built_scaffolds: 1 };
            self.bridge_step_started_at = Some(now);
        }
        self.note_visual_change(now);
    }

    pub(super) fn reset_to_idle(&mut self, now: Instant) -> bool {
        let had_drag = self.dragging;
        self.clear_drag_fields();
        self.pedestal_hovered = false;
        self.bridge_step_started_at = None;
        let changed = self.phase != GardenTouchPhase::Idle || had_drag;
        if changed {
            self.phase = GardenTouchPhase::Idle;
            self.note_visual_change(now);
        }
        changed
    }

    /// Handle keyboard interaction with the onboarding garden.
    ///
    /// Respects [`GardenInputGate`]: modals, text inputs, IME, and active warnings always win.
    pub fn on_keyboard_action(
        &mut self,
        gate: GardenInputGate,
        key: GardenKey,
        now: Instant,
    ) -> GardenKeyOutcome {
        if !gate.allows_interaction() {
            if !gate.allows_laser_grab() && self.has_transient() {
                self.clear_transient();
                self.note_visual_change(now);
            }
            return GardenKeyOutcome::Ignored;
        }

        match key {
            GardenKey::FocusToggle => {
                self.keyboard_focused = !self.keyboard_focused;
                self.note_visual_change(now);
                GardenKeyOutcome::Consumed {
                    phase_changed: false,
                }
            }
            GardenKey::Activate => {
                if !self.keyboard_focused {
                    return GardenKeyOutcome::Ignored;
                }
                match self.phase {
                    GardenTouchPhase::Idle => {
                        self.phase = GardenTouchPhase::FirstScaffoldSpawned;
                        self.note_visual_change(now);
                    }
                    GardenTouchPhase::FirstScaffoldSpawned => {
                        self.place_crystal_on_pedestal(now);
                    }
                    GardenTouchPhase::BridgeBuilding { .. } | GardenTouchPhase::BridgeComplete => {
                        self.reset_to_idle(now);
                    }
                }
                GardenKeyOutcome::Consumed {
                    phase_changed: true,
                }
            }
            GardenKey::Reset => {
                if !self.keyboard_focused {
                    return GardenKeyOutcome::Ignored;
                }
                let changed = self.reset_to_idle(now);
                GardenKeyOutcome::Consumed {
                    phase_changed: changed,
                }
            }
        }
    }

    /// Finalize pending input-to-visual-change latency measurement once the updated garden frame
    /// has been presented. Returns the measured duration in milliseconds if one was pending.
    pub fn complete_visual_change(&mut self, presented_at: Instant) -> Option<f64> {
        let started = self.pending_visual_change_at.take()?;
        let us = u64::try_from(presented_at.saturating_duration_since(started).as_micros())
            .unwrap_or(u64::MAX);
        let ms = (us as f64) / 1000.0;
        self.last_reaction_ms = Some(ms);
        Some(ms)
    }
}
