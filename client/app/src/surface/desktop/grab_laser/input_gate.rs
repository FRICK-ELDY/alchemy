//! Pure input-gating helpers for Desktop wheel, Dash escape, shortcut chords, and Grab latches.
//!
//! Guarantees: deterministic, side-effect-free input classification for Desktop surface handlers.
//! Non-guarantees: winit event delivery or `App` state mutation beyond explicit latch refs.

use std::collections::HashSet;

use winit::event::MouseScrollDelta;
use winit::keyboard::{KeyCode, ModifiersState};

/// look-captured mouse-wheel gesture (Grab distance / item Scale / self Scale · s-696 / s-699).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::surface::desktop) enum DesktopWheelMode {
    /// Plain wheel while Grabbing: distance (#562).
    Distance,
    /// Shift+wheel while Grabbing: uniform item Scale (s-696).
    Scale,
    /// Ctrl+wheel while Context Scale ON: client-local self Scale (s-699); wins over Shift / Lens.
    SelfScale,
}

/// Resolve Grab/look wheel intent. Self Scale only when Context `scale_mode` is ON (s-698 / s-699).
pub(in crate::surface::desktop) fn desktop_wheel_mode(
    shift: bool,
    ctrl: bool,
    scale_mode: bool,
) -> DesktopWheelMode {
    if ctrl && scale_mode {
        DesktopWheelMode::SelfScale
    } else if shift {
        DesktopWheelMode::Scale
    } else {
        // scale_mode OFF + Ctrl alone → Distance (Grab) / Lens path (no Grab), not self Scale.
        DesktopWheelMode::Distance
    }
}

/// Convert a winit wheel delta into Spatial Lens 2D scroll steps `(vertical, horizontal)` (I-1 / s-1061).
pub(in crate::surface::desktop) fn desktop_lens_scroll_steps_xy(
    delta: MouseScrollDelta,
    shift: bool,
) -> (isize, isize) {
    let (raw_x, raw_y) = match delta {
        MouseScrollDelta::LineDelta(x, y) => (x, y),
        MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32),
    };
    let v = if raw_y > 0.0 {
        -1
    } else if raw_y < 0.0 {
        1
    } else {
        0
    };
    let h = if raw_x > 0.0 {
        -4
    } else if raw_x < 0.0 {
        4
    } else {
        0
    };
    if shift && h == 0 && v != 0 {
        (0, v * 4)
    } else {
        (v, h)
    }
}

/// Dash chrome needs a free OS cursor; look-capture must not stick after
/// programmatic `open = true` (Host lost, enter modal, …) — #364.
pub(in crate::surface::desktop) fn dash_requires_look_release(
    dash_open: bool,
    look_captured: bool,
) -> bool {
    dash_open && look_captured
}

/// Esc → Dash toggle edge. Ignore key-repeat and winit focus synthetics (#446).
///
/// On X11/Windows, releasing look-capture when Esc opens Dash can churn focus;
/// winit then synthesizes Pressed for keys still held (`is_synthetic`), which
/// would toggle the Dash closed on the same physical Esc.
pub(in crate::surface::desktop) fn escape_toggles_dash(
    pressed: bool,
    repeat: bool,
    is_synthetic: bool,
) -> bool {
    pressed && !repeat && !is_synthetic
}

/// Ctrl/Cmd chords (without Alt) are shortcuts; AltGr = Ctrl+Alt keeps text (#362).
///
/// Checks both `ModifiersChanged` and `keys_down` so X11/Xvfb synthetic chords
/// (e.g. `xdotool key ctrl+a`) still fire when `ModifiersChanged` lags or is omitted.
pub(in crate::surface::desktop) fn is_shortcut_chord(
    modifiers: ModifiersState,
    keys_down: &HashSet<KeyCode>,
) -> bool {
    let ctrl_or_super = modifiers.control_key()
        || modifiers.super_key()
        || keys_down.contains(&KeyCode::ControlLeft)
        || keys_down.contains(&KeyCode::ControlRight)
        || keys_down.contains(&KeyCode::SuperLeft)
        || keys_down.contains(&KeyCode::SuperRight);
    let alt = modifiers.alt_key()
        || keys_down.contains(&KeyCode::AltLeft)
        || keys_down.contains(&KeyCode::AltRight);
    ctrl_or_super && !alt
}

/// True if any modifier key (Ctrl / Alt / Super / Shift) is active via `ModifiersChanged`
/// or `keys_down` (s-934 · gates unmodified Desktop tool and Gizmo hotkeys).
pub(in crate::surface::desktop) fn has_any_modifier(
    modifiers: ModifiersState,
    keys_down: &HashSet<KeyCode>,
) -> bool {
    modifiers.control_key()
        || modifiers.alt_key()
        || modifiers.super_key()
        || modifiers.shift_key()
        || keys_down.contains(&KeyCode::ControlLeft)
        || keys_down.contains(&KeyCode::ControlRight)
        || keys_down.contains(&KeyCode::AltLeft)
        || keys_down.contains(&KeyCode::AltRight)
        || keys_down.contains(&KeyCode::SuperLeft)
        || keys_down.contains(&KeyCode::SuperRight)
        || keys_down.contains(&KeyCode::ShiftLeft)
        || keys_down.contains(&KeyCode::ShiftRight)
}

/// Desktop UI latch (x00ab): after reject, block new Grab until the button is released.
///
/// Kept on the surface layer (not prediction core) so XR can diverge later.
pub(in crate::surface::desktop) fn desktop_grab_may_start(
    needs_release: &mut bool,
    button_held: bool,
    just_rejected: bool,
) -> bool {
    if just_rejected {
        *needs_release = true;
    }
    if !button_held {
        *needs_release = false;
    }
    button_held && !*needs_release
}

/// World Grab hold gate (s-695): **RMB only**. LMB never counts as Grab.
///
/// `gizmo_captures` suppresses Grab while a Lens gizmo owns the pointer.
pub(in crate::surface::desktop) fn desktop_world_grab_button_held(
    rmb_down: bool,
    gizmo_captures: bool,
) -> bool {
    if gizmo_captures {
        return false;
    }
    rmb_down
}
