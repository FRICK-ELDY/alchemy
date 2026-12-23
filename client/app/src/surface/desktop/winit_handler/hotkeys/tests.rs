use std::collections::HashSet;
use std::time::{Duration, Instant};

use alchemy_client_core::gizmo::GizmoMode;
use alchemy_shared_sim::SceneStore;
use winit::keyboard::{KeyCode, ModifiersState};

use super::*;
use crate::surface::desktop::app_frame::{apply_equip_common_tool, apply_unequip_common_tool};
use crate::surface::desktop::grab_laser::has_any_modifier;
use crate::surface::desktop::hud_toast::{
    HudToastKind, HudToastState, DEV_TOOL_EQUIPPED_MSG, DEV_TOOL_UNEQUIPPED_MSG,
};
use crate::tools::{ToolEquipOutcome, ToolEquipState};

fn eligible_tool_ctx() -> DesktopToolHotkeyContext {
    DesktopToolHotkeyContext {
        pressed: true,
        repeat: false,
        is_synthetic: false,
        owns_input: true,
        dash_open: false,
        dash_accepts_text: false,
        lens_editing_text: false,
        any_modifier: false,
    }
}

fn eligible_gizmo_ctx() -> DesktopGizmoShortcutContext {
    DesktopGizmoShortcutContext {
        pressed: true,
        repeat: false,
        is_synthetic: false,
        owns_input: true,
        lens_visible: true,
        dash_open: false,
        context_radial_open: false,
        lens_editing_text: false,
        any_modifier: false,
    }
}

#[test]
fn digit2_equips_dev_tool_digit3_equips_flux_tool_digit1_unequips_and_legacy_key_u_is_removed() {
    let ctx = eligible_tool_ctx();
    assert_eq!(
        resolve_desktop_tool_hotkey(KeyCode::Digit2, ctx),
        Some(DesktopToolHotkeyAction::Equip(CommonToolKind::DevTool))
    );
    assert_eq!(
        resolve_desktop_tool_hotkey(KeyCode::Digit3, ctx),
        Some(DesktopToolHotkeyAction::Equip(CommonToolKind::FluxTool))
    );
    assert_eq!(
        resolve_desktop_tool_hotkey(KeyCode::Digit1, ctx),
        Some(DesktopToolHotkeyAction::Unequip)
    );
    assert_eq!(resolve_desktop_tool_hotkey(KeyCode::KeyU, ctx), None);
    assert_eq!(resolve_desktop_tool_hotkey(KeyCode::Digit4, ctx), None);
}

#[test]
fn tool_hotkeys_do_not_fire_when_gated() {
    let base = eligible_tool_ctx();
    let blocked_cases = [
        (
            "released",
            DesktopToolHotkeyContext {
                pressed: false,
                ..base
            },
        ),
        (
            "repeat",
            DesktopToolHotkeyContext {
                repeat: true,
                ..base
            },
        ),
        (
            "synthetic",
            DesktopToolHotkeyContext {
                is_synthetic: true,
                ..base
            },
        ),
        (
            "not_owning_input",
            DesktopToolHotkeyContext {
                owns_input: false,
                ..base
            },
        ),
        (
            "dash_open",
            DesktopToolHotkeyContext {
                dash_open: true,
                ..base
            },
        ),
        (
            "dash_accepts_text",
            DesktopToolHotkeyContext {
                dash_accepts_text: true,
                ..base
            },
        ),
        (
            "lens_editing_text",
            DesktopToolHotkeyContext {
                lens_editing_text: true,
                ..base
            },
        ),
        (
            "any_modifier",
            DesktopToolHotkeyContext {
                any_modifier: true,
                ..base
            },
        ),
    ];

    for (label, ctx) in blocked_cases {
        assert_eq!(
            resolve_desktop_tool_hotkey(KeyCode::Digit1, ctx),
            None,
            "Digit1 must be blocked when {label}"
        );
        assert_eq!(
            resolve_desktop_tool_hotkey(KeyCode::Digit2, ctx),
            None,
            "Digit2 must be blocked when {label}"
        );
    }
}

#[test]
fn has_any_modifier_detects_all_modifiers_from_state_and_keys_down() {
    let empty = HashSet::new();
    assert!(!has_any_modifier(ModifiersState::empty(), &empty));
    assert!(has_any_modifier(ModifiersState::CONTROL, &empty));
    assert!(has_any_modifier(ModifiersState::ALT, &empty));
    assert!(has_any_modifier(ModifiersState::SUPER, &empty));
    assert!(has_any_modifier(ModifiersState::SHIFT, &empty));

    for key in [
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
        KeyCode::ShiftLeft,
        KeyCode::ShiftRight,
    ] {
        let mut down = HashSet::new();
        down.insert(key);
        assert!(
            has_any_modifier(ModifiersState::empty(), &down),
            "expected modifier detection for {key:?}"
        );
    }
}

#[test]
fn gizmo_shortcuts_do_not_fire_when_gated() {
    let base = eligible_gizmo_ctx();
    let blocked_cases = [
        (
            "released",
            DesktopGizmoShortcutContext {
                pressed: false,
                ..base
            },
        ),
        (
            "repeat",
            DesktopGizmoShortcutContext {
                repeat: true,
                ..base
            },
        ),
        (
            "synthetic",
            DesktopGizmoShortcutContext {
                is_synthetic: true,
                ..base
            },
        ),
        (
            "not_owning_input",
            DesktopGizmoShortcutContext {
                owns_input: false,
                ..base
            },
        ),
        (
            "lens_hidden",
            DesktopGizmoShortcutContext {
                lens_visible: false,
                ..base
            },
        ),
        (
            "dash_open",
            DesktopGizmoShortcutContext {
                dash_open: true,
                ..base
            },
        ),
        (
            "context_radial_open",
            DesktopGizmoShortcutContext {
                context_radial_open: true,
                ..base
            },
        ),
        (
            "lens_editing_text",
            DesktopGizmoShortcutContext {
                lens_editing_text: true,
                ..base
            },
        ),
        (
            "any_modifier",
            DesktopGizmoShortcutContext {
                any_modifier: true,
                ..base
            },
        ),
    ];

    for (label, ctx) in blocked_cases {
        assert_eq!(
            resolve_desktop_gizmo_shortcut(KeyCode::KeyX, ctx),
            None,
            "KeyX must be blocked when {label}"
        );
        assert_eq!(
            resolve_desktop_gizmo_shortcut(KeyCode::KeyG, ctx),
            None,
            "KeyG must be blocked when {label}"
        );
    }
}

#[test]
fn inspector_open_prioritizes_tool_hotkeys_without_mutating_gizmo_mode() {
    let tool_ctx = eligible_tool_ctx();
    let gizmo_ctx = eligible_gizmo_ctx();
    let mut lens_state = crate::spatial_lens::SpatialLensState::default();
    lens_state.visible = true;
    lens_state.gizmo_mode = GizmoMode::Scale;
    let initial_space = lens_state.gizmo_space;
    let initial_snap = lens_state.gizmo_snap;
    let mut tools = ToolEquipState::new();
    let mut toast = HudToastState::default();
    let scene = SceneStore::new();
    let t0 = Instant::now();

    let dispatch_key =
        |code: KeyCode,
         now: Instant,
         tools: &mut ToolEquipState,
         toast: &mut HudToastState,
         lens_state: &mut crate::spatial_lens::SpatialLensState| {
            if let Some(action) = resolve_desktop_tool_hotkey(code, tool_ctx) {
                match action {
                    DesktopToolHotkeyAction::Unequip => {
                        let _ = apply_unequip_common_tool(tools, toast, now);
                    }
                    DesktopToolHotkeyAction::Equip(kind) => {
                        let _ = apply_equip_common_tool(tools, toast, kind, &scene, false, now);
                    }
                }
            }
            if let Some(action) = resolve_desktop_gizmo_shortcut(code, gizmo_ctx) {
                apply_desktop_gizmo_shortcut(lens_state, action);
            }
        };

    // Pressing Digit2 with Lens visible equips DevTool and leaves gizmo_mode untouched.
    dispatch_key(KeyCode::Digit2, t0, &mut tools, &mut toast, &mut lens_state);
    assert!(tools.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(lens_state.gizmo_mode, GizmoMode::Scale);

    // Pressing Digit1 with Lens visible unequips DevTool and leaves gizmo_mode untouched.
    dispatch_key(
        KeyCode::Digit1,
        t0 + Duration::from_millis(100),
        &mut tools,
        &mut toast,
        &mut lens_state,
    );
    assert_eq!(tools.equipped_kind(), None);
    assert_eq!(lens_state.gizmo_mode, GizmoMode::Scale);

    // Pressing Digit3 with Lens visible equips FluxTool and leaves gizmo_mode untouched.
    dispatch_key(
        KeyCode::Digit3,
        t0 + Duration::from_millis(200),
        &mut tools,
        &mut toast,
        &mut lens_state,
    );
    assert!(tools.is_equipped_kind(CommonToolKind::FluxTool));
    assert_eq!(lens_state.gizmo_mode, GizmoMode::Scale);

    // Pressing unassigned Digit4 or legacy KeyU leaves both tools and gizmo_mode untouched.
    dispatch_key(
        KeyCode::Digit4,
        t0 + Duration::from_millis(225),
        &mut tools,
        &mut toast,
        &mut lens_state,
    );
    dispatch_key(
        KeyCode::KeyU,
        t0 + Duration::from_millis(250),
        &mut tools,
        &mut toast,
        &mut lens_state,
    );
    assert!(tools.is_equipped_kind(CommonToolKind::FluxTool));
    assert_eq!(lens_state.gizmo_mode, GizmoMode::Scale);

    // X (World/Local) and G (Snap) remain active without changing gizmo_mode.
    dispatch_key(
        KeyCode::KeyX,
        t0 + Duration::from_millis(300),
        &mut tools,
        &mut toast,
        &mut lens_state,
    );
    assert_ne!(lens_state.gizmo_space, initial_space);
    assert_eq!(lens_state.gizmo_mode, GizmoMode::Scale);

    dispatch_key(
        KeyCode::KeyG,
        t0 + Duration::from_millis(400),
        &mut tools,
        &mut toast,
        &mut lens_state,
    );
    assert_ne!(lens_state.gizmo_snap, initial_snap);
    assert_eq!(lens_state.gizmo_mode, GizmoMode::Scale);
}

#[test]
fn repeated_digit2_stays_equipped_without_toast_and_repeated_digit1_is_silent_noop() {
    let mut tools = ToolEquipState::new();
    let mut toast = HudToastState::default();
    let scene = SceneStore::new();
    let t0 = Instant::now();

    // Repeated Digit1 while unequipped: silent no-op, no toast.
    assert_eq!(apply_unequip_common_tool(&mut tools, &mut toast, t0), None);
    assert_eq!(toast.active_at(t0), None);

    // First Digit2: equips DevTool and shows equipped toast.
    let t1 = t0 + Duration::from_millis(50);
    assert_eq!(
        apply_equip_common_tool(
            &mut tools,
            &mut toast,
            CommonToolKind::DevTool,
            &scene,
            true,
            t1,
        ),
        ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::DevTool)
    );
    assert_eq!(
        toast.active_at(t1),
        Some((HudToastKind::Hint, DEV_TOOL_EQUIPPED_MSG))
    );
    // Select a tip target to verify repeated Digit2 preserves tool state.
    let _ = tools.select_tip_hit(Some(42));

    // Clear toast, then press Digit2 again: remains equipped, keeps selection, no new toast or spawn.
    toast.clear();
    let t2 = t1 + Duration::from_millis(50);
    assert_eq!(
        apply_equip_common_tool(
            &mut tools,
            &mut toast,
            CommonToolKind::DevTool,
            &scene,
            true,
            t2,
        ),
        ToolEquipOutcome::AlreadyEquipped(CommonToolKind::DevTool)
    );
    assert!(tools.is_equipped_kind(CommonToolKind::DevTool));
    assert_eq!(tools.inspector_target(), Some(42));
    assert_eq!(toast.active_at(t2), None);

    // Press Digit1 while equipped: unequips, clears selection, shows unequipped toast.
    let t3 = t2 + Duration::from_millis(50);
    assert_eq!(
        apply_unequip_common_tool(&mut tools, &mut toast, t3),
        Some(CommonToolKind::DevTool)
    );
    assert_eq!(tools.equipped_kind(), None);
    assert_eq!(tools.inspector_target(), None);
    assert_eq!(
        toast.active_at(t3),
        Some((HudToastKind::Hint, DEV_TOOL_UNEQUIPPED_MSG))
    );

    // Clear toast, then press Digit1 again while unequipped: no toast, no side effects.
    toast.clear();
    let t4 = t3 + Duration::from_millis(50);
    assert_eq!(apply_unequip_common_tool(&mut tools, &mut toast, t4), None);
    assert_eq!(toast.active_at(t4), None);

    // Digit3 equips FluxTool, re-pressing Digit3 is idempotent, and Digit1 unequips cleanly.
    let t5 = t4 + Duration::from_millis(50);
    assert_eq!(
        apply_equip_common_tool(
            &mut tools,
            &mut toast,
            CommonToolKind::FluxTool,
            &scene,
            true,
            t5,
        ),
        ToolEquipOutcome::EquippedNeedsSpawn(CommonToolKind::FluxTool)
    );
    assert!(tools.is_equipped_kind(CommonToolKind::FluxTool));
    assert!(tools.set_flux_packing_root(Some(77)));

    toast.clear();
    let t6 = t5 + Duration::from_millis(50);
    assert_eq!(
        apply_equip_common_tool(
            &mut tools,
            &mut toast,
            CommonToolKind::FluxTool,
            &scene,
            true,
            t6,
        ),
        ToolEquipOutcome::AlreadyEquipped(CommonToolKind::FluxTool)
    );
    assert_eq!(tools.flux_packing_root(), Some(77));
    assert_eq!(toast.active_at(t6), None);

    let t7 = t6 + Duration::from_millis(50);
    assert_eq!(
        apply_unequip_common_tool(&mut tools, &mut toast, t7),
        Some(CommonToolKind::FluxTool)
    );
    assert_eq!(tools.equipped_kind(), None);
    assert_eq!(tools.flux_packing_root(), None);
}
