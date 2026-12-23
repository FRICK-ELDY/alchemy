//! Unit tests for `gateway_scene` crystal touch, input arbitration, resize alignment, keyboard
//! parity, and latency measurement (s-982).

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use glam::Vec3;

use crate::scene::SharedState;
use crate::system_ui::{welcome_layout_rects, SystemUi, UiAction};

use super::hit_test::{hit_test_crystal, project_garden_world_to_screen};
use super::interaction::GardenInteractionState;
use super::scene::{
    build_garden_objects_for_state, crystal_object_for_state, garden_focus_ndc_offset, GardenRole,
};
use super::state::{
    GardenInputGate, GardenInteractiveRegion, GardenKey, GardenKeyOutcome, GardenPointerOutcome,
    GardenTouchPhase, GardenVisualState,
};

fn welcome_gate() -> GardenInputGate {
    GardenInputGate {
        garden_visible: true,
        renderer_ready: true,
        owns_input: true,
        dash_open: true,
        welcome_active: true,
        modal_active: false,
        text_input_active: false,
        warning_active: false,
        context_radial_open: false,
        look_captured: false,
    }
}

fn welcome_region(w: f32, h: f32) -> GardenInteractiveRegion {
    let g = welcome_layout_rects(w, h).garden;
    let rect = [g.x, g.y, g.w, g.h];
    let focus_ndc_offset = garden_focus_ndc_offset(w, h, Some(rect));
    GardenInteractiveRegion {
        canvas_w: w,
        canvas_h: h,
        rect,
        camera: super::locomotion::GardenCameraSpec::Overview { focus_ndc_offset },
    }
}

fn crystal_screen_center(region: GardenInteractiveRegion, visual: GardenVisualState) -> [f32; 2] {
    let crystal = crystal_object_for_state(visual);
    match project_garden_world_to_screen(region, Vec3::from_array(crystal.position)) {
        Some(pos) => pos,
        None => panic!("crystal must project in front of camera for region {region:?}"),
    }
}

#[test]
fn offline_crystal_hover_click_spawns_first_scaffold_and_resets_without_shared_side_effects() {
    let shared = SharedState::new_for_test();
    let gate = welcome_gate();
    let region = welcome_region(1280.0, 720.0);
    let mut state = GardenInteractionState::default();
    let t0 = Instant::now();

    let idle_objects = build_garden_objects_for_state(state.visual_state());
    assert!(
        !idle_objects
            .iter()
            .any(|o| o.role == GardenRole::FirstScaffold),
        "first scaffold must not exist before crystal touch"
    );

    // 1. Hover crystal inside dedicated Welcome garden region -> visual changes.
    let center = crystal_screen_center(region, state.visual_state());
    let hover_changed = state.on_pointer_move(gate, Some(region), center, false, t0);
    assert!(hover_changed);
    assert!(state.is_hovered());
    let idle_crystal = crystal_object_for_state(GardenVisualState::default());
    let hover_crystal = crystal_object_for_state(state.visual_state());
    assert_ne!(
        idle_crystal.emissive, hover_crystal.emissive,
        "hovering crystal must produce a visible emissive change"
    );
    assert!(
        hover_crystal.scale[0] > idle_crystal.scale[0],
        "hovering crystal must visibly highlight scale"
    );

    // 2. Click crystal -> spawns first scaffold offline with zero shared/network side effects.
    let press_outcome = state.on_pointer_button(
        gate,
        Some(region),
        center,
        true,
        false,
        t0 + Duration::from_millis(10),
    );
    assert_eq!(
        press_outcome,
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(state.phase(), GardenTouchPhase::FirstScaffoldSpawned);
    let spawned_objects = build_garden_objects_for_state(state.visual_state());
    assert!(
        spawned_objects
            .iter()
            .any(|o| o.role == GardenRole::FirstScaffold),
        "clicking crystal must spawn the first scaffold"
    );

    // Release clears pressed state while preserving the spawned scaffold.
    let release_outcome = state.on_pointer_button(
        gate,
        Some(region),
        center,
        false,
        false,
        t0 + Duration::from_millis(20),
    );
    assert_eq!(
        release_outcome,
        GardenPointerOutcome::Consumed {
            phase_changed: false
        }
    );
    assert!(!state.is_pressed());
    assert_eq!(state.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    // 3. Click crystal again -> resets back to Idle (reversible undo).
    let center2 = crystal_screen_center(region, state.visual_state());
    let reset_outcome = state.on_pointer_button(
        gate,
        Some(region),
        center2,
        true,
        false,
        t0 + Duration::from_millis(40),
    );
    assert_eq!(
        reset_outcome,
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(state.phase(), GardenTouchPhase::Idle);
    let reset_objects = build_garden_objects_for_state(state.visual_state());
    assert!(
        !reset_objects
            .iter()
            .any(|o| o.role == GardenRole::FirstScaffold),
        "resetting must remove the first scaffold"
    );

    // Zero shared SceneStore entities, zero host spawns, zero Zenoh/Intent, not joined.
    assert_eq!(shared.scene_store.load().entity_ids().len(), 0);
    assert!(!shared.host_supervisor.is_running());
    let not_joined = shared.auth.lock().map(|g| !g.is_joined()).unwrap_or(false);
    assert!(not_joined);
    let wire_cap_none = shared.wire_cap.lock().map(|g| g.is_none()).unwrap_or(false);
    assert!(wire_cap_none);
}

#[test]
fn crystal_click_does_not_trigger_welcome_connect_or_whole_screen_transparent_hit() {
    let mut ui = SystemUi::new();
    ui.set_canvas_size(1280, 720);
    ui.state.open = true;
    ui.rebuild();
    assert!(ui.state.step1_shows_welcome());

    let region = welcome_region(1280.0, 720.0);
    let gate = welcome_gate();
    let mut garden = GardenInteractionState::default();
    let now = Instant::now();

    // Clicking crystal does not hit any Dash button (no connect action).
    let [cx, cy] = crystal_screen_center(region, garden.visual_state());
    assert!(
        ui.hit_test_with_rect(cx, cy).is_none(),
        "crystal position must not overlap any Dash widget"
    );
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), [cx, cy], true, false, now),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(ui.on_click(cx, cy), UiAction::None);

    // Empty corner inside the garden rect must NOT trigger crystal (not a full-screen click target).
    let [rx, ry, rw, rh] = region.rect;
    for pos in [
        [rx + 4.0, ry + 4.0],
        [rx + rw - 4.0, ry + rh - 4.0],
        [rx + 4.0, ry + rh - 4.0],
    ] {
        assert_eq!(
            garden.on_pointer_button(gate, Some(region), pos, true, false, now),
            GardenPointerOutcome::Ignored,
            "empty garden corner {pos:?} must not activate crystal"
        );
    }

    // Coordinates inside Welcome card must never hit crystal even if dash_hit were false.
    let card = welcome_layout_rects(1280.0, 720.0).card;
    assert!(!hit_test_crystal(
        region,
        garden.visual_state(),
        card.x + card.w * 0.5,
        card.y + card.h * 0.5
    ));

    // When Dash is closed (pre-room), clicking crystal returns Consumed (preventing look-capture),
    // while clicking empty background returns Ignored.
    let closed_gate = GardenInputGate {
        dash_open: false,
        welcome_active: false,
        ..gate
    };
    let full_region = GardenInteractiveRegion {
        canvas_w: 1280.0,
        canvas_h: 720.0,
        rect: [0.0, 0.0, 1280.0, 720.0],
        camera: super::locomotion::GardenCameraSpec::Overview {
            focus_ndc_offset: [0.0, 0.0],
        },
    };
    let fcenter = crystal_screen_center(full_region, garden.visual_state());
    assert_eq!(
        garden.on_pointer_button(closed_gate, Some(full_region), fcenter, true, false, now),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(
        garden.on_pointer_button(
            closed_gate,
            Some(full_region),
            [12.0, 12.0],
            true,
            false,
            now
        ),
        GardenPointerOutcome::Ignored
    );
}

#[test]
fn resize_across_narrow_and_wide_viewports_keeps_crystal_projection_and_hit_aligned() {
    let gate = welcome_gate();
    let mut garden = GardenInteractionState::default();
    let now = Instant::now();

    for (w, h) in [
        (480.0_f32, 800.0_f32),
        (639.0, 720.0),
        (640.0, 480.0),
        (960.0, 540.0),
        (1280.0, 720.0),
        (1920.0, 1080.0),
        (3440.0, 1440.0),
    ] {
        // Simulate resize transient clear while preserving phase.
        garden.clear_transient();
        let region = welcome_region(w, h);
        let visual = garden.visual_state();
        let [cx, cy] = crystal_screen_center(region, visual);

        assert!(
            hit_test_crystal(region, visual, cx, cy),
            "projected crystal center ({cx:.1}, {cy:.1}) must hit at {w}x{h}"
        );

        let before = garden.phase();
        let outcome = garden.on_pointer_button(gate, Some(region), [cx, cy], true, false, now);
        assert_eq!(
            outcome,
            GardenPointerOutcome::Consumed {
                phase_changed: true
            },
            "crystal click must succeed after resize to {w}x{h}"
        );
        assert_ne!(garden.phase(), before);

        // Card area remains excluded after every resize.
        let card = welcome_layout_rects(w, h).card;
        assert!(
            !hit_test_crystal(
                region,
                garden.visual_state(),
                card.x + card.w * 0.5,
                card.y + card.h * 0.5
            ),
            "Welcome card must stay excluded from crystal hit at {w}x{h}"
        );
    }
}

#[test]
fn keyboard_focus_activate_and_reset_achieve_same_result_without_hijacking_unfocused_enter() {
    let gate = welcome_gate();
    let mut garden = GardenInteractionState::default();
    let now = Instant::now();

    // Unfocused Enter/Space/Reset must pass through so Welcome Enter still invokes primary CTA.
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, now),
        GardenKeyOutcome::Ignored
    );
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Reset, now),
        GardenKeyOutcome::Ignored
    );

    // Tab focuses crystal.
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::FocusToggle, now),
        GardenKeyOutcome::Consumed {
            phase_changed: false
        }
    );
    assert!(garden.is_keyboard_focused());

    // Enter/Space activates -> spawns first scaffold.
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, now),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    // Explicit Reset (R / Backspace) returns to Idle.
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Reset, now),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // Activate again -> spawns first scaffold; Activate once more -> places on pedestal to build bridge;
    // Activate a third time -> resets back to Idle.
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, now),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, now),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(
        garden.phase(),
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 1 }
    );
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, now),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // Tab again unfocuses crystal so Welcome Enter returns to primary CTA.
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::FocusToggle, now),
        GardenKeyOutcome::Consumed {
            phase_changed: false
        }
    );
    assert!(!garden.is_keyboard_focused());
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, now),
        GardenKeyOutcome::Ignored
    );
}

#[test]
fn modals_text_inputs_warnings_and_non_welcome_menus_win_over_garden_input() {
    let gate = welcome_gate();
    let region = welcome_region(1280.0, 720.0);
    let now = Instant::now();

    let blocking_gates = [
        (
            "modal_active",
            GardenInputGate {
                modal_active: true,
                ..gate
            },
        ),
        (
            "text_input_active",
            GardenInputGate {
                text_input_active: true,
                ..gate
            },
        ),
        (
            "warning_active",
            GardenInputGate {
                warning_active: true,
                ..gate
            },
        ),
        (
            "non_welcome_dash_page",
            GardenInputGate {
                dash_open: true,
                welcome_active: false,
                ..gate
            },
        ),
        (
            "renderer_fallback",
            GardenInputGate {
                renderer_ready: false,
                ..gate
            },
        ),
        (
            "garden_hidden_in_room",
            GardenInputGate {
                garden_visible: false,
                ..gate
            },
        ),
        (
            "context_radial_open",
            GardenInputGate {
                context_radial_open: true,
                ..gate
            },
        ),
        (
            "look_captured",
            GardenInputGate {
                look_captured: true,
                ..gate
            },
        ),
    ];

    for (label, g) in blocking_gates {
        assert!(
            !g.allows_interaction(),
            "gate `{label}` must block garden interaction"
        );
        let mut garden = GardenInteractionState::default();
        let center = crystal_screen_center(region, garden.visual_state());
        assert!(
            !garden.on_pointer_move(g, Some(region), center, false, now),
            "gate `{label}` hover"
        );
        assert_eq!(
            garden.on_pointer_button(g, Some(region), center, true, false, now),
            GardenPointerOutcome::Ignored,
            "gate `{label}` click"
        );
        assert_eq!(
            garden.on_keyboard_action(g, GardenKey::FocusToggle, now),
            GardenKeyOutcome::Ignored,
            "gate `{label}` keyboard"
        );
        assert_eq!(garden.phase(), GardenTouchPhase::Idle);
    }

    // Even when gate allows interaction, a Dash widget hit always wins and clears garden focus.
    let mut garden = GardenInteractionState::default();
    let _ = garden.on_keyboard_action(gate, GardenKey::FocusToggle, now);
    assert!(garden.is_keyboard_focused());
    let center = crystal_screen_center(region, garden.visual_state());
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), center, true, true, now),
        GardenPointerOutcome::Ignored
    );
    assert!(!garden.is_keyboard_focused());
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);
}
