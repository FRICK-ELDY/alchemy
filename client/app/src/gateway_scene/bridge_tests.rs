//! Unit tests for `gateway_scene` crystal-to-pedestal bridge completion (s-983):
//! - 3 input paths (drag, select-then-click pedestal, keyboard-only) + reversible reset
//! - Sequential bridge scaffold progression & far-island beacon illumination
//! - Reduced-motion immediate static completion

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use glam::Vec3;

use crate::system_ui::welcome_layout_rects;

use super::hit_test::project_garden_world_to_screen;
use super::interaction::{GardenInteractionState, BRIDGE_STEP_INTERVAL};
use super::scene::{
    build_garden_objects_for_state, crystal_object_for_state, garden_focus_ndc_offset,
    pedestal_object, GardenRole, CRYSTAL_IDLE_POS, CRYSTAL_PLACED_POS,
};
use super::state::{
    GardenInputGate, GardenInteractiveRegion, GardenKey, GardenKeyOutcome, GardenPointerOutcome,
    GardenTouchPhase, GardenVisualState, BRIDGE_SCAFFOLD_COUNT,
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

fn crystal_center(region: GardenInteractiveRegion, visual: GardenVisualState) -> [f32; 2] {
    let obj = crystal_object_for_state(visual);
    match project_garden_world_to_screen(region, Vec3::from_array(obj.position)) {
        Some(pos) => pos,
        None => panic!("crystal must project in front of camera for region {region:?}"),
    }
}

fn pedestal_center(region: GardenInteractiveRegion) -> [f32; 2] {
    let obj = pedestal_object();
    match project_garden_world_to_screen(region, Vec3::from_array(obj.position)) {
        Some(pos) => pos,
        None => panic!("pedestal must project in front of camera for region {region:?}"),
    }
}

fn scaffold_count(visual: GardenVisualState) -> usize {
    build_garden_objects_for_state(visual)
        .iter()
        .filter(|o| {
            matches!(
                o.role,
                GardenRole::FirstScaffold | GardenRole::BridgeScaffold
            )
        })
        .count()
        / 2
}

fn far_beacon_emissive_sum(visual: GardenVisualState) -> f32 {
    let objs = build_garden_objects_for_state(visual);
    match objs.iter().find(|o| o.role == GardenRole::FarBeacon) {
        Some(b) => b.emissive[0] + b.emissive[1] + b.emissive[2],
        None => panic!("FarBeacon missing from garden scene"),
    }
}

#[test]
fn drag_crystal_to_pedestal_builds_bridge_sequentially_lights_far_beacon_and_resets() {
    let gate = welcome_gate();
    let region = welcome_region(1280.0, 720.0);
    let mut garden = GardenInteractionState::default();
    let t0 = Instant::now();

    let idle_beacon = far_beacon_emissive_sum(garden.visual_state());
    let start = crystal_center(region, garden.visual_state());
    let target = pedestal_center(region);

    // 1. Press crystal -> begins drag.
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), start, true, false, t0),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert!(garden.is_dragging());
    let key_before_drag = garden.visual_state().cache_key();

    // 2. Drag toward pedestal -> updates drag world position, cache key, and pedestal hover.
    let mid = [(start[0] + target[0]) * 0.5, (start[1] + target[1]) * 0.5];
    assert!(garden.on_pointer_move(
        gate,
        Some(region),
        mid,
        false,
        t0 + Duration::from_millis(16)
    ));
    assert_ne!(garden.visual_state().cache_key(), key_before_drag);

    assert!(garden.on_pointer_move(
        gate,
        Some(region),
        target,
        false,
        t0 + Duration::from_millis(32)
    ));
    assert!(garden.is_pedestal_hovered());

    // 3. Release over pedestal -> releases drag and starts sequential bridge building.
    let drop_at = t0 + Duration::from_millis(48);
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), target, false, false, drop_at),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert!(!garden.is_dragging());
    assert_eq!(
        garden.phase(),
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 1 }
    );
    assert_eq!(scaffold_count(garden.visual_state()), 1);
    assert_eq!(
        crystal_object_for_state(garden.visual_state()).position,
        CRYSTAL_PLACED_POS
    );

    // 4. Advance time step by step: scaffolds appear sequentially 1 -> 2 -> 3 -> 4 -> Complete.
    for expected in 2..=BRIDGE_SCAFFOLD_COUNT {
        let step_at = drop_at + BRIDGE_STEP_INTERVAL * u32::from(expected - 1);
        assert!(garden.tick(step_at));
        assert_eq!(
            garden.phase(),
            GardenTouchPhase::BridgeBuilding {
                built_scaffolds: expected
            }
        );
        assert_eq!(scaffold_count(garden.visual_state()), usize::from(expected));
    }

    let complete_at = drop_at + BRIDGE_STEP_INTERVAL * u32::from(BRIDGE_SCAFFOLD_COUNT);
    assert!(garden.tick(complete_at));
    assert_eq!(garden.phase(), GardenTouchPhase::BridgeComplete);
    assert_eq!(
        scaffold_count(garden.visual_state()),
        usize::from(BRIDGE_SCAFFOLD_COUNT)
    );
    assert!(
        far_beacon_emissive_sum(garden.visual_state()) > idle_beacon * 4.0,
        "far beacon must light up brightly on completion"
    );
    assert!(
        build_garden_objects_for_state(garden.visual_state())
            .iter()
            .any(|o| o.role == GardenRole::FarBeaconHalo),
        "completion halo must appear on far island"
    );

    // 5. Clicking placed crystal resets cleanly back to Idle.
    let placed_center = crystal_center(region, garden.visual_state());
    assert_eq!(
        garden.on_pointer_button(
            gate,
            Some(region),
            placed_center,
            true,
            false,
            complete_at + Duration::from_millis(50)
        ),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);
    assert!(!garden.is_dragging());
    assert_eq!(scaffold_count(garden.visual_state()), 0);
    assert_eq!(
        crystal_object_for_state(garden.visual_state()).position[0],
        CRYSTAL_IDLE_POS[0]
    );
}

#[test]
fn select_crystal_then_click_pedestal_completes_bridge_and_resets() {
    let gate = welcome_gate();
    let region = welcome_region(1280.0, 720.0);
    let mut garden = GardenInteractionState::default();
    let t0 = Instant::now();

    let c_pos = crystal_center(region, garden.visual_state());
    let p_pos = pedestal_center(region);

    // Clicking pedestal while Idle does nothing (crystal not selected yet).
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), p_pos, true, false, t0),
        GardenPointerOutcome::Ignored
    );
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    // 1. Click crystal (press + release without drag) -> selects crystal & spawns first scaffold.
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), c_pos, true, false, t0),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(
        garden.on_pointer_button(
            gate,
            Some(region),
            c_pos,
            false,
            false,
            t0 + Duration::from_millis(20)
        ),
        GardenPointerOutcome::Consumed {
            phase_changed: false
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);
    assert!(!garden.is_dragging());

    // 2. Hover & click pedestal -> places crystal and starts bridge construction.
    assert!(garden.on_pointer_move(
        gate,
        Some(region),
        p_pos,
        false,
        t0 + Duration::from_millis(40)
    ));
    assert!(garden.is_pedestal_hovered());

    let place_at = t0 + Duration::from_millis(60);
    assert_eq!(
        garden.on_pointer_button(gate, Some(region), p_pos, true, false, place_at),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(
        garden.phase(),
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 1 }
    );
    assert_eq!(
        garden.on_pointer_button(
            gate,
            Some(region),
            p_pos,
            false,
            false,
            place_at + Duration::from_millis(16)
        ),
        GardenPointerOutcome::Consumed {
            phase_changed: false
        }
    );

    // 3. Complete via tick, then reset via keyboard Reset (R / Backspace).
    let done_at = place_at + BRIDGE_STEP_INTERVAL * u32::from(BRIDGE_SCAFFOLD_COUNT);
    assert!(garden.tick(done_at));
    assert_eq!(garden.phase(), GardenTouchPhase::BridgeComplete);

    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Reset, done_at + Duration::from_millis(10)),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);
    assert_eq!(scaffold_count(garden.visual_state()), 0);
}

#[test]
fn keyboard_only_completes_bridge_and_resets_without_blocking_primary_cta() {
    let gate = welcome_gate();
    let mut garden = GardenInteractionState::default();
    let t0 = Instant::now();

    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::FocusToggle, t0),
        GardenKeyOutcome::Consumed {
            phase_changed: false
        }
    );
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, t0),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    let place_at = t0 + Duration::from_millis(20);
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, place_at),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(
        garden.phase(),
        GardenTouchPhase::BridgeBuilding { built_scaffolds: 1 }
    );
    let done_at = place_at + BRIDGE_STEP_INTERVAL * u32::from(BRIDGE_SCAFFOLD_COUNT);
    assert!(garden.tick(done_at));
    assert_eq!(garden.phase(), GardenTouchPhase::BridgeComplete);

    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, done_at),
        GardenKeyOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::Idle);

    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::FocusToggle, done_at),
        GardenKeyOutcome::Consumed {
            phase_changed: false
        }
    );
    assert_eq!(
        garden.on_keyboard_action(gate, GardenKey::Activate, done_at),
        GardenKeyOutcome::Ignored
    );
}

#[test]
fn reduced_motion_completes_bridge_immediately_with_clear_static_visuals() {
    let gate = welcome_gate();
    let mut garden = GardenInteractionState::default();
    let t0 = Instant::now();
    garden.set_reduced_motion(true, t0);

    let idle_beacon = far_beacon_emissive_sum(garden.visual_state());
    let _ = garden.on_keyboard_action(gate, GardenKey::FocusToggle, t0);
    let _ = garden.on_keyboard_action(gate, GardenKey::Activate, t0);
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    let _ = garden.on_keyboard_action(gate, GardenKey::Activate, t0);
    assert_eq!(garden.phase(), GardenTouchPhase::BridgeComplete);
    assert_eq!(
        scaffold_count(garden.visual_state()),
        usize::from(BRIDGE_SCAFFOLD_COUNT)
    );
    assert!(far_beacon_emissive_sum(garden.visual_state()) > idle_beacon * 4.0);
    assert!(build_garden_objects_for_state(garden.visual_state())
        .iter()
        .any(|o| o.role == GardenRole::FarBeaconHalo));

    let mut mid = GardenInteractionState::default();
    let _ = mid.on_keyboard_action(gate, GardenKey::FocusToggle, t0);
    let _ = mid.on_keyboard_action(gate, GardenKey::Activate, t0);
    let _ = mid.on_keyboard_action(gate, GardenKey::Activate, t0);
    assert!(matches!(
        mid.phase(),
        GardenTouchPhase::BridgeBuilding { .. }
    ));
    mid.set_reduced_motion(true, t0 + Duration::from_millis(10));
    assert_eq!(mid.phase(), GardenTouchPhase::BridgeComplete);
}
