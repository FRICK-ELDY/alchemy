//! Client-local onboarding garden crystal interaction, hit-testing, and input arbitration (s-982).
//!
//! Guarantees:
//! - Restricts pointer hit-testing to the dedicated garden viewport rectangle and the crystal's
//!   3D model-space volume using the exact same `garden_view_proj` and `model_matrix` as rendering,
//!   so resize / DPI / narrow-wide layout changes keep rendered crystal position and hit aligned.
//! - Never turns the whole screen into a transparent click target: clicks outside `region.rect` or
//!   missing the crystal volume return `Ignored`.
//! - Prioritizes Dash menus, text inputs / IME, modals, and active warnings over garden input via
//!   [`GardenInputGate`], and never triggers connection, look-capture, or shared scene edits.
//! - Supports equivalent keyboard operation (`Tab` focus toggle, `Enter`/`Space` activate/toggle,
//!   `R`/`Backspace` reset) while focused.
//! - Measures input-to-first-visual-change reaction latency (`pending_visual_change_at` →
//!   `complete_visual_change`).
//!
//! Non-guarantees:
//! - Drag-to-pedestal bridge completion (s-983).
//! - Persisting garden state across sessions or exporting to shared `SceneStore`.

#![forbid(unsafe_code)]

use std::time::Instant;

use super::hit_test::hit_test_crystal;

/// Discrete progression phase of the minimal crystal-touch interaction (s-982).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GardenTouchPhase {
    /// Initial state: crystal hovers above pedestal; no scaffold has spawned yet.
    #[default]
    Idle,
    /// Crystal activated once: the first scaffold appears along the broken light guide.
    FirstScaffoldSpawned,
}

/// Pure visual state snapshot passed from [`GardenInteractionState`] into the CPU/GPU scene builder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct GardenVisualState {
    pub phase: GardenTouchPhase,
    pub hovered: bool,
    pub pressed: bool,
    pub keyboard_focused: bool,
}

impl GardenVisualState {
    /// Compact deterministic bitmask for GPU uniform cache invalidation.
    #[inline]
    pub const fn cache_key(self) -> u8 {
        let phase_bit = match self.phase {
            GardenTouchPhase::Idle => 0,
            GardenTouchPhase::FirstScaffoldSpawned => 1,
        };
        phase_bit
            | ((self.hovered as u8) << 1)
            | ((self.pressed as u8) << 2)
            | ((self.keyboard_focused as u8) << 3)
    }
}

/// Dedicated unobstructed viewport region where garden pointer interaction is permitted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GardenInteractiveRegion {
    /// Full logical canvas width in dp.
    pub canvas_w: f32,
    /// Full logical canvas height in dp.
    pub canvas_h: f32,
    /// Dedicated garden sub-rectangle `[x, y, w, h]` in logical dp (top-left origin).
    pub rect: [f32; 4],
    /// Off-center NDC focus shift matching `GardenFrameInput::focus_ndc_offset`.
    pub focus_ndc_offset: [f32; 2],
}

/// Priority gate ensuring menus, text inputs, modals, and warnings always win over garden input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GardenInputGate {
    /// True when `should_render_garden` is true for the current frame.
    pub garden_visible: bool,
    /// True when `GatewaySceneRenderer` initialized its GPU pipelines (not in fallback mode).
    pub renderer_ready: bool,
    /// True when Desktop currently owns user input (`DesktopRole::owns_input`).
    pub owns_input: bool,
    /// True when Dash overlay is open.
    pub dash_open: bool,
    /// True when Dash is specifically showing the primary Welcome view (with dedicated garden rect).
    pub welcome_active: bool,
    /// True when any modal/popup is open (Report dialog, ToS re-consent, mic menu, session enter).
    pub modal_active: bool,
    /// True when any text input field or OS IME composition is active (Dash or Spatial Lens).
    pub text_input_active: bool,
    /// True when an actionable connection warning (`OperatorMismatch` / cleartext remote warning) is shown.
    pub warning_active: bool,
    /// True when Context Radial is open or Desktop look-capture is active.
    pub context_radial_or_look_captured: bool,
}

impl GardenInputGate {
    /// Return `true` iff garden pointer/keyboard interaction is allowed right now.
    #[inline]
    pub const fn allows_interaction(&self) -> bool {
        self.garden_visible
            && self.renderer_ready
            && self.owns_input
            && (!self.dash_open || self.welcome_active)
            && !self.modal_active
            && !self.text_input_active
            && !self.warning_active
            && !self.context_radial_or_look_captured
    }
}

/// Logical keyboard actions routed to the onboarding garden when allowed by [`GardenInputGate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenKey {
    /// `Tab` / `Shift+Tab`: toggle keyboard focus between Welcome primary CTA and garden crystal.
    FocusToggle,
    /// `Enter` / `Space` while focused: activate crystal (spawn first scaffold / toggle reset).
    Activate,
    /// `R` / `Backspace` while focused: explicitly reset to `Idle` (undo first scaffold).
    Reset,
}

/// Result of attempting to route a pointer click/release to the garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenPointerOutcome {
    /// Pointer event hit/belonged to the crystal and was consumed by the garden.
    Consumed { phase_changed: bool },
    /// Pointer event did not belong to the garden; caller continues normal handling.
    Ignored,
}

/// Result of attempting to route a keyboard key to the garden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenKeyOutcome {
    /// Key was consumed by the garden (never leaks into connect / look-capture / shared edit).
    Consumed { phase_changed: bool },
    /// Key was not consumed by the garden; caller continues normal handling.
    Ignored,
}

/// Client-local, non-persistent interaction state for the onboarding garden crystal (s-982).
#[derive(Clone, Debug, Default)]
pub struct GardenInteractionState {
    phase: GardenTouchPhase,
    hovered: bool,
    pressed: bool,
    keyboard_focused: bool,
    pending_visual_change_at: Option<Instant>,
    last_reaction_ms: Option<f64>,
}

impl GardenInteractionState {
    /// Current discrete crystal/scaffold phase.
    #[inline]
    pub const fn phase(&self) -> GardenTouchPhase {
        self.phase
    }

    /// True when the pointer is currently hovering the crystal.
    #[cfg(test)]
    #[inline]
    pub const fn is_hovered(&self) -> bool {
        self.hovered
    }

    /// True when the crystal is currently held down by the pointer.
    #[cfg(test)]
    #[inline]
    pub const fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// True when the crystal holds keyboard focus.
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
            pressed: self.pressed,
            keyboard_focused: self.keyboard_focused,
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

    /// Clear transient pointer hover/press (e.g. when cursor leaves window; preserves keyboard focus).
    pub fn clear_pointer_hover(&mut self) {
        self.hovered = false;
        self.pressed = false;
        self.pending_visual_change_at = None;
    }

    /// Clear transient hover / press / keyboard focus (on focus loss, resize, or Dash click).
    /// Preserves `phase` so resizing the window does not wipe an already-spawned scaffold.
    pub fn clear_transient(&mut self) {
        self.hovered = false;
        self.pressed = false;
        self.keyboard_focused = false;
        self.pending_visual_change_at = None;
    }

    /// Stable base visual state used for pointer hit-testing so hover lift/scale and press
    /// shrink never cause edge flicker during pointer hover/click.
    #[inline]
    const fn hit_test_visual_state(&self) -> GardenVisualState {
        GardenVisualState {
            phase: self.phase,
            hovered: false,
            pressed: false,
            keyboard_focused: false,
        }
    }

    /// Clear all garden interaction state including `phase` (e.g. when entering a room).
    pub fn reset_all(&mut self) {
        self.phase = GardenTouchPhase::Idle;
        self.hovered = false;
        self.pressed = false;
        self.keyboard_focused = false;
        self.pending_visual_change_at = None;
    }

    fn note_visual_change(&mut self, now: Instant) {
        // Preserve the earliest pending input timestamp so rapid events never under-report latency.
        if self.pending_visual_change_at.is_none() {
            self.pending_visual_change_at = Some(now);
        }
    }

    fn toggle_phase(&mut self, now: Instant) {
        self.phase = match self.phase {
            GardenTouchPhase::Idle => GardenTouchPhase::FirstScaffoldSpawned,
            GardenTouchPhase::FirstScaffoldSpawned => GardenTouchPhase::Idle,
        };
        self.note_visual_change(now);
    }

    /// Update crystal hover state from pointer movement.
    ///
    /// Returns `true` when hover state changed (visual update needed).
    pub fn on_pointer_move(
        &mut self,
        gate: GardenInputGate,
        region: Option<GardenInteractiveRegion>,
        pos: [f32; 2],
        dash_hit: bool,
        now: Instant,
    ) -> bool {
        let next_hover = if !gate.allows_interaction() || dash_hit {
            false
        } else if let Some(reg) = region {
            hit_test_crystal(reg, self.hit_test_visual_state(), pos[0], pos[1])
        } else {
            false
        };
        let prev_hover = self.hovered;
        let prev_pressed = self.pressed;
        self.hovered = next_hover;
        if !next_hover {
            self.pressed = false;
        }
        let changed = self.hovered != prev_hover || self.pressed != prev_pressed;
        if changed {
            self.note_visual_change(now);
        }
        changed
    }

    /// Handle primary pointer press/release against the garden crystal.
    ///
    /// Returns [`GardenPointerOutcome::Consumed`] only when the crystal itself was hit (or a
    /// crystal press is being released); never consumes clicks on Dash widgets, warnings, modals,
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
            if self.hovered || self.pressed || self.keyboard_focused {
                self.clear_transient();
                self.note_visual_change(now);
            }
            return GardenPointerOutcome::Ignored;
        }
        if dash_hit {
            if self.hovered || self.pressed || (pressed && self.keyboard_focused) {
                self.hovered = false;
                self.pressed = false;
                if pressed {
                    self.keyboard_focused = false;
                }
                self.note_visual_change(now);
            }
            return GardenPointerOutcome::Ignored;
        }

        if !pressed {
            if self.pressed {
                self.pressed = false;
                self.note_visual_change(now);
                return GardenPointerOutcome::Consumed {
                    phase_changed: false,
                };
            }
            return GardenPointerOutcome::Ignored;
        }

        let Some(reg) = region else {
            return GardenPointerOutcome::Ignored;
        };
        if !hit_test_crystal(reg, self.hit_test_visual_state(), pos[0], pos[1]) {
            if self.keyboard_focused {
                self.keyboard_focused = false;
                self.note_visual_change(now);
            }
            return GardenPointerOutcome::Ignored;
        }

        self.hovered = true;
        self.pressed = true;
        self.keyboard_focused = true;
        self.toggle_phase(now);
        GardenPointerOutcome::Consumed {
            phase_changed: true,
        }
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
            if self.keyboard_focused || self.hovered || self.pressed {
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
                self.toggle_phase(now);
                GardenKeyOutcome::Consumed {
                    phase_changed: true,
                }
            }
            GardenKey::Reset => {
                if !self.keyboard_focused {
                    return GardenKeyOutcome::Ignored;
                }
                let changed = self.phase != GardenTouchPhase::Idle;
                if changed {
                    self.phase = GardenTouchPhase::Idle;
                    self.note_visual_change(now);
                }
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
