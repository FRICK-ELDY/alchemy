//! Pointer hover, click-select-place, and drag-to-pedestal handlers for [`GardenInteractionState`] (s-982 / s-983).
//!
//! Guarantees:
//! - Handles crystal drag-to-pedestal and select-then-click pedestal paths while keeping Dash
//!   widgets, modals, text inputs, and warnings strictly higher priority.
//! - Releases active drags unconditionally on pointer release, Dash hit, or gate block so no
//!   stuck grab survives mid-drag, out-of-bounds, focus-loss, or boot-restore transitions.
//!
//! Non-guarantees:
//! - Keyboard controls or sequential bridge timing (see `interaction.rs`).

#![forbid(unsafe_code)]

use std::time::Instant;

use super::hit_test::{
    hit_test_crystal, hit_test_pedestal, is_world_pos_over_pedestal,
    project_pointer_to_crystal_plane,
};
use super::interaction::GardenInteractionState;
use super::scene::CRYSTAL_IDLE_POS;
use super::state::{
    GardenInputGate, GardenInteractiveRegion, GardenPointerOutcome, GardenTouchPhase,
};

/// Minimum pointer travel in logical dp before a press-move gesture is treated as a drag.
const DRAG_THRESHOLD_DP: f32 = 6.0;

impl GardenInteractionState {
    /// Update crystal/pedestal hover and active drag position from pointer movement.
    ///
    /// Returns `true` when visual state changed (redraw update needed).
    pub fn on_pointer_move(
        &mut self,
        gate: GardenInputGate,
        region: Option<GardenInteractiveRegion>,
        pos: [f32; 2],
        dash_hit: bool,
        now: Instant,
    ) -> bool {
        if !gate.allows_interaction() {
            if !gate.allows_laser_grab() && self.has_transient() {
                self.clear_transient();
                self.note_visual_change(now);
                return true;
            }
            return false;
        }

        if self.dragging {
            let prev_pos = self.drag_world_pos;
            let prev_ped = self.pedestal_hovered;
            let dx = pos[0] - self.drag_start_pos[0];
            let dy = pos[1] - self.drag_start_pos[1];
            if dx * dx + dy * dy >= DRAG_THRESHOLD_DP * DRAG_THRESHOLD_DP {
                self.drag_moved = true;
            }
            if dash_hit {
                self.pedestal_hovered = false;
            } else if let Some(reg) = region {
                if let Some(world) = project_pointer_to_crystal_plane(reg, pos[0], pos[1]) {
                    self.drag_world_pos = Some(world);
                    self.pedestal_hovered =
                        hit_test_pedestal(reg, pos[0], pos[1]) || is_world_pos_over_pedestal(world);
                } else {
                    self.pedestal_hovered = false;
                }
            } else {
                self.pedestal_hovered = false;
            }
            let changed = self.drag_world_pos != prev_pos || self.pedestal_hovered != prev_ped;
            if changed {
                self.note_visual_change(now);
            }
            return changed;
        }

        let (next_hover, next_ped_hover) = if dash_hit {
            (false, false)
        } else if let Some(reg) = region {
            let crystal_hit = hit_test_crystal(reg, self.hit_test_visual_state(), pos[0], pos[1]);
            let ped_hit = !crystal_hit
                && self.phase == GardenTouchPhase::FirstScaffoldSpawned
                && hit_test_pedestal(reg, pos[0], pos[1]);
            (crystal_hit, ped_hit)
        } else {
            (false, false)
        };
        let prev_hover = self.hovered;
        let prev_ped = self.pedestal_hovered;
        let prev_pressed = self.pressed;
        self.hovered = next_hover;
        self.pedestal_hovered = next_ped_hover;
        if !next_hover {
            self.pressed = false;
        }
        let changed = self.hovered != prev_hover
            || self.pedestal_hovered != prev_ped
            || self.pressed != prev_pressed;
        if changed {
            self.note_visual_change(now);
        }
        changed
    }

    /// Handle primary pointer press/release against the garden crystal and pedestal.
    ///
    /// Returns [`GardenPointerOutcome::Consumed`] only when the crystal, pedestal (while selected),
    /// or an active drag was handled; never consumes clicks on Dash widgets, warnings, modals,
    /// or empty background space.
    pub fn on_pointer_button(
        &mut self,
        gate: GardenInputGate,
        region: Option<GardenInteractiveRegion>,
        pos: [f32; 2],
        pressed: bool,
        dash_hit: bool,
        now: Instant,
    ) -> GardenPointerOutcome {
        if !gate.allows_interaction() {
            if !gate.allows_laser_grab() && self.has_transient() {
                self.clear_transient();
                self.note_visual_change(now);
            }
            return GardenPointerOutcome::Ignored;
        }
        if dash_hit {
            if self.hovered
                || self.pedestal_hovered
                || self.pressed
                || self.dragging
                || (pressed && self.keyboard_focused)
            {
                self.cancel_drag_restore_origin();
                self.hovered = false;
                self.pedestal_hovered = false;
                self.pressed = false;
                if pressed {
                    self.keyboard_focused = false;
                }
                self.note_visual_change(now);
            }
            return GardenPointerOutcome::Ignored;
        }

        if !pressed {
            return self.handle_pointer_release(region, pos, now);
        }

        let Some(reg) = region else {
            return GardenPointerOutcome::Ignored;
        };

        // 1. Crystal hit: start drag (when unplaced) or reset to Idle (when already on pedestal).
        if hit_test_crystal(reg, self.hit_test_visual_state(), pos[0], pos[1]) {
            self.hovered = true;
            self.pressed = true;
            self.keyboard_focused = true;
            match self.phase {
                GardenTouchPhase::Idle => {
                    self.begin_drag(pos, GardenTouchPhase::Idle);
                    self.phase = GardenTouchPhase::FirstScaffoldSpawned;
                    self.note_visual_change(now);
                }
                GardenTouchPhase::FirstScaffoldSpawned => {
                    self.begin_drag(pos, GardenTouchPhase::FirstScaffoldSpawned);
                    self.phase = GardenTouchPhase::Idle;
                    self.note_visual_change(now);
                }
                GardenTouchPhase::BridgeBuilding { .. } | GardenTouchPhase::BridgeComplete => {
                    self.reset_to_idle(now);
                }
            }
            return GardenPointerOutcome::Consumed {
                phase_changed: true,
            };
        }

        // 2. Pedestal hit after crystal selection: place crystal on pedestal to build bridge.
        if self.phase == GardenTouchPhase::FirstScaffoldSpawned
            && hit_test_pedestal(reg, pos[0], pos[1])
        {
            self.pressed = true;
            self.keyboard_focused = true;
            self.place_crystal_on_pedestal(now);
            return GardenPointerOutcome::Consumed {
                phase_changed: true,
            };
        }

        // 3. Empty space click clears garden keyboard focus without consuming the click.
        if self.keyboard_focused {
            self.keyboard_focused = false;
            self.note_visual_change(now);
        }
        GardenPointerOutcome::Ignored
    }

    fn begin_drag(&mut self, pos: [f32; 2], origin_phase: GardenTouchPhase) {
        self.dragging = true;
        self.drag_moved = false;
        self.drag_start_pos = pos;
        self.drag_origin_phase = origin_phase;
        self.drag_world_pos = Some(CRYSTAL_IDLE_POS);
    }

    fn handle_pointer_release(
        &mut self,
        region: Option<GardenInteractiveRegion>,
        pos: [f32; 2],
        now: Instant,
    ) -> GardenPointerOutcome {
        if self.dragging {
            let moved = self.drag_moved;
            let origin = self.drag_origin_phase;
            let drag_world = self.drag_world_pos;
            self.clear_drag_fields();
            self.pressed = false;
            self.pedestal_hovered = false;

            if moved {
                let dropped_on_pedestal = region.is_some_and(|reg| {
                    hit_test_pedestal(reg, pos[0], pos[1])
                        || (point_in_region(reg, pos)
                            && drag_world.is_some_and(is_world_pos_over_pedestal))
                });
                if dropped_on_pedestal {
                    self.place_crystal_on_pedestal(now);
                    return GardenPointerOutcome::Consumed {
                        phase_changed: true,
                    };
                }
                // Mid-drag or out-of-bounds release: restore origin phase and leave no stuck drag.
                let phase_changed = self.phase != origin;
                self.phase = origin;
                self.note_visual_change(now);
                return GardenPointerOutcome::Consumed { phase_changed };
            }

            self.note_visual_change(now);
            return GardenPointerOutcome::Consumed {
                phase_changed: false,
            };
        }
        if self.pressed {
            self.pressed = false;
            self.note_visual_change(now);
            return GardenPointerOutcome::Consumed {
                phase_changed: false,
            };
        }
        GardenPointerOutcome::Ignored
    }
}

#[inline]
fn point_in_region(region: GardenInteractiveRegion, pos: [f32; 2]) -> bool {
    let [rx, ry, rw, rh] = region.rect;
    pos[0].is_finite()
        && pos[1].is_finite()
        && pos[0] >= rx
        && pos[1] >= ry
        && pos[0] < rx + rw
        && pos[1] < ry + rh
}
