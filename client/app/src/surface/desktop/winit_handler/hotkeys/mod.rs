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

/// Resolve a Desktop `KeyCode` into a device-agnostic [`crate::code_editor::CodeEditorKey`] (s-1061).
pub(super) fn resolve_code_editor_key(
    code: KeyCode,
    shortcut_chord: bool,
    shift: bool,
) -> Option<crate::code_editor::CodeEditorKey> {
    use crate::code_editor::CodeEditorKey;
    if shortcut_chord {
        return match code {
            KeyCode::KeyA => Some(CodeEditorKey::SelectAll),
            KeyCode::KeyZ if shift => Some(CodeEditorKey::Redo),
            KeyCode::KeyZ => Some(CodeEditorKey::Undo),
            KeyCode::KeyY => Some(CodeEditorKey::Redo),
            KeyCode::Space => Some(CodeEditorKey::TriggerCompletion),
            _ => None,
        };
    }
    match code {
        KeyCode::ArrowLeft => Some(CodeEditorKey::Left),
        KeyCode::ArrowRight => Some(CodeEditorKey::Right),
        KeyCode::ArrowUp => Some(CodeEditorKey::Up),
        KeyCode::ArrowDown => Some(CodeEditorKey::Down),
        KeyCode::Home => Some(CodeEditorKey::Home),
        KeyCode::End => Some(CodeEditorKey::End),
        KeyCode::PageUp => Some(CodeEditorKey::PageUp),
        KeyCode::PageDown => Some(CodeEditorKey::PageDown),
        KeyCode::Backspace => Some(CodeEditorKey::Backspace),
        KeyCode::Delete => Some(CodeEditorKey::Delete),
        KeyCode::Enter | KeyCode::NumpadEnter => Some(CodeEditorKey::Enter),
        KeyCode::Tab => Some(CodeEditorKey::Tab),
        KeyCode::Escape => Some(CodeEditorKey::Escape),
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

/// Dispatch one Desktop key press into the focused Formula code editor (s-1061).
pub(super) fn dispatch_desktop_code_editor_key(
    lens: &mut crate::spatial_lens::SpatialLensController,
    code: KeyCode,
    shortcut_chord: bool,
    shift: bool,
    repeat: bool,
    text: Option<&str>,
) {
    if shortcut_chord && !repeat && code == KeyCode::KeyV {
        if let Some(clip) = crate::clipboard::read_text() {
            lens.on_code_editor_paste(&clip);
        }
    } else if let Some(ed_key) = resolve_code_editor_key(code, shortcut_chord, shift) {
        lens.on_code_editor_key(
            ed_key,
            crate::code_editor::CodeEditorModifiers {
                shift,
                ctrl: shortcut_chord,
            },
        );
    } else if !shortcut_chord {
        if let Some(t) = text {
            lens.on_text_input(t);
        }
    }
}

#[cfg(test)]
mod code_editor_tests {
    use super::*;
    use crate::code_editor::CodeEditorKey;
    use crate::surface::desktop::grab_laser::desktop_lens_scroll_steps_xy;
    use winit::event::MouseScrollDelta;

    #[test]
    fn desktop_code_editor_key_and_scroll_routing() {
        assert_eq!(
            resolve_code_editor_key(KeyCode::ArrowLeft, false, false),
            Some(CodeEditorKey::Left)
        );
        assert_eq!(
            resolve_code_editor_key(KeyCode::Enter, false, false),
            Some(CodeEditorKey::Enter)
        );
        assert_eq!(
            resolve_code_editor_key(KeyCode::Tab, false, false),
            Some(CodeEditorKey::Tab)
        );
        assert_eq!(
            resolve_code_editor_key(KeyCode::KeyZ, true, false),
            Some(CodeEditorKey::Undo)
        );
        assert_eq!(
            resolve_code_editor_key(KeyCode::KeyZ, true, true),
            Some(CodeEditorKey::Redo)
        );
        assert_eq!(
            resolve_code_editor_key(KeyCode::KeyY, true, false),
            Some(CodeEditorKey::Redo)
        );
        assert_eq!(
            resolve_code_editor_key(KeyCode::KeyA, true, false),
            Some(CodeEditorKey::SelectAll)
        );
        assert_eq!(
            resolve_code_editor_key(KeyCode::Space, true, false),
            Some(CodeEditorKey::TriggerCompletion)
        );
        assert_eq!(resolve_code_editor_key(KeyCode::Space, false, false), None);
        assert_eq!(
            desktop_lens_scroll_steps_xy(MouseScrollDelta::LineDelta(0.0, -1.0), false),
            (1, 0)
        );
        assert_eq!(
            desktop_lens_scroll_steps_xy(MouseScrollDelta::LineDelta(0.0, -1.0), true),
            (0, 4)
        );
        assert_eq!(
            desktop_lens_scroll_steps_xy(MouseScrollDelta::LineDelta(1.0, 0.0), false),
            (0, -4)
        );
    }
}
