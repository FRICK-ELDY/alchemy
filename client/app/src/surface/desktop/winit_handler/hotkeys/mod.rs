//! Pure Desktop Common Tools & 3D Gizmo keyboard hotkey classification (s-934 / s-1058).
//!
//! Guarantees:
//! - Maps unmodified Desktop key presses (while owning input, Dash closed, not editing text,
//!   non-repeat, non-synthetic) to Common Tools actions: `Digit1` -> `Unequip`,
//!   `Digit2` -> `Equip(CommonToolKind::DevTool)`, `Digit3` -> `Equip(CommonToolKind::FluxTool)`.
//! - Always prioritizes `Digit1` / `Digit2` / `Digit3` tool hotkeys even while Spatial Lens
//!   (Inspector) is visible; legacy `KeyU` toggle and `Digit1`/`Digit2`/`Digit3` Gizmo mode
//!   shortcuts are removed while `KeyX` (World/Local) and `KeyG` (Snap) remain active.
//!
//! Non-guarantees:
//! - XR Emulator input forwarding (handled upstream before these resolvers run).
//! - User-configurable keybinding remapping or `Digit4`..`Digit9` tool assignments.

use winit::keyboard::KeyCode;

use crate::tools::CommonToolKind;

#[cfg(test)]
mod tests;

/// Action resolved from a Desktop Common Tools hotkey press (s-934).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DesktopToolHotkeyAction {
    /// Unequip the active tool (`1` key · bare hands).
    Unequip,
    /// Explicitly equip a specific [`CommonToolKind`] (`2` key -> `DevTool`, `3` key -> `FluxTool`).
    Equip(CommonToolKind),
}

/// Input gating context for Desktop Common Tools hotkeys (s-934).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DesktopToolHotkeyContext {
    pub(super) pressed: bool,
    pub(super) repeat: bool,
    pub(super) is_synthetic: bool,
    pub(super) owns_input: bool,
    pub(super) dash_open: bool,
    pub(super) dash_accepts_text: bool,
    pub(super) lens_editing_text: bool,
    pub(super) any_modifier: bool,
}

/// Resolve a physical key event into a Desktop Common Tools hotkey action, if eligible.
pub(super) fn resolve_desktop_tool_hotkey(
    code: KeyCode,
    ctx: DesktopToolHotkeyContext,
) -> Option<DesktopToolHotkeyAction> {
    if !ctx.pressed
        || ctx.repeat
        || ctx.is_synthetic
        || !ctx.owns_input
        || ctx.dash_open
        || ctx.dash_accepts_text
        || ctx.lens_editing_text
        || ctx.any_modifier
    {
        return None;
    }
    match code {
        KeyCode::Digit1 => Some(DesktopToolHotkeyAction::Unequip),
        KeyCode::Digit2 => Some(DesktopToolHotkeyAction::Equip(CommonToolKind::DevTool)),
        KeyCode::Digit3 => Some(DesktopToolHotkeyAction::Equip(CommonToolKind::FluxTool)),
        _ => None,
    }
}

/// Action resolved from a Desktop 3D Gizmo keyboard shortcut (S14 / s-934).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DesktopGizmoShortcutAction {
    /// `X`: toggle World / Local Gizmo coordinate space.
    ToggleSpace,
    /// `G`: cycle snap step for the active Gizmo mode.
    CycleSnap,
}

/// Input gating context for Desktop 3D Gizmo keyboard shortcuts (S14 / s-934).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DesktopGizmoShortcutContext {
    pub(super) pressed: bool,
    pub(super) repeat: bool,
    pub(super) is_synthetic: bool,
    pub(super) owns_input: bool,
    pub(super) lens_visible: bool,
    pub(super) dash_open: bool,
    pub(super) context_radial_open: bool,
    pub(super) lens_editing_text: bool,
    pub(super) any_modifier: bool,
}

/// Resolve a physical key event into a Desktop 3D Gizmo shortcut action, if eligible.
///
/// Legacy `Digit1`/`Digit2`/`Digit3` mode switches were removed in s-934 so `1`/`2`/`3` always
/// drive Common Tools unequip/equip even while Inspector is open.
pub(super) fn resolve_desktop_gizmo_shortcut(
    code: KeyCode,
    ctx: DesktopGizmoShortcutContext,
) -> Option<DesktopGizmoShortcutAction> {
    if !ctx.pressed
        || ctx.repeat
        || ctx.is_synthetic
        || !ctx.owns_input
        || !ctx.lens_visible
        || ctx.dash_open
        || ctx.context_radial_open
        || ctx.lens_editing_text
        || ctx.any_modifier
    {
        return None;
    }
    match code {
        KeyCode::KeyX => Some(DesktopGizmoShortcutAction::ToggleSpace),
        KeyCode::KeyG => Some(DesktopGizmoShortcutAction::CycleSnap),
        _ => None,
    }
}

/// Apply a resolved Desktop 3D Gizmo shortcut to [`crate::spatial_lens::SpatialLensState`].
pub(super) fn apply_desktop_gizmo_shortcut(
    lens_state: &mut crate::spatial_lens::SpatialLensState,
    action: DesktopGizmoShortcutAction,
) {
    match action {
        DesktopGizmoShortcutAction::ToggleSpace => {
            lens_state.gizmo_space = lens_state.gizmo_space.toggle();
        }
        DesktopGizmoShortcutAction::CycleSnap => {
            let mode = lens_state.gizmo_mode;
            lens_state.gizmo_snap.cycle_for_mode(mode);
        }
    }
}
