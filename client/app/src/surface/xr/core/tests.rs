use super::grab_scale::*;
use super::laser::*;
use super::ui_sync::*;
use super::*;

use super::super::input::{
    dash_hit_header, pose_to_ray, Ray, LASER_TIP_GAP, OPEN_AIR_LASER_LENGTH, QUAD_DISTANCE,
};
use super::super::loco::{intent_from_sticks, stage_move_to_world, STICK_DEADZONE};
use super::super::sample::XrInputSample;
use crate::context_radial::{self, ContextEvent, ContextItemId};
use crate::scene::{EntityPose, MoveIntent, SharedState};
use crate::spatial_lens::{
    canvas_uv_to_world_pos, FrameViewPair, GpuPanelHeader, HandLaserState, InteractionLaserConfig,
    LaserCursorKind, SpatialLensCommand,
};
use crate::system_ui::dash_panel::{context_board_world_matrix, QUAD_HEIGHT, QUAD_WIDTH};
use crate::system_ui::{InventoryPeerRequest, UiAction, WidgetId, WorldsPeerRequest};
use crate::virtual_keyboard::KeyboardEvent;
use crate::world_hit::{BoxHit, MAX_HIT_DISTANCE};
use alchemy_protocol::{input_buttons, DEFAULT_MOVE_SPEED};
use glam::Vec2;

fn core_for_logic_tests() -> XrFrameCore {
    // Minimal core without SharedState::new — fill via Default-like local shell.
    let mut ui = SystemUi::new();
    ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
    let mut context_radial = ContextRadialState::default();
    context_radial.canvas_w = UI_CANVAS_W as f32;
    context_radial.canvas_h = UI_CANVAS_H as f32;
    XrFrameCore {
        ui,
        dash_pack: DashPanelPack::default(),
        nameplate_cache: crate::nameplate::NameplateCache::default(),
        world_ui: crate::world_ui::UixEngine::new(),
        world_ui_hover: crate::world_ui::WorldUiHoverState::default(),
        world_ui_volatile: crate::world_ui::WorldUiVolatileState::new(),
        ui_upload_headers: Vec::new(),
        ui_upload_prims: Vec::new(),
        menu_was_down: false,
        select_was_down: false,
        context_was_down_l: false,
        context_was_down_r: false,
        context_radial,
        context_uix: crate::context_radial::ContextRadialUix::new(),
        context_sync: crate::context_radial::ContextRadialSyncTracker::new(),
        context_board: None,
        context_leave_miss: 0,
        context_pending_anchor: None,
        context_save_pending: false,
        context_save_correlation: None,
        context_save_corr_seq: 0,
        context_save_owner: None,
        context_save_started_at: None,
        held_grab: None,
        ref_grab_hand: None,
        dual_editor: crate::dual_editor::DualEditorInteraction::new(),
        dual_editor_trigger_was_down: [false; 2],
        grip_held: [false; 2],
        tools: crate::tools::PerHandToolEquipState::new(),
        tool_trigger_was_down: [false; 2],
        last_room_id: String::from("test-room"),
        was_room_save_live: false,
        view_yaw: 0.0,
        snap_armed: true,
        was_vr_active: true,
        laser: XrLaserHands::default(),
        logged_box_count: None,
        pending_resume_snap: false,
        lens: SpatialLensController::new(),
        lens_keyboard: VirtualKeyboardState::default(),
        lens_keyboard_view: AdaptedLayout::default(),
        lens_kb_primary_was_down: false,
        lens_kb_hit_active: false,
        last_grab_scale_scrub: None,
        user_scale_start_dist: None,
        user_scale_base: 1.0,
        exit_requested: false,
    }
}

#[test]
fn menu_edge_toggles_dash_open() {
    let mut core = core_for_logic_tests();
    assert!(!core.ui.state.open);
    core.apply_menu_edge(false);
    core.apply_menu_edge(true);
    assert!(core.ui.state.open);
    core.apply_menu_edge(false);
    core.apply_menu_edge(true);
    assert!(!core.ui.state.open);
}

fn sample_grab(entity_id: u32) -> HeldGrabState {
    sample_grab_for_hand(entity_id, HandSide::Right)
}

fn sample_grab_for_hand(entity_id: u32, hand: HandSide) -> HeldGrabState {
    HeldGrabState {
        entity_id,
        hand,
        distance: 2.0,
        local_anchor: Vec3::new(0.1, 0.0, 0.2),
        world_rot: Quat::IDENTITY,
        last_world_aim: Vec3::new(0.0, 1.0, -2.0),
        start_xyz: [0.0, 1.0, -2.0],
        start_scale: [1.0, 1.0, 1.0],
        current_scale: [1.0, 1.0, 1.0],
        bimanual_start_dist: None,
        bimanual_base_scale: [1.0, 1.0, 1.0],
        bimanual_latched: false,
    }
}

#[test]
fn xr_bimanual_grab_scale_active_requires_same_entity_and_both_grips() {
    assert!(!xr_bimanual_grab_scale_active(10, false, Some(10)));
    assert!(!xr_bimanual_grab_scale_active(10, true, None));
    assert!(!xr_bimanual_grab_scale_active(10, true, Some(11)));
    assert!(!xr_bimanual_grab_scale_active(0, true, Some(0)));
    assert!(xr_bimanual_grab_scale_active(10, true, Some(10)));
}

#[test]
fn xr_bimanual_latch_survives_brief_ray_miss_while_both_grips() {
    assert_eq!(
        xr_bimanual_latch_update(false, true, 10, Some(10)),
        (true, false)
    );
    assert_eq!(
        xr_bimanual_latch_update(true, true, 10, None),
        (true, false)
    );
    assert_eq!(
        xr_bimanual_latch_update(true, false, 10, None),
        (false, true)
    );
    assert_eq!(
        xr_bimanual_latch_update(false, true, 10, Some(11)),
        (false, true)
    );
}

#[test]
fn xr_user_scale_gate_requires_mode_empty_hands_both_grips() {
    assert!(!xr_user_scale_gate(false, false, true));
    assert!(!xr_user_scale_gate(true, true, true));
    assert!(!xr_user_scale_gate(true, false, false));
    assert!(xr_user_scale_gate(true, false, true));
}

#[test]
fn xr_user_scale_uniform_grows_shrinks_and_clamps() {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    assert!((xr_user_scale_uniform_from_hand_dist(1.0, 0.2, 0.4) - 2.0).abs() < 1e-5);
    assert!((xr_user_scale_uniform_from_hand_dist(2.0, 0.4, 0.2) - 1.0).abs() < 1e-5);
    assert!((xr_user_scale_uniform_from_hand_dist(50.0, 0.1, 10.0) - GIZMO_SCALE_MAX).abs() < 1e-5);
    assert!((xr_user_scale_uniform_from_hand_dist(0.05, 1.0, 0.01) - GIZMO_SCALE_MIN).abs() < 1e-5);
    assert!((xr_user_scale_uniform_from_hand_dist(1.0, 0.01, 0.5) - 1.0).abs() < 1e-5);
    assert!((xr_user_scale_uniform_from_hand_dist(1.0, 0.2, f32::NAN) - 1.0).abs() < 1e-5);
}

#[test]
fn xr_floor_model_user_scale_compresses_world_into_stage() {
    let root = Vec3::new(2.0, 0.0, -4.0);
    let unscaled = xr_floor_model_from_user_root(root, 0.0, 1.0);
    let scaled = xr_floor_model_from_user_root(root, 0.0, 2.0);
    let world_pt = root + Vec3::new(0.0, 0.0, -2.0);
    let stage_1 = unscaled.transform_point3(world_pt);
    let stage_2 = scaled.transform_point3(world_pt);
    assert!((stage_1 - Vec3::new(0.0, 0.0, -2.0)).length() < 1e-4);
    // User 2× larger → same world offset is half as far in stage (world looks smaller).
    assert!((stage_2 - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4);
    let inv = scaled.inverse();
    let back = inv.transform_point3(Vec3::new(0.0, 0.0, -1.0));
    assert!((back - world_pt).length() < 1e-4);
}

#[test]
fn xr_bimanual_uniform_scale_grows_shrinks_and_clamps() {
    use alchemy_client_core::gizmo::{GIZMO_SCALE_MAX, GIZMO_SCALE_MIN};
    let base = [1.0, 1.0, 1.0];
    let grown = xr_bimanual_uniform_scale_from_hand_dist(base, 0.2, 0.4);
    assert!((grown[0] - 2.0).abs() < 1e-4, "grown={grown:?}");
    assert_eq!(grown[0], grown[1]);
    let shrunk = xr_bimanual_uniform_scale_from_hand_dist(base, 0.4, 0.2);
    assert!((shrunk[0] - 0.5).abs() < 1e-4, "shrunk={shrunk:?}");
    let maxed = xr_bimanual_uniform_scale_from_hand_dist([50.0, 50.0, 50.0], 0.1, 10.0);
    assert!((maxed[0] - GIZMO_SCALE_MAX).abs() < 1e-3);
    let mined = xr_bimanual_uniform_scale_from_hand_dist([0.05, 0.05, 0.05], 1.0, 0.01);
    assert!(mined[0] >= GIZMO_SCALE_MIN - 1e-5);
    // One-handed / invalid distances leave scale unchanged.
    assert_eq!(
        xr_bimanual_uniform_scale_from_hand_dist(base, 0.01, 0.5),
        base
    );
    assert_eq!(
        xr_bimanual_uniform_scale_from_hand_dist(base, 0.2, f32::NAN),
        base
    );
}

#[test]
fn xr_grab_release_scale_commit_entries_skip_unchanged() {
    assert!(xr_grab_release_scale_commit_entries([1.0; 3], [1.0; 3]).is_empty());
    let entries = xr_grab_release_scale_commit_entries([1.0, 1.0, 1.0], [2.0, 2.0, 2.0]);
    assert_eq!(entries.len(), 3);
    assert!(xr_grab_release_scale_command(&sample_grab(7)).is_none());
    let mut held = sample_grab(7);
    held.current_scale = [2.0, 2.0, 2.0];
    let cmd = xr_grab_release_scale_command(&held).expect("scale dirty");
    match cmd {
        SpatialLensCommand::CommitGizmoEntries(entries) => {
            assert_eq!(entries.len(), 1);
            assert!(entries[0].scale_dirty);
            assert!(!entries[0].pos_dirty);
            assert!(!entries[0].rot_dirty);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn grip_hysteresis_threshold_and_non_finite_fail_closed() {
    assert!(!update_grip_hysteresis(false, 0.0));
    assert!(!update_grip_hysteresis(false, GRAB_PRESS_THRESHOLD - 0.01));
    assert!(update_grip_hysteresis(false, GRAB_PRESS_THRESHOLD));
    // Once held, stays held down to GRAB_RELEASE_THRESHOLD (hysteresis band).
    assert!(update_grip_hysteresis(true, 0.35));
    assert!(update_grip_hysteresis(true, GRAB_RELEASE_THRESHOLD));
    assert!(!update_grip_hysteresis(true, GRAB_RELEASE_THRESHOLD - 0.01));
    // Non-finite analog inputs fail closed.
    assert!(!update_grip_hysteresis(false, f32::NAN));
    assert!(!update_grip_hysteresis(true, f32::NAN));
    assert!(!update_grip_hysteresis(true, f32::INFINITY));
}

#[test]
fn grab_squeeze_threshold_starts_and_releases_hold() {
    let mut core = core_for_logic_tests();
    core.apply_grab_hold([0.0, 0.0], [None, Some(sample_grab(7))], GrabGate::Active);
    assert!(core.held_grab().is_none());
    core.apply_grab_hold([0.0, 0.8], [None, Some(sample_grab(7))], GrabGate::Active);
    assert_eq!(core.held_grab(), Some(7));
    assert_eq!(core.held_grab_hand(), Some(HandSide::Right));
    // While held, a different hover hit does not steal or reset the held grab.
    core.apply_grab_hold([0.0, 0.4], [None, Some(sample_grab(9))], GrabGate::Active);
    assert_eq!(core.held_grab(), Some(7));
    // Dropping below release threshold immediately releases without opening Dash.
    core.apply_grab_hold([0.0, 0.2], [None, Some(sample_grab(7))], GrabGate::Active);
    assert!(core.held_grab().is_none());
}

#[test]
fn grab_requires_rising_edge_and_does_not_auto_grab_on_sweep_or_dash_close() {
    let mut core = core_for_logic_tests();
    // Holding grip in empty space, then sweeping laser onto a box must NOT auto-grab.
    core.apply_grab_hold([0.0, 0.9], [None, None], GrabGate::Active);
    assert!(core.held_grab().is_none());
    core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(5))], GrabGate::Active);
    assert!(core.held_grab().is_none());
    // Release and press again while aimed at the box → rising edge grabs.
    core.apply_grab_hold([0.0, 0.0], [None, Some(sample_grab(5))], GrabGate::Active);
    core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(5))], GrabGate::Active);
    assert_eq!(core.held_grab(), Some(5));

    // Open Dash while still holding grip → releases grab and tracks grip_held = true.
    core.apply_grab_hold([0.0, 0.9], [None, None], GrabGate::Blocked);
    assert!(core.held_grab().is_none());
    // Close Dash while grip is still held → must NOT re-grab on next active frame.
    core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(5))], GrabGate::Active);
    assert!(core.held_grab().is_none());
}

#[test]
fn grab_releases_on_owning_hand_only_and_supports_left_hand() {
    let mut core = core_for_logic_tests();
    // Grab with Right hand while Left grip is already held.
    core.apply_grab_hold([0.9, 0.0], [None, Some(sample_grab(7))], GrabGate::Active);
    core.apply_grab_hold([0.9, 0.9], [None, Some(sample_grab(7))], GrabGate::Active);
    assert_eq!(core.held_grab(), Some(7));
    assert_eq!(core.held_grab_hand(), Some(HandSide::Right));
    // Releasing Right hand immediately drops the grab even though Left grip stays held.
    core.apply_grab_hold([0.9, 0.0], [None, Some(sample_grab(7))], GrabGate::Active);
    assert!(core.held_grab().is_none());

    // Left hand can independently grab and release its own target.
    let left_hit = sample_grab_for_hand(12, HandSide::Left);
    core.apply_grab_hold([0.0, 0.0], [Some(left_hit), None], GrabGate::Active);
    core.apply_grab_hold([0.8, 0.0], [Some(left_hit), None], GrabGate::Active);
    assert_eq!(core.held_grab(), Some(12));
    assert_eq!(core.held_grab_hand(), Some(HandSide::Left));
    core.apply_grab_hold([0.1, 0.9], [Some(left_hit), None], GrabGate::Active);
    assert!(core.held_grab().is_none());
}

#[test]
fn grab_frozen_during_context_radial_then_releases_after_close_if_grip_dropped() {
    let mut core = core_for_logic_tests();
    core.apply_grab_hold([0.0, 0.8], [None, Some(sample_grab(15))], GrabGate::Active);
    assert_eq!(core.held_grab(), Some(15));
    // Context Radial opens and user releases grip while choosing Save → stays frozen.
    core.apply_grab_hold([0.0, 0.0], [None, None], GrabGate::Frozen);
    assert_eq!(core.held_grab(), Some(15));
    // Context Radial closes while grip remains released → drops immediately on Active.
    core.apply_grab_hold([0.0, 0.0], [None, Some(sample_grab(15))], GrabGate::Active);
    assert!(core.held_grab().is_none());
}

#[test]
fn grab_blocked_when_dash_open_path() {
    let mut core = core_for_logic_tests();
    core.apply_grab_hold([0.0, 0.9], [None, Some(sample_grab(3))], GrabGate::Blocked);
    assert!(core.held_grab().is_none());
}

#[test]
fn sample_trigger_and_select_never_set_move_intent_grab_bit() {
    let mut core = core_for_logic_tests();
    let right_pose = Some((Vec3::new(0.2, 1.0, 0.0), Quat::IDENTITY));
    let hits = [None, Some(sample_grab(7))];

    // Pulling both triggers and pressing Select must NEVER start a world Grab.
    let trigger_only = XrInputSample {
        select: true,
        trigger: [1.0, 1.0],
        grab: [0.0, 0.0],
        aim: [None, right_pose],
        ..Default::default()
    };
    core.apply_grab_from_sample(&trigger_only, hits, false);
    let held_intent =
        resolve_held_grab_world_aim(&mut core.held_grab, false, None, right_pose, Mat4::IDENTITY);
    let mut intent = MoveIntent::default();
    write_grab_intent(&mut intent, held_intent);
    assert_eq!(intent.buttons & input_buttons::GRAB, 0);
    assert_eq!(intent.grab_entity_id, 0);

    // Rising edge on right controller grip starts Grab and sets GRAB intent bit.
    let grip_press = XrInputSample {
        grab: [0.0, 0.85],
        aim: [None, right_pose],
        ..Default::default()
    };
    core.apply_grab_from_sample(&grip_press, hits, false);
    let held_intent =
        resolve_held_grab_world_aim(&mut core.held_grab, false, None, right_pose, Mat4::IDENTITY);
    write_grab_intent(&mut intent, held_intent);
    assert_ne!(intent.buttons & input_buttons::GRAB, 0);
    assert_eq!(intent.grab_entity_id, 7);

    // Releasing right grip clears GRAB intent immediately without opening Dash.
    let grip_release = XrInputSample {
        select: true,
        trigger: [1.0, 1.0],
        grab: [0.0, 0.1],
        aim: [None, right_pose],
        ..Default::default()
    };
    core.apply_grab_from_sample(&grip_release, hits, false);
    let held_intent =
        resolve_held_grab_world_aim(&mut core.held_grab, false, None, right_pose, Mat4::IDENTITY);
    write_grab_intent(&mut intent, held_intent);
    assert_eq!(intent.buttons & input_buttons::GRAB, 0);
    assert_eq!(intent.grab_entity_id, 0);
}

#[test]
fn hotswitch_resume_syncs_held_grip_without_false_rising_edge() {
    let mut core = core_for_logic_tests();
    let hits = [None, Some(sample_grab(21))];
    // Simulate hotswitch yield reset followed by resume while user already squeezes grip.
    core.grip_held = [false; 2];
    let squeezing = XrInputSample {
        grab: [0.0, 0.9],
        ..Default::default()
    };
    // First rendered frame on resume (`resuming_from_yield = true`) syncs grip_held only.
    core.apply_grab_from_sample(&squeezing, hits, true);
    assert!(core.held_grab().is_none());
    // Second frame still holding grip must NOT fire a false rising edge.
    core.apply_grab_from_sample(&squeezing, hits, false);
    assert!(core.held_grab().is_none());
    // Release then squeeze again → deliberate rising edge grabs.
    core.apply_grab_from_sample(&XrInputSample::default(), hits, false);
    core.apply_grab_from_sample(&squeezing, hits, false);
    assert_eq!(core.held_grab(), Some(21));
}

#[test]
fn dash_open_left_trigger_unifies_laser_hand_and_aim_pose() {
    let left_pose = Some((Vec3::new(-0.3, 1.1, 0.0), Quat::from_rotation_y(0.4)));
    let right_pose = Some((Vec3::new(0.3, 1.1, 0.0), Quat::from_rotation_y(-0.4)));
    let laser_hand = select_laser_hand(false, None, None, left_pose, right_pose, [0.8, 0.0], 0.1);
    assert_eq!(laser_hand, Some(HandSide::Left));
    assert_eq!(
        resolve_active_aim_pose(laser_hand, left_pose, right_pose),
        left_pose
    );
}

#[test]
fn stick_y_pulls_closer_and_pushes_farther_across_long_range() {
    let mut held = sample_grab(99);
    held.distance = 1000.0;
    // Pull toward user (negative Y) brings distant object closer.
    apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, -1.0), 0.1);
    assert!(held.distance < 1000.0, "dist={}", held.distance);
    let after_pull = held.distance;
    // Push away (positive Y) moves it back out symmetrically.
    apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, 1.0), 0.1);
    assert!(
        (held.distance - 1000.0).abs() < 1e-3,
        "expected symmetric return to 1000, got {} (after_pull={after_pull})",
        held.distance
    );
    // Deadzone and non-finite inputs leave distance unchanged.
    apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, 0.1), 0.1);
    assert!((held.distance - 1000.0).abs() < 1e-3);
    apply_stick_grab_manipulate(&mut held, Vec2::new(f32::NAN, f32::INFINITY), 0.1);
    assert!((held.distance - 1000.0).abs() < 1e-3);
    // Clamps to MIN_GRAB_DISTANCE and MAX_HIT_DISTANCE.
    held.distance = MIN_GRAB_DISTANCE;
    apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, -1.0), 0.1);
    assert!((held.distance - MIN_GRAB_DISTANCE).abs() < 1e-5);
    held.distance = MAX_HIT_DISTANCE;
    apply_stick_grab_manipulate(&mut held, Vec2::new(0.0, 1.0), 0.1);
    assert!((held.distance - MAX_HIT_DISTANCE).abs() < 1e-3);
}

#[test]
fn stick_x_rotates_held_object_right_and_left() {
    let mut held = sample_grab(88);
    // Front face (+Z toward viewer): right stick (+X) rotates front face toward +X (right).
    apply_stick_grab_manipulate(&mut held, Vec2::new(1.0, 0.0), 0.1);
    let front_right = held.world_rot * Vec3::Z;
    assert!(front_right.x > 0.1, "front_right={front_right:?}");

    // Equal left stick (-X) returns front face back to +Z.
    apply_stick_grab_manipulate(&mut held, Vec2::new(-1.0, 0.0), 0.1);
    let front_back = held.world_rot * Vec3::Z;
    assert!(front_back.x.abs() < 1e-4 && front_back.z > 0.99);

    // Further left stick rotates front face toward -X (left).
    apply_stick_grab_manipulate(&mut held, Vec2::new(-1.0, 0.0), 0.1);
    let front_left = held.world_rot * Vec3::Z;
    assert!(front_left.x < -0.1, "front_left={front_left:?}");
}

#[test]
fn mask_locomotion_sticks_suppresses_only_owning_hand_while_grabbing() {
    let sticks = [Vec2::new(0.5, 0.8), Vec2::new(-0.7, 0.9)];
    let right_masked = mask_locomotion_sticks(sticks, Some(HandSide::Right), false);
    assert_eq!(right_masked[0], sticks[0]);
    assert_eq!(right_masked[1], Vec2::ZERO);

    let left_masked = mask_locomotion_sticks(sticks, Some(HandSide::Left), false);
    assert_eq!(left_masked[0], Vec2::ZERO);
    assert_eq!(left_masked[1], sticks[1]);

    // While Context Radial is open, grab manipulation is frozen so locomotion keeps sticks.
    assert_eq!(
        mask_locomotion_sticks(sticks, Some(HandSide::Right), true),
        sticks
    );
}

#[test]
fn grab_tip_world_aim_moves_with_wrist_rotation() {
    let origin = Vec3::new(0.0, 1.2, 0.0);
    let forward = Ray {
        origin,
        dir: Vec3::NEG_Z,
    };
    let rotated = Ray {
        origin,
        dir: Vec3::new(1.0, 0.0, -1.0).normalize(),
    };
    let tip_a = point_along_ray_clamped(forward, 3.0);
    let tip_b = point_along_ray_clamped(rotated, 3.0);
    assert!((tip_a - Vec3::new(0.0, 1.2, -3.0)).length() < 1e-5);
    assert!(tip_b.x > 2.0, "tip_b={tip_b:?}");
    assert!(((tip_b - origin).length() - 3.0).abs() < 1e-4);
}

#[test]
fn grab_anchor_locks_laser_tip_to_moved_box_pose() {
    let initial_pose = EntityPose {
        x: 0.0,
        y: 1.0,
        z: -2.0,
        ..EntityPose::default()
    };
    let world_ray = Ray {
        origin: Vec3::new(0.0, 1.0, 0.0),
        dir: Vec3::NEG_Z,
    };
    let hit = BoxHit {
        entity_id: 11,
        t: 1.75,
    };
    let held = build_held_grab_state(hit, HandSide::Right, world_ray, Some(initial_pose));
    assert!((held.distance - 1.75).abs() < 1e-5);
    assert!((held.local_anchor - Vec3::new(0.0, 0.0, 0.25)).length() < 1e-5);

    // Box lags behind after wrist swings right and scales up 2x; locked tip stays on box face.
    let moved_pose = EntityPose {
        x: 0.8,
        y: 1.0,
        z: -1.9,
        sx: 2.0,
        sy: 2.0,
        sz: 2.0,
        ..initial_pose
    };
    let floor_model = Mat4::from_translation(Vec3::new(0.0, 0.0, 1.0));
    let fallback_ray = Ray {
        origin: Vec3::new(0.0, 1.0, 1.0),
        dir: Vec3::X,
    };
    let locked_stage = grab_anchor_stage_pos(held, Some(moved_pose), floor_model, fallback_ray);
    let expected_stage = floor_model.transform_point3(Vec3::new(0.8, 1.0, -1.4));
    assert!(
        (locked_stage - expected_stage).length() < 1e-5,
        "locked={locked_stage:?} expected={expected_stage:?}"
    );
}

#[test]
fn held_grab_freezes_aim_during_context_radial_and_releases_on_owning_hand_loss() {
    let mut held = Some(sample_grab(42));
    let left_pose = Some((Vec3::new(-0.3, 1.0, 0.0), Quat::from_rotation_y(0.7)));
    let right_swung = Some((Vec3::new(0.3, 1.0, 0.0), Quat::from_rotation_y(-0.9)));

    // While Context Radial is open, swinging the wrist must NOT move the held aim target.
    let frozen =
        resolve_held_grab_world_aim(&mut held, true, left_pose, right_swung, Mat4::IDENTITY);
    assert_eq!(
        frozen,
        Some((42, Vec3::new(0.0, 1.0, -2.0), Quat::IDENTITY))
    );
    assert!(held.is_some());

    // Outside Context Radial, losing the owning hand (Right) clears held_grab instead of
    // jumping to the Left hand or desyncing from host.
    let lost = resolve_held_grab_world_aim(&mut held, false, left_pose, None, Mat4::IDENTITY);
    assert_eq!(lost, None);
    assert!(held.is_none());
}

#[test]
fn select_laser_hand_prefers_context_owner_then_held_hand_then_trigger_then_right() {
    let p = Some((Vec3::ZERO, Quat::IDENTITY));
    assert_eq!(
        select_laser_hand(false, None, None, p, p, [0.0, 0.0], 0.1),
        Some(HandSide::Right)
    );
    assert_eq!(
        select_laser_hand(false, None, None, p, None, [0.0, 0.0], 0.1),
        Some(HandSide::Left)
    );
    // Pulling only the Left trigger switches the active laser to Left even when Right is tracked.
    assert_eq!(
        select_laser_hand(false, None, None, p, p, [0.5, 0.0], 0.1),
        Some(HandSide::Left)
    );
    // Pulling Left trigger also selects Left in always-on laser mode (trigger_min = 0.0).
    assert_eq!(
        select_laser_hand(false, None, None, p, p, [0.5, 0.0], 0.0),
        Some(HandSide::Left)
    );
    // Left-hand grab stays locked to Left even when Right is tracked and pulling trigger.
    assert_eq!(
        select_laser_hand(false, None, Some(HandSide::Left), p, p, [0.0, 1.0], 0.1),
        Some(HandSide::Left)
    );
    // Right-hand grab does not jump to Left when Right tracking drops.
    assert_eq!(
        select_laser_hand(false, None, Some(HandSide::Right), p, None, [1.0, 0.0], 0.1),
        None
    );
    assert_eq!(
        select_laser_hand(
            true,
            Some(HandSide::Left),
            Some(HandSide::Right),
            p,
            p,
            [0.0, 1.0],
            0.1,
        ),
        Some(HandSide::Left)
    );
    assert_eq!(
        select_laser_hand(true, Some(HandSide::Left), None, None, p, [0.0, 1.0], 0.1),
        None
    );
}

#[test]
fn xr_laser_draw_hands_shows_both_when_both_triggers_and_keeps_grab_hand() {
    let cfg = InteractionLaserConfig {
        laser_show_primary_min: 0.1,
        ..InteractionLaserConfig::default()
    };
    let base = XrLaserDrawHandsInput {
        context_open: false,
        context_owner: None,
        held_hand: None,
        lens_active: false,
        primary_hand: None,
        smooth_left: true,
        smooth_right: true,
        trigger: [0.0, 0.0],
        cfg: &cfg,
    };
    // Idle: no beams.
    assert_eq!(xr_laser_draw_hands(base), [None, None]);
    // Both triggers: both beams (draw is not right-exclusive).
    assert_eq!(
        xr_laser_draw_hands(XrLaserDrawHandsInput {
            trigger: [0.5, 0.5],
            ..base
        }),
        [Some(HandSide::Left), Some(HandSide::Right)]
    );
    // Left grab without triggers: only Left.
    assert_eq!(
        xr_laser_draw_hands(XrLaserDrawHandsInput {
            held_hand: Some(HandSide::Left),
            primary_hand: Some(HandSide::Left),
            ..base
        }),
        [Some(HandSide::Left), None]
    );
    // Left grab + Right trigger: both (Grab UX + opposite aim laser).
    assert_eq!(
        xr_laser_draw_hands(XrLaserDrawHandsInput {
            held_hand: Some(HandSide::Left),
            primary_hand: Some(HandSide::Left),
            trigger: [0.0, 0.8],
            ..base
        }),
        [Some(HandSide::Left), Some(HandSide::Right)]
    );
    // Context: owner only even if both triggers.
    assert_eq!(
        xr_laser_draw_hands(XrLaserDrawHandsInput {
            context_open: true,
            context_owner: Some(HandSide::Right),
            trigger: [1.0, 1.0],
            ..base
        }),
        [None, Some(HandSide::Right)]
    );
}

#[test]
fn empty_should_render_advances_laser_streak() {
    let mut core = core_for_logic_tests();
    assert_eq!(core.laser.empty_streak(), 0);
    for _ in 0..LASER_EMPTY_SNAP_FRAMES {
        core.laser.note_empty_frame();
    }
    // After threshold, had-tracking cleared; streak kept counting.
    assert!(core.laser.empty_streak() >= LASER_EMPTY_SNAP_FRAMES);
    core.laser.note_rendered_frame();
    assert_eq!(core.laser.empty_streak(), 0);
}

#[test]
fn locomotion_suppresses_when_dash_open() {
    let mut core = core_for_logic_tests();
    core.ui.state.open = true;
    let mut intent = MoveIntent::default();
    let input = XrInputSample {
        stick: [Vec2::new(0.0, 1.0), Vec2::ZERO],
        aim: [
            Some((Vec3::ZERO, Quat::IDENTITY)),
            Some((Vec3::ZERO, Quat::IDENTITY)),
        ],
        ..Default::default()
    };
    // Inline the dash-open branch of apply_locomotion without SharedState.
    intent.suppress = core.ui.state.open;
    if !core.ui.state.open {
        let stage_move = intent_from_sticks(
            Quat::IDENTITY,
            (input.stick[0].x, input.stick[0].y),
            Quat::IDENTITY,
            (input.stick[1].x, input.stick[1].y),
            core.ui.state.max_speed,
            DEFAULT_MOVE_SPEED,
            STICK_DEADZONE,
        );
        let v = stage_move_to_world(stage_move, core.view_yaw, 1.0);
        intent.move_x = v.x;
        intent.move_y = v.y;
        intent.move_z = v.z;
    }
    assert!(intent.suppress);
    assert_eq!(intent.move_x, 0.0);
    assert_eq!(intent.move_z, 0.0);
}

#[test]
fn locomotion_applies_stick_when_dash_closed() {
    let mut core = core_for_logic_tests();
    core.ui.state.open = false;
    let input = XrInputSample {
        stick: [Vec2::new(0.0, 1.0), Vec2::ZERO],
        aim: [
            Some((Vec3::ZERO, Quat::IDENTITY)),
            Some((Vec3::ZERO, Quat::IDENTITY)),
        ],
        ..Default::default()
    };
    let stage_move = intent_from_sticks(
        Quat::IDENTITY,
        (input.stick[0].x, input.stick[0].y),
        Quat::IDENTITY,
        (input.stick[1].x, input.stick[1].y),
        core.ui.state.max_speed,
        DEFAULT_MOVE_SPEED,
        STICK_DEADZONE,
    );
    let v = stage_move_to_world(stage_move, core.view_yaw, 1.0);
    assert!(
        v.length_squared() > 0.0,
        "forward stick should produce non-zero stage move"
    );
}

#[test]
fn grab_begin_and_locomotion_same_frame_masks_grabbing_hand() {
    let mut core = core_for_logic_tests();
    core.ui.state.open = false;
    let initial_yaw = core.view_yaw;
    let candidate = HeldGrabState {
        entity_id: 10,
        hand: HandSide::Right,
        distance: 4.0,
        local_anchor: Vec3::ZERO,
        world_rot: Quat::IDENTITY,
        last_world_aim: Vec3::new(0.0, 1.0, -4.0),
        start_xyz: [0.0, 1.0, -4.0],
        start_scale: [1.0, 1.0, 1.0],
        current_scale: [1.0, 1.0, 1.0],
        bimanual_start_dist: None,
        bimanual_base_scale: [1.0, 1.0, 1.0],
        bimanual_latched: false,
    };
    let input = XrInputSample {
        grab: [0.0, 1.0],
        stick: [Vec2::ZERO, Vec2::new(1.0, 1.0)],
        aim: [
            Some((Vec3::ZERO, Quat::IDENTITY)),
            Some((Vec3::ZERO, Quat::IDENTITY)),
        ],
        ..Default::default()
    };
    // Mirrors XrFrameCore::step order: grab state resolves before apply_locomotion.
    core.apply_grab_from_sample(&input, [None, Some(candidate)], false);
    assert!(core.held_grab.is_some());
    let intent = core.compute_locomotion_intent(&input, 1.0 / 60.0, 1.0);

    assert_eq!(
        core.view_yaw, initial_yaw,
        "right-hand stick must not turn camera on the same frame right-hand Grab starts"
    );
    assert_eq!(intent.move_x, 0.0);
    assert_eq!(intent.move_y, 0.0);
    assert_eq!(intent.move_z, 0.0);
}

#[test]
fn sample_default_is_copy_reusable() {
    let mut a = XrInputSample::default();
    a.menu = true;
    let b = a;
    assert!(b.menu);
    assert!(a.vr_active);
    assert!(a.should_render);
}

/// Aim orientation from `origin` toward canvas pixel `(px, py)` on a panel `header`.
fn aim_at_panel_uv(origin: Vec3, header: &GpuPanelHeader, px: f32, py: f32) -> (Vec3, Quat) {
    let target = canvas_uv_to_world_pos(header, px, py, 0.0);
    let dir = (target - origin).normalize();
    let orient = Quat::from_rotation_arc(Vec3::NEG_Z, dir);
    (origin, orient)
}

/// Find any widget rect on the current Dash canvas by scanning `hit_test_with_rect`.
fn find_dash_widget_rect(ui: &SystemUi, target: WidgetId) -> [f32; 4] {
    let (chrome, page, popup) = ui.dash_pack_ref();
    for layout in [Some(chrome), page, popup].into_iter().flatten() {
        if let Some(hit) = layout.hits.iter().rev().find(|h| h.widget == target) {
            return hit.rect;
        }
    }
    panic!("widget {target:?} not found on current Dash layout");
}

#[test]
fn xr_dash_stickiness_holds_hover_bends_tip_and_clicks_button() {
    let mut core = core_for_logic_tests();
    core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
    core.ui.state.open = true;
    core.ui.state.connection.shell = crate::system_ui::OnboardingShell::MainHub;
    core.ui.state.connection.home_logged_in_as = Some("tester".into());
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let rect = find_dash_widget_rect(&core.ui, WidgetId::TabSettings);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let header = dash_hit_header(
        Vec3::ZERO,
        Quat::IDENTITY,
        UI_CANVAS_W as f32,
        UI_CANVAS_H as f32,
        QUAD_WIDTH,
        QUAD_HEIGHT,
        QUAD_DISTANCE,
    );
    let cfg = InteractionLaserConfig {
        laser_stickiness: 1.0,
        ..Default::default()
    };

    // Frame 1: aim directly at the Settings tab center to acquire sticky target.
    let aim_center = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy);
    let (_click1, _tip1, cursor1) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_center),
        Some(HandSide::Right),
        [0.0, 0.0],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));
    assert_eq!(cursor1, LaserCursorKind::Interaction);

    // Frame 2: drift 10px past the button's left edge (inside 24px stickiness margin) while hovering.
    let drifted_px = (rect[0] - 10.0).max(1.0);
    let aim_drift = aim_at_panel_uv(Vec3::ZERO, &header, drifted_px, cy);
    let raw_hit =
        crate::spatial_lens::ray_dash_canvas_uv(pose_to_ray(aim_drift.0, aim_drift.1), &header)
            .expect("raw drift hit");
    let raw_tip = canvas_uv_to_world_pos(&header, raw_hit.1, raw_hit.2, LASER_TIP_GAP);
    let (_click2, tip2, cursor2) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_drift),
        Some(HandSide::Right),
        [0.0, 0.0],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));
    assert_eq!(cursor2, LaserCursorKind::Interaction);
    // Visual Bezier tip must be pulled back toward the button (+X) relative to raw drift.
    let sticky_tip = tip2.expect("dash tip");
    assert!(
        sticky_tip.x > raw_tip.x + 1e-4,
        "sticky_tip={sticky_tip:?} raw_tip={raw_tip:?}"
    );

    // Frame 3: click while still held by stickiness -> activates the Settings tab.
    let (click3, _tip3, _cursor3) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_drift),
        Some(HandSide::Right),
        [0.0, 0.8],
        false,
        true,
        &cfg,
        1.0 / 60.0,
    );
    let Some(DashClickTarget::Dash(click_x, click_y)) = click3 else {
        panic!("expected DashClickTarget::Dash, got {click3:?}");
    };
    let _ = core.ui.on_click(click_x, click_y);
    assert_eq!(core.ui.state.tab, crate::system_ui::DashTab::Settings);
}

#[test]
fn xr_dash_press_lock_prevents_click_slip_on_trigger_pull() {
    let mut core = core_for_logic_tests();
    core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
    core.ui.state.open = true;
    core.ui.state.connection.shell = crate::system_ui::OnboardingShell::MainHub;
    core.ui.state.connection.home_logged_in_as = Some("tester".into());
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let rect = find_dash_widget_rect(&core.ui, WidgetId::TabSettings);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let header = dash_hit_header(
        Vec3::ZERO,
        Quat::IDENTITY,
        UI_CANVAS_W as f32,
        UI_CANVAS_H as f32,
        QUAD_WIDTH,
        QUAD_HEIGHT,
        QUAD_DISTANCE,
    );
    let cfg = InteractionLaserConfig::default();

    // Frame 1: hover button with trigger released.
    let aim_center = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy);
    let _ = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_center),
        Some(HandSide::Right),
        [0.0, 0.0],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));

    // Frame 2: begin pulling trigger (0.0 -> 0.2) to engage 150ms press-lock.
    let (_click2, tip2, _cursor2) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_center),
        Some(HandSide::Right),
        [0.0, 0.2],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    let locked_tip = tip2.expect("locked tip");

    // Frame 3: muzzle jerks far off the button while trigger finishes pulling (0.2 -> 0.8).
    // Press-lock must keep both the visual Bezier tip and click target locked.
    let aim_slipped = aim_at_panel_uv(Vec3::ZERO, &header, 20.0, 20.0);
    let (click, tip3, _cursor) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_slipped),
        Some(HandSide::Right),
        [0.0, 0.8],
        false,
        true,
        &cfg,
        1.0 / 60.0,
    );
    let tip3 = tip3.expect("locked tip on pull");
    assert!(
        (tip3 - locked_tip).length() < 1e-4,
        "visual tip must stay locked during trigger pull: tip3={tip3:?} locked_tip={locked_tip:?}"
    );
    assert_eq!(core.ui.state.hover, Some(WidgetId::TabSettings));
    let Some(DashClickTarget::Dash(click_x, click_y)) = click else {
        panic!("expected DashClickTarget::Dash, got {click:?}");
    };
    let _ = core.ui.on_click(click_x, click_y);
    assert_eq!(core.ui.state.tab, crate::system_ui::DashTab::Settings);
}

#[test]
fn xr_context_radial_stickiness_and_press_lock_hold_save_item() {
    let mut core = core_for_logic_tests();
    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Right);
    core.context_radial
        .set_items(context_radial::build_items(Some(true)));

    let board_center = Vec3::new(0.0, 0.0, -1.2);
    let board_orient = Quat::IDENTITY;
    let (bw, bh) = context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
    let header = GpuPanelHeader {
        world_matrix: context_board_world_matrix(board_center, board_orient).to_cols_array_2d(),
        dimensions: [UI_CANVAS_W as f32, UI_CANVAS_H as f32, bw, bh],
        prim_start_index: 0,
        prim_count: 0,
        lod_level: 0,
        _pad: 0,
    };
    let cfg = InteractionLaserConfig {
        laser_stickiness: 1.0,
        ..Default::default()
    };

    // Frame 1: aim at Save item in the upper annulus.
    let item_px = UI_CANVAS_W as f32 * 0.5;
    let item_py = UI_CANVAS_H as f32 * 0.5 - 120.0;
    let (p1, o1) = aim_at_panel_uv(Vec3::ZERO, &header, item_px, item_py);
    let (tip1, leave1) = core.resolve_context_pointer_step(
        board_center,
        board_orient,
        p1,
        o1,
        Some(HandSide::Right),
        0.0,
        &cfg,
        1.0 / 60.0,
    );
    assert!(!leave1);
    assert!(tip1.is_some_and(|(_, hovered)| hovered));
    let _ = core.context_radial.tick_interaction();
    assert_eq!(core.context_radial.hover, Some(0));

    // Frame 2: begin trigger pull (press-lock engages without jumping across the ring).
    let (tip2, _) = core.resolve_context_pointer_step(
        board_center,
        board_orient,
        p1,
        o1,
        Some(HandSide::Right),
        0.2,
        &cfg,
        1.0 / 60.0,
    );
    let (vis2, _) = tip2.expect("press-lock tip");
    assert!(
        (vis2[1] - item_py).abs() < 5.0,
        "context press-lock tip must stay at aimed annulus point, got vis2={vis2:?} item_py={item_py}"
    );

    // Frame 3: slip aim into inner hub while completing trigger pull -> hover & tip stay locked.
    let (p3, o3) = aim_at_panel_uv(
        Vec3::ZERO,
        &header,
        UI_CANVAS_W as f32 * 0.5,
        UI_CANVAS_H as f32 * 0.5,
    );
    let (tip3, leave3) = core.resolve_context_pointer_step(
        board_center,
        board_orient,
        p3,
        o3,
        Some(HandSide::Right),
        0.8,
        &cfg,
        1.0 / 60.0,
    );
    assert!(!leave3);
    let (vis3, hovered3) = tip3.expect("locked tip");
    assert!(hovered3);
    assert!(
        (vis3[0] - vis2[0]).abs() < 1e-4 && (vis3[1] - vis2[1]).abs() < 1e-4,
        "tip must remain locked during trigger pull: vis3={vis3:?} vis2={vis2:?}"
    );
    core.context_radial.primary_down = true;
    assert_eq!(core.context_radial.tick_interaction(), ContextEvent::None);
    assert_eq!(core.context_radial.hover, Some(0));

    // Frame 4: release trigger while press-lock still holds -> Save fires despite slipped aim.
    let _ = core.resolve_context_pointer_step(
        board_center,
        board_orient,
        p3,
        o3,
        Some(HandSide::Right),
        0.0,
        &cfg,
        1.0 / 60.0,
    );
    core.context_radial.primary_down = false;
    assert_eq!(
        core.context_radial.tick_interaction(),
        ContextEvent::Fired(ContextItemId::Save)
    );
}

#[test]
fn xr_dash_cursor_kind_distinguishes_interaction_text_slider_and_default() {
    assert_eq!(
        WidgetId::TabSettings.cursor_kind(),
        LaserCursorKind::Interaction
    );
    assert_eq!(
        WidgetId::HomeFieldIdentifier.cursor_kind(),
        LaserCursorKind::Text
    );
    assert_eq!(
        WidgetId::SettingsScrollThumb.cursor_kind(),
        LaserCursorKind::Slider
    );
    assert_eq!(
        WidgetId::SettingsPlaceholder.cursor_kind(),
        LaserCursorKind::Default
    );
}

#[test]
fn xr_context_radial_disabled_item_does_not_stick_or_show_interaction_cursor() {
    let mut core = core_for_logic_tests();
    core.context_radial.open = true;
    core.context_radial.owner = Some(HandSide::Right);
    core.context_radial
        .set_items(context_radial::build_items(Some(false)));

    let board_center = Vec3::new(0.0, 0.0, -1.2);
    let board_orient = Quat::IDENTITY;
    let (bw, bh) = context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
    let header = GpuPanelHeader {
        world_matrix: context_board_world_matrix(board_center, board_orient).to_cols_array_2d(),
        dimensions: [UI_CANVAS_W as f32, UI_CANVAS_H as f32, bw, bh],
        prim_start_index: 0,
        prim_count: 0,
        lod_level: 0,
        _pad: 0,
    };
    let cfg = InteractionLaserConfig {
        laser_stickiness: 1.0,
        ..Default::default()
    };
    let item_px = UI_CANVAS_W as f32 * 0.5;
    let item_py = UI_CANVAS_H as f32 * 0.5 - 120.0;
    let (p1, o1) = aim_at_panel_uv(Vec3::ZERO, &header, item_px, item_py);
    let (tip1, leave1) = core.resolve_context_pointer_step(
        board_center,
        board_orient,
        p1,
        o1,
        Some(HandSide::Right),
        0.0,
        &cfg,
        1.0 / 60.0,
    );
    assert!(!leave1);
    assert!(
        tip1.is_some_and(|(_, hovered)| !hovered),
        "disabled Save item must not acquire stickiness or Interaction cursor"
    );
}

#[test]
fn xr_dash_non_interactive_blocker_never_steals_stickiness_from_foreground_button() {
    let mut core = core_for_logic_tests();
    core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
    core.ui.state.open = true;
    core.ui.state.connection.shell = crate::system_ui::OnboardingShell::MainHub;
    core.ui.state.connection.home_logged_in_as = Some("tester".into());
    core.ui.state.mic_mode_menu_open = true;
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let header = dash_hit_header(
        Vec3::ZERO,
        Quat::IDENTITY,
        UI_CANVAS_W as f32,
        UI_CANVAS_H as f32,
        QUAD_WIDTH,
        QUAD_HEIGHT,
        QUAD_DISTANCE,
    );
    let cfg = InteractionLaserConfig {
        laser_stickiness: 1.0,
        ..Default::default()
    };

    // Frame 1: aim at full-canvas MicModeMenuDismiss background.
    let aim_bg = aim_at_panel_uv(Vec3::ZERO, &header, 40.0, 40.0);
    let (_c1, _t1, cursor1) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_bg),
        Some(HandSide::Right),
        [0.0, 0.0],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(cursor1, LaserCursorKind::Default);

    // Frame 2: move to foreground MicModeMute row -> must immediately acquire Interaction
    // without being trapped by the full-canvas dismiss sink.
    let mute_rect = find_dash_widget_rect(&core.ui, WidgetId::MicModeMute);
    let aim_mute = aim_at_panel_uv(
        Vec3::ZERO,
        &header,
        mute_rect[0] + mute_rect[2] * 0.5,
        mute_rect[1] + mute_rect[3] * 0.5,
    );
    let (_c2, _t2, cursor2) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_mute),
        Some(HandSide::Right),
        [0.0, 0.0],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(core.ui.state.hover, Some(WidgetId::MicModeMute));
    assert_eq!(cursor2, LaserCursorKind::Interaction);
}

#[test]
fn xr_dash_scrollbar_drag_bypasses_stickiness_and_press_lock() {
    let mut core = core_for_logic_tests();
    core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
    core.ui.state.open = true;
    core.ui.state.connection.shell = crate::system_ui::OnboardingShell::Dash;
    core.ui.state.connection.home_logged_in_as = Some("tester".into());
    core.ui.state.tab = crate::system_ui::DashTab::Settings;
    core.ui.state.settings_category = crate::system_ui::SettingsCategory::Laser;
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let thumb_rect = find_dash_widget_rect(&core.ui, WidgetId::SettingsScrollThumb);
    let cx = thumb_rect[0] + thumb_rect[2] * 0.5;
    let cy = thumb_rect[1] + thumb_rect[3] * 0.5;
    let header = dash_hit_header(
        Vec3::ZERO,
        Quat::IDENTITY,
        UI_CANVAS_W as f32,
        UI_CANVAS_H as f32,
        QUAD_WIDTH,
        QUAD_HEIGHT,
        QUAD_DISTANCE,
    );
    let cfg = InteractionLaserConfig {
        laser_stickiness: 1.0,
        ..Default::default()
    };

    // Frame 1: press on scrollbar thumb.
    let aim_start = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy);
    let (_c1, _t1, cursor1) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_start),
        Some(HandSide::Right),
        [0.0, 0.8],
        false,
        true,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(cursor1, LaserCursorKind::Slider);
    assert!(core.ui.state.settings_scroll_drag.is_some());
    let scroll_before = core.ui.state.settings_scroll;

    // Frame 2: drag down by 12px (within 24px stickiness margin) -> scroll offset must advance.
    let aim_drag = aim_at_panel_uv(Vec3::ZERO, &header, cx, cy + 12.0);
    let (_c2, _t2, cursor2) = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_drag),
        Some(HandSide::Right),
        [0.0, 0.8],
        false,
        true,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(cursor2, LaserCursorKind::Slider);
    assert!(
        core.ui.state.settings_scroll > scroll_before,
        "scrollbar drag must not be clamped by stickiness/press-lock"
    );
}

#[test]
fn xr_dash_trigger_sync_and_hand_switch_prevent_stale_press_lock() {
    let mut core = core_for_logic_tests();
    core.ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
    core.ui.state.open = true;
    core.ui.state.connection.shell = crate::system_ui::OnboardingShell::Dash;
    core.ui.state.connection.home_logged_in_as = Some("tester".into());
    core.ui.state.tab = crate::system_ui::DashTab::Settings;
    core.ui.state.settings_category = crate::system_ui::SettingsCategory::Laser;
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let btn_rect = find_dash_widget_rect(&core.ui, WidgetId::TabHome);
    let thumb_rect = find_dash_widget_rect(&core.ui, WidgetId::SettingsScrollThumb);
    let header = dash_hit_header(
        Vec3::ZERO,
        Quat::IDENTITY,
        UI_CANVAS_W as f32,
        UI_CANVAS_H as f32,
        QUAD_WIDTH,
        QUAD_HEIGHT,
        QUAD_DISTANCE,
    );
    let cfg = InteractionLaserConfig {
        laser_stickiness: 1.0,
        ..Default::default()
    };

    // 1. Trigger already held off-board -> entering a button must NOT spuriously press-lock.
    let aim_miss = (
        Vec3::ZERO,
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
    );
    let _ = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_miss),
        Some(HandSide::Right),
        [0.0, 0.9],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    let aim_btn = aim_at_panel_uv(
        Vec3::ZERO,
        &header,
        btn_rect[0] + btn_rect[2] * 0.5,
        btn_rect[1] + btn_rect[3] * 0.5,
    );
    let _ = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_btn),
        Some(HandSide::Right),
        [0.0, 0.9],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert!(
        !core.laser.is_ui_press_locked(HandSide::Right),
        "entering button with already-held trigger must not trigger press-lock"
    );

    // 2. Release trigger, then begin trigger pull on button -> press-lock engages and survives
    //    a brief slip onto an adjacent slider widget.
    let _ = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_btn),
        Some(HandSide::Right),
        [0.0, 0.0],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    let _ = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_btn),
        Some(HandSide::Right),
        [0.0, 0.25],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert!(core.laser.is_ui_press_locked(HandSide::Right));

    let aim_thumb = aim_at_panel_uv(
        Vec3::ZERO,
        &header,
        thumb_rect[0] + thumb_rect[2] * 0.5,
        thumb_rect[1] + thumb_rect[3] * 0.5,
    );
    let _ = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_thumb),
        Some(HandSide::Right),
        [0.0, 0.8],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert_eq!(
        core.ui.state.hover,
        Some(WidgetId::TabHome),
        "active press-lock must not be cancelled when aim slips onto a slider"
    );

    // 3. Switching laser hand to Left clears stale stickiness/press-lock on Right.
    let _ = core.resolve_dash_pointer_step(
        Vec3::ZERO,
        Quat::IDENTITY,
        Some(aim_btn),
        Some(HandSide::Left),
        [0.0, 0.0],
        false,
        false,
        &cfg,
        1.0 / 60.0,
    );
    assert!(
        !core.laser.is_ui_press_locked(HandSide::Right),
        "switching active hand must clear inactive hand stickiness/press-lock"
    );
}

#[test]
fn apply_grab_hold_returns_released_state_on_normal_and_blocked_only() {
    let mut core = core_for_logic_tests();
    let active = select_grab_gate(false, false, false);
    let frozen = select_grab_gate(false, true, false);
    let blocked = select_grab_gate(true, false, false);

    assert!(core
        .apply_grab_hold([0.0, 1.0], [None, Some(sample_grab(7))], active)
        .is_none());
    assert!(core
        .apply_grab_hold([0.0, 0.0], [None, None], frozen)
        .is_none());
    assert_eq!(core.held_grab(), Some(7));

    let released = core.apply_grab_hold([0.0, 0.0], [None, None], active);
    assert_eq!(released.map(|r| r.entity_id), Some(7));
    assert!(core.held_grab().is_none());

    assert!(core
        .apply_grab_hold([0.0, 1.0], [None, Some(sample_grab(9))], active)
        .is_none());
    let blocked_release = core.apply_grab_hold([0.0, 1.0], [None, None], blocked);
    assert_eq!(blocked_release.map(|r| r.entity_id), Some(9));
    assert!(core.held_grab().is_none());
}

#[test]
fn xr_lens_keyboard_routes_text_backspace_and_enter_into_shared_controller() {
    use crate::spatial_lens::frame_view::InspectorDraft;

    let mut core = core_for_logic_tests();
    core.lens.state.visible = true;
    core.lens.state.selected_entity_id = Some(42);
    core.lens.state.name_editing = true;
    assert!(core.lens.is_editing_name());

    core.apply_lens_keyboard_event(KeyboardEvent::Text("Box".to_string()));
    core.apply_lens_keyboard_event(KeyboardEvent::Text("1".to_string()));
    match &core.lens.state.draft {
        Some(InspectorDraft::Text {
            entity_id, text, ..
        }) => {
            assert_eq!(*entity_id, 42);
            assert_eq!(text, "Box1");
        }
        other => panic!("expected Text draft, got {other:?}"),
    }

    core.apply_lens_keyboard_event(KeyboardEvent::Backspace);
    match &core.lens.state.draft {
        Some(InspectorDraft::Text { text, .. }) => assert_eq!(text, "Box"),
        other => panic!("expected Text draft after backspace, got {other:?}"),
    }

    core.apply_lens_keyboard_event(KeyboardEvent::Enter);
    assert!(!core.lens.is_editing_name());
    assert!(core.lens.state.draft.is_none());
}

#[test]
fn s14_xr_laser_ray_to_world_drives_gizmo_scrub_and_commit_converging_with_floor_model() {
    use alchemy_client_core::gizmo::{
        GizmoCommand, GizmoMode, GizmoSpace, GizmoTargetPose, SnapConfig,
    };

    let mut core = core_for_logic_tests();
    core.lens.state.visible = true;
    // Stage-to-world transform: user stands at world (2.0, 0.0, 5.0) facing -Z.
    let floor_model = Mat4::from_translation(Vec3::new(-2.0, 0.0, -5.0));
    let target = GizmoTargetPose {
        entity_id: 21,
        pos: [2.0, 1.0, 0.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };
    let cam_world = floor_model
        .inverse()
        .transform_point3(Vec3::new(0.0, 1.0, 0.0));
    let t0_ms: u64 = 0;

    // Stage-space laser pointing at Gizmo +X arrow (world x=2.5, y=1.0, z=0.0 -> stage x=0.5, y=1.0, z=-5.0).
    let stage_ray_start = Ray {
        origin: Vec3::new(0.5, 1.0, 0.0),
        dir: Vec3::NEG_Z,
    };
    let world_ray_start = ray_to_world(stage_ray_start, floor_model);
    let _ = core.lens.gizmo.tick_pointer(
        &[target],
        GizmoMode::Translate,
        GizmoSpace::World,
        SnapConfig::default(),
        cam_world,
        Some((world_ray_start.origin, world_ray_start.dir)),
        true,
        false,
        false,
        t0_ms,
    );
    assert!(core.lens.gizmo.is_dragging());

    // Move XR laser +0.75m along +X in stage space.
    let stage_ray_drag = Ray {
        origin: Vec3::new(1.25, 1.0, 0.0),
        dir: Vec3::NEG_Z,
    };
    let world_ray_drag = ray_to_world(stage_ray_drag, floor_model);
    let scrub_cmds = core.lens.gizmo.tick_pointer(
        &[target],
        GizmoMode::Translate,
        GizmoSpace::World,
        SnapConfig::default(),
        cam_world,
        Some((world_ray_drag.origin, world_ray_drag.dir)),
        true,
        false,
        false,
        t0_ms + 50,
    );
    assert_eq!(scrub_cmds.len(), 1);
    assert!(matches!(
        &scrub_cmds[0],
        GizmoCommand::VolatileScrub { entity_id: 21, pos, .. } if (pos[0] - 2.75).abs() < 1e-4
    ));

    let mesh = core.lens.gizmo.build_mesh(
        &[target],
        GizmoMode::Translate,
        GizmoSpace::World,
        cam_world,
    );
    assert!(mesh.is_some());

    // Release XR trigger -> Commit with converged world X = 2.75.
    let rel_cmds = core.lens.gizmo.tick_pointer(
        &[target],
        GizmoMode::Translate,
        GizmoSpace::World,
        SnapConfig::default(),
        cam_world,
        Some((world_ray_drag.origin, world_ray_drag.dir)),
        false,
        false,
        false,
        t0_ms + 90,
    );
    assert_eq!(rel_cmds.len(), 1);
    match &rel_cmds[0] {
        GizmoCommand::Commit(entries) => {
            assert_eq!(entries.len(), 1);
            assert!((entries[0].after.pos[0] - 2.75).abs() < 1e-4);
        }
        other => panic!("expected Commit, got {other:?}"),
    }

    // Handoff frame (single-hand Grab released -> both_grips_for_two_hand = false, blocked = true)
    // must NOT swallow the rising edge for two-hand manipulation on the very next frame.
    let left_p = Some(Vec3::new(-0.3, 1.0, 0.0));
    let right_p = Some(Vec3::new(0.3, 1.0, 0.0));
    assert!(core
        .lens
        .gizmo
        .tick_two_hand(
            &[target],
            SnapConfig::default(),
            left_p,
            right_p,
            false, // withheld on grab_released_this_frame
            true,  // two_hand_blocked = true
            t0_ms + 120,
        )
        .is_empty());
    assert!(!core.lens.gizmo.is_dragging());
    assert!(core
        .lens
        .gizmo
        .tick_two_hand(
            &[target],
            SnapConfig::default(),
            left_p,
            right_p,
            true,  // next frame: clean rising edge while both grips remain held
            false, // two_hand_blocked = false
            t0_ms + 136,
        )
        .is_empty());
    assert!(core.lens.gizmo.is_dragging());
}

#[test]
fn s868_xr_world_ui_stickiness_persists_on_margin_and_isolates_from_dash_clear() {
    let mut laser = XrLaserHands::default();
    let cfg = InteractionLaserConfig::default();
    let surface = UiStickySurface::WorldUi(42);
    let btn_rect = [100.0, 100.0, 120.0, 40.0];

    // Frame 1: aim inside button center -> acquires sticky binding 77.
    let r1 = laser.apply_ui_stickiness(
        HandSide::Right,
        surface,
        [160.0, 120.0],
        77,
        btn_rect,
        0.0,
        &cfg,
        1.0 / 90.0,
    );
    assert_eq!(r1.hit_uv, [160.0, 120.0]);
    assert_eq!(r1.binding, 77);

    // Frame 2: trigger rises inside button -> engages 150ms Press-Lock.
    let r2 = laser.apply_ui_stickiness(
        HandSide::Right,
        surface,
        [218.0, 120.0],
        77,
        btn_rect,
        1.0,
        &cfg,
        1.0 / 90.0,
    );
    assert_eq!(r2.binding, 77);
    assert!(laser.is_ui_press_locked(HandSide::Right));

    // Frame 3: aim drifts outside button onto empty canvas margin (binding = 0) while
    // Press-Lock is active -> hit_uv stays clamped inside button rect!
    let r3 = laser.apply_ui_stickiness(
        HandSide::Right,
        surface,
        [235.0, 120.0],
        0,
        [0.0; 4],
        1.0,
        &cfg,
        1.0 / 90.0,
    );
    assert_eq!(r3.binding, 77);
    assert!(
        r3.hit_uv[0] <= 220.0 && r3.hit_uv[0] >= 100.0,
        "press-lock should hold hit_uv on button when drifting onto margin: {:?}",
        r3.hit_uv
    );

    // clear_dash_ui_stickiness must NOT clear WorldUi stickiness.
    laser.clear_dash_ui_stickiness();
    assert!(laser.is_ui_press_locked(HandSide::Right));

    // clear_world_ui_stickiness clears WorldUi stickiness.
    laser.clear_world_ui_stickiness();
    assert!(!laser.is_ui_press_locked(HandSide::Right));
}

#[test]
fn s905_xr_ref_grab_left_right_grip_trigger_apply_release_and_margin_panel_grab() {
    use crate::spatial_lens::binding::{
        comp_field_binding, comp_header_binding, COMP_FIELD_SUB_PRIMARY, COMP_HEADER_COLLAPSE,
    };
    use crate::spatial_lens::{GrabbedRefPayload, InspectorAction};
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        ComponentKind, ComponentSpec, CrdtOp, OpTimestamp, PropValue, SceneStore,
    };

    let shared = SharedState::new_for_test();
    let mut store = SceneStore::new();
    let mut lamport = 0u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp {
            lamport,
            actor_id: 1,
        }
    };
    // Entity 10: MeshRenderer (cid=100) + BoxMesh (cid=101) — compact enough to fit without scrolling.
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: 10,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        owner: 10,
        component_id: 100,
        kind: ComponentKind::MeshRenderer,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        owner: 10,
        component_id: 101,
        kind: ComponentKind::BoxMesh,
    });
    // Shared SceneInspector Slot 900 with Canvas + BoxCollider + Grabbable + SceneInspector
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: 900,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        owner: 900,
        component_id: 901,
        kind: ComponentKind::SceneInspector,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: 901,
        prop_key: edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
        value: PropValue::EntityRef(10),
    });
    shared.scene_store.publish(store);

    // Publish a grabbable pose for panel Slot 900 at (0, 1.4, -1.5) facing +Z.
    if let Ok(mut world) = shared.world.lock() {
        world.entities.insert(
            900,
            EntityPose {
                x: 0.0,
                y: 1.4,
                z: -1.5,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                ..EntityPose::default()
            },
        );
    }
    if let Ok(mut defs) = shared.box_defs.lock() {
        let defs_mut = std::sync::Arc::make_mut(&mut *defs);
        defs_mut.grabbable.insert(900);
        defs_mut.half_extents.insert(900, 0.76);
    }

    let mut core = core_for_logic_tests();
    core.lens.state.visible = true;
    core.lens.state.shared_slot_entity_id = Some(900);
    core.lens.state.hierarchy_root_open = true;
    core.lens.state.selected_entity_id = Some(10);
    core.lens.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(0.0, 1.4, -1.5));

    let aim_at_board_uv = |hdr: &GpuPanelHeader, u: f32, v: f32| -> (glam::Vec3, glam::Quat) {
        let target = canvas_uv_to_world_pos(hdr, u, hdr.dimensions[1] - v, 0.0);
        let origin = target + glam::Vec3::Z;
        (origin, glam::Quat::IDENTITY)
    };

    let mut sample = XrInputSample {
        vr_active: true,
        should_render: true,
        head: (glam::Vec3::new(0.0, 1.6, 0.0), glam::Quat::IDENTITY),
        aim: [
            Some((glam::Vec3::new(-0.2, 1.4, -0.5), glam::Quat::IDENTITY)),
            Some((glam::Vec3::new(0.2, 1.4, -0.5), glam::Quat::IDENTITY)),
        ],
        ..Default::default()
    };

    // Frame 1: pack panel headers/prims cleanly.
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    let hdr = core.lens.headers[0];
    let box_hdr_b = comp_header_binding(1, COMP_HEADER_COLLAPSE);
    let box_hdr_prim = match core.lens.prims.iter().find(|p| p.binding_id == box_hdr_b) {
        Some(p) => *p,
        None => panic!("BoxMesh header prim missing in XR panel"),
    };
    let mr_spec = ComponentSpec::lookup(ComponentKind::MeshRenderer);
    let mesh_fi = match mr_spec
        .fields
        .iter()
        .position(|f| f.field_id == edit_field_id::MESH_RENDERER_MESH)
    {
        Some(i) => i as u16,
        None => panic!("MeshRenderer.Mesh field missing"),
    };
    let dst_b = comp_field_binding(0, mesh_fi, COMP_FIELD_SUB_PRIMARY);
    let dst_prim = match core.lens.prims.iter().find(|p| p.binding_id == dst_b) {
        Some(p) => *p,
        None => panic!("MeshRenderer.Mesh prim missing in XR panel"),
    };

    // Frame 2: Left hand aims at BoxMesh(101) header and presses Left Grip -> starts HeldRefGrab, suppresses panel Grab.
    let left_hdr_pose = aim_at_board_uv(
        &hdr,
        box_hdr_prim.rect[0] + box_hdr_prim.rect[2] * 0.5,
        box_hdr_prim.rect[1] + box_hdr_prim.rect[3] * 0.5,
    );
    sample.aim[0] = Some(left_hdr_pose);
    sample.grab = [1.0, 0.0];
    let draw_grab = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert!(
        core.held_grab.is_none(),
        "ref grab must suppress panel Grab"
    );
    assert_eq!(core.ref_grab_hand, Some(HandSide::Left));
    assert_eq!(
        core.lens.held_ref().map(|h| h.payload),
        Some(GrabbedRefPayload::Component {
            owner_entity_id: 10,
            component_id: 101,
            kind: ComponentKind::BoxMesh,
        })
    );
    assert!(
        draw_grab
            .laser_beams
            .iter()
            .flatten()
            .any(|b| b.cursor == LaserCursorKind::RefGrab),
        "holding ref grab must render RefGrab laser cursor"
    );

    // Frame 3: Left hand moves to MeshRenderer.Mesh while holding Grip and pulls Left Trigger -> emits SetComponentField(101).
    let left_dst_pose = aim_at_board_uv(
        &hdr,
        dst_prim.rect[0] + dst_prim.rect[2] * 0.5,
        dst_prim.rect[1] + dst_prim.rect[3] * 0.5,
    );
    sample.aim[0] = Some(left_dst_pose);
    sample.grab = [1.0, 0.0];
    sample.trigger = [1.0, 0.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    let queued: Vec<SpatialLensCommand> = match shared.spatial_lens_commands.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => panic!("spatial_lens_commands lock poisoned"),
    };
    assert!(
        queued.iter().any(|c| matches!(
            c,
            SpatialLensCommand::Action(InspectorAction::SetComponentField {
                entity_id: 10,
                component_id: 100,
                field_id,
                value: PropValue::ComponentRef(101),
            }) if *field_id == edit_field_id::MESH_RENDERER_MESH
        )),
        "expected SetComponentField(101) on Trigger interact, got {queued:?}"
    );
    assert!(
        core.lens.is_holding_ref(),
        "Trigger apply must keep Grip ref grab active"
    );

    // Frame 4: Release Left Grip while still pointing at MeshRenderer.Mesh -> clears ref grab without emitting another SetComponentField.
    sample.grab = [0.0, 0.0];
    sample.trigger = [0.0, 0.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, None);
    assert!(!core.lens.is_holding_ref());
    let queued_on_release: Vec<SpatialLensCommand> = match shared.spatial_lens_commands.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => panic!("spatial_lens_commands lock poisoned"),
    };
    assert!(
        !queued_on_release.iter().any(|c| matches!(
            c,
            SpatialLensCommand::Action(InspectorAction::SetComponentField { .. })
        )),
        "Grip release over reference field must NOT apply reference"
    );

    // Frame 5: Right hand Grip on panel margin falls through to normal shared panel Grab (entity 900).
    let right_margin_pose = aim_at_board_uv(&hdr, 4.0, 4.0);
    sample.aim[1] = Some(right_margin_pose);
    sample.grab = [0.0, 1.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, None);
    assert!(!core.lens.is_holding_ref());
    assert_eq!(
        core.held_grab.map(|g| (g.hand, g.entity_id)),
        Some((HandSide::Right, 900)),
        "panel margin Grip must still grab the shared inspector panel"
    );
}

#[test]
fn s906_xr_grip_drop_reparent_hierarchy_and_root() {
    use crate::spatial_lens::binding::encode_hierarchy_binding;
    use crate::spatial_lens::extract::{
        GrabbedRefPayload, InspectorAction, INSPECT_ACTION_REPARENT_ROOT,
    };
    use crate::spatial_lens::SpatialLensCommand;
    use alchemy_shared_sim::{CrdtOp, OpTimestamp, SceneStore};

    let shared = SharedState::new_for_test();
    let mut store = SceneStore::new();
    for (idx, (node, parent)) in [(10u32, None), (11, Some(10)), (20, None)]
        .into_iter()
        .enumerate()
    {
        let _ = store.apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp {
                lamport: (idx + 1) as u64,
                actor_id: 1,
            },
            node,
            parent,
        });
    }
    shared.scene_store.publish(store);

    let mut core = core_for_logic_tests();
    core.lens.state.visible = true;
    core.lens.state.hierarchy_root_open = true;
    core.lens.state.world_matrix = glam::Mat4::from_translation(glam::Vec3::new(0.0, 1.4, -1.5));

    let aim_at_board_uv = |hdr: &GpuPanelHeader, u: f32, v: f32| -> (glam::Vec3, glam::Quat) {
        let target = canvas_uv_to_world_pos(hdr, u, hdr.dimensions[1] - v, 0.0);
        let origin = target + glam::Vec3::Z;
        (origin, glam::Quat::IDENTITY)
    };

    let mut sample = XrInputSample {
        vr_active: true,
        should_render: true,
        head: (glam::Vec3::new(0.0, 1.6, 0.0), glam::Quat::IDENTITY),
        aim: [
            Some((glam::Vec3::new(-0.2, 1.4, -0.5), glam::Quat::IDENTITY)),
            Some((glam::Vec3::new(0.2, 1.4, -0.5), glam::Quat::IDENTITY)),
        ],
        ..Default::default()
    };

    // Frame 1: pack panel headers/prims.
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    let frame = crate::spatial_lens::FrameViewPair::new(
        shared.epoch.display_frame_snapshot(),
        shared.scene_store.load(),
    );
    let vis_idx_of = |core: &mut XrFrameCore, eid: u32| -> u32 {
        match core
            .lens
            .state
            .ensure_hierarchy_cache(&frame)
            .iter()
            .position(|r| r.entity_id == eid)
        {
            Some(i) => i as u32,
            None => panic!("entity {eid} missing in XR hierarchy"),
        }
    };
    let b_11 = encode_hierarchy_binding(vis_idx_of(&mut core, 11));
    let b_20 = encode_hierarchy_binding(vis_idx_of(&mut core, 20));
    let hdr = core.lens.headers[0];
    let prim_11 = match core.lens.prims.iter().find(|p| p.binding_id == b_11) {
        Some(p) => *p,
        None => panic!("row 11 prim missing in XR"),
    };
    let prim_20 = match core.lens.prims.iter().find(|p| p.binding_id == b_20) {
        Some(p) => *p,
        None => panic!("row 20 prim missing in XR"),
    };

    // Frame 2: Right Grip press on Entity 11 row -> holds Entity(11).
    let pose_11 = aim_at_board_uv(
        &hdr,
        prim_11.rect[0] + prim_11.rect[2] * 0.5,
        prim_11.rect[1] + prim_11.rect[3] * 0.5,
    );
    sample.aim[1] = Some(pose_11);
    sample.grab = [0.0, 1.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, Some(HandSide::Right));
    assert_eq!(
        core.lens.held_ref().map(|h| h.payload),
        Some(GrabbedRefPayload::Entity { entity_id: 11 })
    );

    // Frame 3: Aim Right hand at Entity 20 row and release Right Grip -> queues ReparentNode(11 -> 20).
    let pose_20 = aim_at_board_uv(
        &hdr,
        prim_20.rect[0] + prim_20.rect[2] * 0.5,
        prim_20.rect[1] + prim_20.rect[3] * 0.5,
    );
    sample.aim[1] = Some(pose_20);
    sample.grab = [0.0, 0.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, None);
    assert!(!core.lens.is_holding_ref());
    let queued: Vec<SpatialLensCommand> = match shared.spatial_lens_commands.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => panic!("spatial_lens_commands lock poisoned"),
    };
    assert!(
        queued.iter().any(|c| matches!(
            c,
            SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 20,
            })
        )),
        "expected XR Grip drop ReparentNode(11 -> 20), got {queued:?}"
    );

    // Frame 4: Left Grip press on Entity 11 row -> packs `* Root` drop rect.
    sample.aim[0] = Some(pose_11);
    sample.grab = [1.0, 0.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, Some(HandSide::Left));
    let hdr = core.lens.headers[0];
    let prim_root = match core
        .lens
        .prims
        .iter()
        .find(|p| p.binding_id == INSPECT_ACTION_REPARENT_ROOT)
    {
        Some(p) => *p,
        None => panic!("* Root drop prim missing in XR"),
    };

    // Frame 5: Left Grip release over `* Root` -> queues ReparentNode(11 -> 0).
    let pose_root = aim_at_board_uv(
        &hdr,
        prim_root.rect[0] + prim_root.rect[2] * 0.5,
        prim_root.rect[1] + prim_root.rect[3] * 0.5,
    );
    sample.aim[0] = Some(pose_root);
    sample.grab = [0.0, 0.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, None);
    let queued_root: Vec<SpatialLensCommand> = match shared.spatial_lens_commands.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => panic!("spatial_lens_commands lock poisoned"),
    };
    assert!(
        queued_root.iter().any(|c| matches!(
            c,
            SpatialLensCommand::Action(InspectorAction::ReparentNode {
                child_entity_id: 11,
                new_parent_entity_id: 0,
            })
        )),
        "expected XR Grip drop ReparentNode(11 -> 0), got {queued_root:?}"
    );

    // Frame 6: Dash interruption while holding Entity 11 over Entity 20 cancels without emitting ReparentNode.
    sample.aim[1] = Some(pose_11);
    sample.grab = [0.0, 1.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, Some(HandSide::Right));
    core.ui.state.open = true;
    sample.aim[1] = Some(pose_20);
    sample.grab = [0.0, 0.0];
    let _ = core.step(&sample, 1.0 / 90.0, &shared, None);
    assert_eq!(core.ref_grab_hand, None);
    assert!(!core.lens.is_holding_ref());
    let queued_interrupt: Vec<SpatialLensCommand> = match shared.spatial_lens_commands.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => panic!("spatial_lens_commands lock poisoned"),
    };
    assert!(
        !queued_interrupt.iter().any(|c| matches!(
            c,
            SpatialLensCommand::Action(InspectorAction::ReparentNode { .. })
        )),
        "Dash interruption must cancel ref grab without emitting ReparentNode, got {queued_interrupt:?}"
    );
}
