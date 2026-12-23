//! Unit tests for client-local garden locomotion, walkable bounds, camera tracking, and
//! shared-world isolation (`gateway_scene/locomotion.rs`, s-1027).

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use glam::Vec3;

use crate::scene::SharedState;
use crate::system_ui::welcome_layout_rects;

use super::camera::{garden_focus_ndc_offset, garden_view_proj_for_camera, GardenCameraSpec};
use super::handoff::{GardenHandoffController, GardenHandoffEvent, GardenLifecyclePhase};
use super::hit_test::{hit_test_crystal, hit_test_pedestal, project_garden_world_to_screen};
use super::interaction::GardenInteractionState;
use super::locomotion::{
    is_walkable_in_garden, GardenLocomotionState, GardenMoveKeys, GARDEN_EYE_HEIGHT,
    GARDEN_HALF_SPEED_MUL, GARDEN_MAX_STEP_DT_SECS, GARDEN_SPAWN_PITCH, GARDEN_SPAWN_XZ,
    GARDEN_SPAWN_YAW, GARDEN_SPRINT_MUL, GARDEN_WALK_SPEED,
};
use super::scene::{crystal_object_for_state, pedestal_object};
use super::state::{
    GardenInputGate, GardenInteractiveRegion, GardenPointerOutcome, GardenTouchPhase,
    BRIDGE_SCAFFOLD_COUNT,
};

const LOOK_SENS: f32 = 0.0025;
const PITCH_LIMIT: f32 = 1.54;

fn keys_w() -> GardenMoveKeys {
    GardenMoveKeys {
        forward: true,
        ..GardenMoveKeys::default()
    }
}

fn keys_d() -> GardenMoveKeys {
    GardenMoveKeys {
        right: true,
        ..GardenMoveKeys::default()
    }
}

#[test]
fn spawn_is_walkable_and_camera_matrices_stay_finite_for_all_modes_and_bad_inputs() {
    let loco = GardenLocomotionState::new();
    let eye = loco.eye_position();
    assert_eq!([eye[0], eye[2]], GARDEN_SPAWN_XZ);
    assert!(is_walkable_in_garden(eye[0], eye[2], 0));
    assert!((loco.yaw() - GARDEN_SPAWN_YAW).abs() < 1e-6);
    assert!((loco.pitch() - GARDEN_SPAWN_PITCH).abs() < 1e-6);

    for camera in [
        loco.camera_spec(),
        GardenCameraSpec::Overview {
            focus_ndc_offset: [0.25, -0.1],
        },
        GardenCameraSpec::FirstPerson {
            eye: [f32::NAN, f32::INFINITY, 0.0],
            yaw: f32::NAN,
            pitch: f32::INFINITY,
        },
    ] {
        let (view, proj, vp) = garden_view_proj_for_camera(16.0 / 9.0, camera);
        assert!(view.is_finite());
        assert!(proj.is_finite());
        assert!(vp.is_finite());
    }
}

#[test]
fn wasd_speed_sprint_half_speed_and_diagonal_normalization_match_desktop_rules() {
    let dt = 0.05_f32;

    let mut normal = GardenLocomotionState::new();
    assert!(normal.step_dt(dt, keys_w(), false, 0));
    let dz_normal = GARDEN_SPAWN_XZ[1] - normal.eye_position()[2];
    assert!(
        (dz_normal - GARDEN_WALK_SPEED * dt).abs() < 1e-4,
        "expected {}, got {dz_normal}",
        GARDEN_WALK_SPEED * dt
    );

    let mut sprint = GardenLocomotionState::new();
    assert!(sprint.step_dt(dt, keys_w(), true, 0));
    let dz_sprint = GARDEN_SPAWN_XZ[1] - sprint.eye_position()[2];
    assert!(
        (dz_sprint - GARDEN_WALK_SPEED * GARDEN_SPRINT_MUL * dt).abs() < 1e-4,
        "sprint must multiply speed by {GARDEN_SPRINT_MUL}, got {dz_sprint}"
    );

    let mut half = GardenLocomotionState::new();
    assert!(half.toggle_half_speed());
    assert!(half.half_speed());
    assert!(half.step_dt(dt, keys_w(), false, 0));
    let dz_half = GARDEN_SPAWN_XZ[1] - half.eye_position()[2];
    assert!(
        (dz_half - GARDEN_WALK_SPEED * GARDEN_HALF_SPEED_MUL * dt).abs() < 1e-4,
        "half-speed must multiply speed by {GARDEN_HALF_SPEED_MUL}, got {dz_half}"
    );

    let mut both = GardenLocomotionState::new();
    let _ = both.toggle_half_speed();
    assert!(both.step_dt(dt, keys_w(), true, 0));
    let dz_both = GARDEN_SPAWN_XZ[1] - both.eye_position()[2];
    assert!(
        (dz_both - dz_normal).abs() < 1e-4,
        "sprint + half-speed must cancel out to base speed"
    );

    // Diagonal W+D must be normalized to the same distance as cardinal W.
    let mut diag = GardenLocomotionState::new();
    assert!(diag.step_dt(
        dt,
        GardenMoveKeys {
            forward: true,
            right: true,
            ..GardenMoveKeys::default()
        },
        false,
        0,
    ));
    let dx = diag.eye_position()[0] - GARDEN_SPAWN_XZ[0];
    let dz = diag.eye_position()[2] - GARDEN_SPAWN_XZ[1];
    let dist = (dx * dx + dz * dz).sqrt();
    assert!(
        (dist - GARDEN_WALK_SPEED * dt).abs() < 1e-4,
        "diagonal step must stay normalized, got {dist}"
    );

    // Large wall-clock stalls clamp to GARDEN_MAX_STEP_DT_SECS.
    let mut stalled = GardenLocomotionState::new();
    let t0 = Instant::now();
    let _ = stalled.step(t0, keys_w(), false, 0);
    let _ = stalled.step(t0 + Duration::from_secs(5), keys_w(), false, 0);
    let dz_stalled = GARDEN_SPAWN_XZ[1] - stalled.eye_position()[2];
    assert!(
        (dz_stalled - GARDEN_WALK_SPEED * GARDEN_MAX_STEP_DT_SECS).abs() < 1e-4,
        "stalled dt must clamp to {GARDEN_MAX_STEP_DT_SECS}s, got {dz_stalled}"
    );
}

#[test]
fn mouse_look_applies_desktop_sign_pitch_clamp_and_ignores_non_finite() {
    let mut loco = GardenLocomotionState::new();
    let prev_yaw = loco.yaw();
    let prev_pitch = loco.pitch();

    loco.apply_mouse_delta(100.0, -50.0, LOOK_SENS, PITCH_LIMIT);
    assert!((loco.yaw() - (prev_yaw + 100.0 * LOOK_SENS)).abs() < 1e-5);
    assert!((loco.pitch() - (prev_pitch + 50.0 * LOOK_SENS)).abs() < 1e-5);

    // Extreme vertical deltas clamp cleanly to +-PITCH_LIMIT.
    loco.apply_mouse_delta(0.0, -100_000.0, LOOK_SENS, PITCH_LIMIT);
    assert!((loco.pitch() - PITCH_LIMIT).abs() < 1e-6);
    loco.apply_mouse_delta(0.0, 100_000.0, LOOK_SENS, PITCH_LIMIT);
    assert!((loco.pitch() + PITCH_LIMIT).abs() < 1e-6);

    // Non-finite deltas must not poison yaw/pitch.
    let stable_yaw = loco.yaw();
    let stable_pitch = loco.pitch();
    loco.apply_mouse_delta(f64::NAN, 10.0, LOOK_SENS, PITCH_LIMIT);
    loco.apply_mouse_delta(10.0, f64::INFINITY, LOOK_SENS, PITCH_LIMIT);
    assert_eq!(loco.yaw(), stable_yaw);
    assert_eq!(loco.pitch(), stable_pitch);
}

#[test]
fn walkable_bounds_match_bridge_progress_and_reset_safely_when_bridge_clears() {
    // Without bridge scaffolds, walking forward stops at the near-island edge and cannot reach far island.
    let mut loco = GardenLocomotionState::new();
    for _ in 0..80 {
        let _ = loco.step_dt(0.05, keys_w(), false, 0);
    }
    assert!(is_walkable_in_garden(
        loco.eye_position()[0],
        loco.eye_position()[2],
        0
    ));
    assert!(
        loco.eye_position()[2] > -1.4,
        "without bridge, camera must stay on near island; z={}",
        loco.eye_position()[2]
    );
    assert!(!is_walkable_in_garden(0.0, -5.2, 0));

    // With 1 scaffold, user can step onto the first scaffold but still cannot cross to the far island.
    for _ in 0..40 {
        let _ = loco.step_dt(0.05, keys_w(), false, 1);
    }
    assert!(loco.eye_position()[2] < -1.1);
    assert!(loco.eye_position()[2] > -1.6);
    assert!(!is_walkable_in_garden(0.0, -5.2, 3));

    // Once all scaffolds are complete, walking forward crosses the full bridge onto the far island.
    for _ in 0..120 {
        let _ = loco.step_dt(0.05, keys_w(), false, BRIDGE_SCAFFOLD_COUNT);
    }
    assert!(
        loco.eye_position()[2] < -5.0,
        "completed bridge must allow walking onto far island; z={}",
        loco.eye_position()[2]
    );
    assert!(is_walkable_in_garden(
        loco.eye_position()[0],
        loco.eye_position()[2],
        BRIDGE_SCAFFOLD_COUNT
    ));

    // Walking into the rotated far island's front-right corner (z > -4.25, x > BRIDGE_HALF_X)
    // must remain at far-island elevation without dipping to near-island height.
    for _ in 0..8 {
        let _ = loco.step_dt(
            0.05,
            GardenMoveKeys {
                back: true,
                ..GardenMoveKeys::default()
            },
            false,
            BRIDGE_SCAFFOLD_COUNT,
        );
    }
    for _ in 0..6 {
        let _ = loco.step_dt(0.05, keys_d(), false, BRIDGE_SCAFFOLD_COUNT);
    }
    for _ in 0..20 {
        let _ = loco.step_dt(
            0.05,
            GardenMoveKeys {
                back: true,
                ..GardenMoveKeys::default()
            },
            false,
            BRIDGE_SCAFFOLD_COUNT,
        );
    }
    assert!(loco.eye_position()[0] > 0.65);
    assert!(loco.eye_position()[2] > -4.25);
    assert!(
        (loco.eye_position()[1] - (-0.08 + GARDEN_EYE_HEIGHT)).abs() < 1e-4,
        "far-island front-right corner must keep far-island height, got pos={:?}",
        loco.eye_position()
    );

    // If the bridge is reset back to 0 while standing on the far island, next step returns safely to spawn.
    assert!(loco.step_dt(0.016, GardenMoveKeys::default(), false, 0));
    assert_eq!(
        [loco.eye_position()[0], loco.eye_position()[2]],
        GARDEN_SPAWN_XZ
    );
    assert!((loco.eye_position()[1] - (-0.26 + GARDEN_EYE_HEIGHT)).abs() < 1e-4);

    // Walking on the far-left / far-right corners of the near island outside the bridge corridor
    // must keep near-island eye elevation even while bridge scaffolds are visible.
    let mut flank = GardenLocomotionState::new();
    for _ in 0..20 {
        let _ = flank.step_dt(0.05, keys_d(), false, BRIDGE_SCAFFOLD_COUNT);
    }
    for _ in 0..30 {
        let _ = flank.step_dt(0.05, keys_w(), false, BRIDGE_SCAFFOLD_COUNT);
    }
    assert!(flank.eye_position()[0] > 0.7);
    assert!(flank.eye_position()[2] < -0.6);
    assert!(
        (flank.eye_position()[1] - (-0.26 + GARDEN_EYE_HEIGHT)).abs() < 1e-4,
        "near-island flank must stay at near-island height, got y={}",
        flank.eye_position()[1]
    );
}

#[test]
fn ray_picking_and_camera_cache_key_follow_moved_first_person_camera() {
    let mut loco = GardenLocomotionState::new();
    let initial_key = loco.camera_spec().cache_key();

    // Strafe right and turn slightly left so the crystal remains in view from a new vantage point.
    let _ = loco.step_dt(0.1, keys_d(), false, 0);
    loco.apply_mouse_delta(-120.0, 20.0, LOOK_SENS, PITCH_LIMIT);
    let moved_key = loco.camera_spec().cache_key();
    assert_ne!(initial_key, moved_key);
    assert_ne!(
        moved_key,
        GardenCameraSpec::Overview {
            focus_ndc_offset: [0.0, 0.0],
        }
        .cache_key()
    );

    let region = GardenInteractiveRegion {
        canvas_w: 1280.0,
        canvas_h: 720.0,
        rect: [0.0, 0.0, 1280.0, 720.0],
        camera: loco.camera_spec(),
    };
    let garden = GardenInteractionState::default();
    let crystal = crystal_object_for_state(garden.visual_state());
    let Some(crystal_screen) =
        project_garden_world_to_screen(region, Vec3::from_array(crystal.position))
    else {
        panic!("crystal must project in front of moved first-person camera");
    };
    assert!(
        hit_test_crystal(
            region,
            garden.visual_state(),
            crystal_screen[0],
            crystal_screen[1]
        ),
        "crystal ray pick must match moved first-person camera projection"
    );

    let ped = pedestal_object();
    let Some(ped_screen) = project_garden_world_to_screen(region, Vec3::from_array(ped.position))
    else {
        panic!("pedestal must project in front of moved first-person camera");
    };
    assert!(
        hit_test_pedestal(region, ped_screen[0], ped_screen[1]),
        "pedestal ray pick must match moved first-person camera projection"
    );
}

#[test]
fn welcome_overview_interaction_and_handoff_isolation_keep_shared_world_untouched() {
    let shared = SharedState::new_for_test();
    let mut controller = GardenHandoffController::new();
    let mut garden = GardenInteractionState::default();
    let mut loco = GardenLocomotionState::new();
    let t0 = Instant::now();

    // 1. Welcome overview crystal interaction still works identically.
    let g = welcome_layout_rects(1280.0, 720.0).garden;
    let rect = [g.x, g.y, g.w, g.h];
    let welcome_region = GardenInteractiveRegion {
        canvas_w: 1280.0,
        canvas_h: 720.0,
        rect,
        camera: GardenCameraSpec::Overview {
            focus_ndc_offset: garden_focus_ndc_offset(1280.0, 720.0, Some(rect)),
        },
    };
    let gate = GardenInputGate {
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
    };
    let crystal = crystal_object_for_state(garden.visual_state());
    let Some(c_pos) =
        project_garden_world_to_screen(welcome_region, Vec3::from_array(crystal.position))
    else {
        panic!("crystal must project inside welcome region");
    };
    assert_eq!(
        garden.on_pointer_button(gate, Some(welcome_region), c_pos, true, false, t0),
        GardenPointerOutcome::Consumed {
            phase_changed: true
        }
    );
    assert_eq!(garden.phase(), GardenTouchPhase::FirstScaffoldSpawned);

    // 2. Walk around locally in the garden, then enter a room and leave back to the garden.
    let _ = loco.step_dt(0.08, keys_w(), true, 1);
    loco.apply_mouse_delta(80.0, -30.0, LOOK_SENS, PITCH_LIMIT);
    let _ = loco.toggle_half_speed();
    assert_ne!(
        [loco.eye_position()[0], loco.eye_position()[2]],
        GARDEN_SPAWN_XZ
    );

    let enter_eff = controller.apply_event(GardenHandoffEvent::EnterStarted, &mut garden);
    assert_eq!(enter_eff.phase, GardenLifecyclePhase::Entering);
    assert!(enter_eff.release_gpu_transient);
    loco.reset();
    assert_eq!(
        [loco.eye_position()[0], loco.eye_position()[2]],
        GARDEN_SPAWN_XZ
    );
    assert!(!loco.half_speed());

    let _ = controller.apply_event(GardenHandoffEvent::RoomLive, &mut garden);
    let leave_eff = controller.apply_event(GardenHandoffEvent::RoomLeft, &mut garden);
    assert_eq!(leave_eff.phase, GardenLifecyclePhase::Active);
    assert!(leave_eff.release_gpu_transient);
    loco.reset();

    // 3. SharedState (SceneStore, CameraLook, MoveIntent, host, Zenoh) must remain completely clean.
    assert!(shared.scene_store.load().entity_ids().is_empty());
    assert!(!shared.host_supervisor.is_running());
    match shared.look.lock() {
        Ok(look) => {
            assert_eq!(look.yaw, 0.0);
            assert_eq!(look.pitch, 0.0);
        }
        Err(_) => panic!("shared look lock poisoned"),
    }
    match shared.intent.lock() {
        Ok(intent) => {
            assert_eq!(intent.move_x, 0.0);
            assert_eq!(intent.move_y, 0.0);
            assert_eq!(intent.move_z, 0.0);
        }
        Err(_) => panic!("shared intent lock poisoned"),
    }
    assert!(shared.wire_cap.lock().map(|g| g.is_none()).unwrap_or(false));
    assert!(shared
        .intent_session
        .lock()
        .map(|g| g.is_none())
        .unwrap_or(false));
}
