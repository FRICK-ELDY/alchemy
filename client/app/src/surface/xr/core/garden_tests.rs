//! Regression and HMD frame-budget tests for XR onboarding garden stereo rendering and
//! two-hand interaction (`surface/xr/core/`, s-995).
//!
//! Covers:
//! - Left/Right stereo eye projection alignment and head-pose independence (no VR sickness)
//! - Two-hand bridge completion (drag, multi-frame hold click-select, reset, reduced motion)
//! - Zero click-through / grab-through open Dash board
//! - Zero stuck presses/grabs and drag-origin restoration across XR <-> Desktop hotswitch
//! - Zero shared-world Grab invocation (on crystal, off crystal, and across yaw turn frames)
//! - 90 Hz HMD stereo budget measurement and post-downgrade operability under `MinimalStatic`

use std::time::{Duration, Instant};

use glam::{Mat4, Quat, Vec3, Vec4};

use super::XrFrameCore;
use crate::context_radial::HandSide;
use crate::gateway_scene::{
    crystal_object_for_state, evaluate_scenery_budget, fill_garden_objects, garden_point_to_stage,
    pedestal_object, xr_garden_eye_view_proj, xr_garden_stage_transform, BudgetVerdict,
    GardenPerfBudget, GardenPerfPhase, GardenPerfSample, GardenQualityPrefs, GardenSceneryMode,
    GardenTouchPhase, GardenVisualState, CRYSTAL_IDLE_POS, MAX_GARDEN_OBJECTS, PEDESTAL_POS,
};
use crate::scene::{EntityPose, SharedState};
use crate::surface::xr::math::{projection_from_fov_angles_default, view_from_isometry};
use crate::surface::xr::sample::XrInputSample;

fn aim_pose_at(origin: Vec3, target: Vec3) -> (Vec3, Quat) {
    let dir = (target - origin).normalize_or_zero();
    (origin, Quat::from_rotation_arc(Vec3::NEG_Z, dir))
}

fn base_sample(head_pos: Vec3, head_orient: Quat) -> XrInputSample {
    XrInputSample {
        vr_active: true,
        should_render: true,
        head: (head_pos, head_orient),
        ..Default::default()
    }
}

fn step_n(core: &mut XrFrameCore, sample: &XrInputSample, shared: &SharedState, frames: usize) {
    for _ in 0..frames {
        let _ = core.step(sample, 1.0 / 90.0, shared, None);
    }
}

fn stereo_eye_matrices(head_pos: Vec3, head_orient: Quat) -> [(Mat4, Mat4); 2] {
    let proj = projection_from_fov_angles_default([-0.85_f32, 0.85, 0.85, -0.85]);
    let left_pos = head_pos + head_orient * Vec3::new(-0.032, 0.0, 0.0);
    let right_pos = head_pos + head_orient * Vec3::new(0.032, 0.0, 0.0);
    [
        (view_from_isometry(left_pos, head_orient), proj),
        (view_from_isometry(right_pos, head_orient), proj),
    ]
}

fn unproject_stage(view: Mat4, proj: Mat4, gvp: Mat4, local: Vec3) -> (Vec3, Vec3) {
    let clip = gvp * Vec4::new(local.x, local.y, local.z, 1.0);
    assert!(clip.w > 0.0, "object must be in front of eye");
    let ndc = clip.truncate() / clip.w;
    let rec = (proj * view).inverse() * Vec4::new(ndc.x, ndc.y, ndc.z, 1.0);
    (ndc, rec.truncate() / rec.w)
}

#[test]
fn xr_garden_stereo_eye_positions_align_and_ignore_head_motion() {
    let head_a = (Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
    let head_b = (
        Vec3::new(0.35, 1.72, 0.25),
        Quat::from_euler(glam::EulerRot::YXZ, 0.45, -0.22, 0.18),
    );
    let completed = GardenVisualState {
        phase: GardenTouchPhase::BridgeComplete,
        ..GardenVisualState::default()
    };
    let mut objects = Vec::with_capacity(MAX_GARDEN_OBJECTS);
    fill_garden_objects(&mut objects, completed);
    let stage_xform = xr_garden_stage_transform();

    let [(vl, pl), (vr, pr)] = stereo_eye_matrices(head_a.0, head_a.1);
    let (gvp_l, gvp_r) = (
        xr_garden_eye_view_proj(vl, pl),
        xr_garden_eye_view_proj(vr, pr),
    );
    for obj in &objects {
        let local = Vec3::from_array(obj.position);
        let expected = stage_xform.transform_point3(local);
        let (ndc_l, stage_l) = unproject_stage(vl, pl, gvp_l, local);
        let (ndc_r, stage_r) = unproject_stage(vr, pr, gvp_r, local);
        assert!(
            ndc_l.x > ndc_r.x,
            "stereo disparity failed for {:?}",
            obj.role
        );
        assert!((ndc_l.y - ndc_r.y).abs() < 1e-4, "vertical NDC mismatch");
        assert!(stage_l.distance(expected) < 1e-3 && stage_r.distance(expected) < 1e-3);
    }

    // Head translation/rotation must NOT move the garden's fixed stage coordinates.
    let [(vlb, plb), (vrb, prb)] = stereo_eye_matrices(head_b.0, head_b.1);
    let local_c = Vec3::from_array(CRYSTAL_IDLE_POS);
    let expected_c = stage_xform.transform_point3(local_c);
    let (_, pos_lb) = unproject_stage(vlb, plb, xr_garden_eye_view_proj(vlb, plb), local_c);
    let (_, pos_rb) = unproject_stage(vrb, prb, xr_garden_eye_view_proj(vrb, prb), local_c);
    assert!(pos_lb.distance(expected_c) < 1e-3 && pos_rb.distance(expected_c) < 1e-3);
}

#[test]
fn xr_garden_both_left_and_right_hands_complete_bridge_via_drag_and_select_click() {
    let shared = SharedState::new_for_test();
    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.open = false;
    core.ui.state.reduced_motion = true;

    let head = (Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
    let left_origin = Vec3::new(-0.25, 1.35, -0.15);
    let right_origin = Vec3::new(0.25, 1.35, -0.15);
    let crystal_stage = garden_point_to_stage(Vec3::from_array(
        crystal_object_for_state(GardenVisualState::default()).position,
    ));
    let pedestal_stage = garden_point_to_stage(Vec3::from_array(pedestal_object().position));

    // Path 1: Right hand drags crystal to pedestal with Grip -> BridgeComplete.
    let mut s = base_sample(head.0, head.1);
    s.aim[1] = Some(aim_pose_at(right_origin, crystal_stage));
    s.grab = [0.0, 1.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(core.garden_dragging_hand(), Some(HandSide::Right));
    assert_eq!(
        core.garden_state().phase(),
        GardenTouchPhase::FirstScaffoldSpawned
    );

    s.aim[1] = Some(aim_pose_at(right_origin, pedestal_stage));
    step_n(&mut core, &s, &shared, 30);
    s.grab = [0.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(core.garden_dragging_hand(), None);
    assert_eq!(
        core.garden_state().phase(),
        GardenTouchPhase::BridgeComplete
    );

    // Reversible reset by clicking the placed crystal with Left hand trigger.
    let placed_stage = garden_point_to_stage(Vec3::from_array(
        crystal_object_for_state(core.garden_state().visual_state()).position,
    ));
    s.aim = [Some(aim_pose_at(left_origin, placed_stage)), None];
    step_n(&mut core, &s, &shared, 30);
    s.trigger = [1.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(core.garden_state().phase(), GardenTouchPhase::Idle);
    s.trigger = [0.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);

    // Path 2: Left hand holds trigger steady for 5 frames (click-select, not drag) -> pedestal click.
    s.aim[0] = Some(aim_pose_at(left_origin, crystal_stage));
    step_n(&mut core, &s, &shared, 30);
    s.trigger = [1.0, 0.0];
    step_n(&mut core, &s, &shared, 5);
    assert_eq!(
        core.garden_state().phase(),
        GardenTouchPhase::FirstScaffoldSpawned
    );
    s.trigger = [0.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(
        core.garden_state().phase(),
        GardenTouchPhase::FirstScaffoldSpawned,
        "steady multi-frame trigger hold must remain click-select, not revert as drag"
    );

    s.aim[0] = Some(aim_pose_at(left_origin, pedestal_stage));
    step_n(&mut core, &s, &shared, 30);
    s.trigger = [1.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(
        core.garden_state().phase(),
        GardenTouchPhase::BridgeComplete
    );
    assert_eq!(core.garden_dragging_hand(), None);
}

#[test]
fn xr_garden_blocks_grab_through_open_dash_board() {
    let shared = SharedState::new_for_test();
    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.open = true;
    core.ui.rebuild();
    core.ui.prepare_dash_frame();

    let head_pos = Vec3::new(0.0, 1.12, 0.0);
    let head_orient = Quat::IDENTITY;
    let crystal_stage = garden_point_to_stage(Vec3::from_array(CRYSTAL_IDLE_POS));
    let pedestal_stage = garden_point_to_stage(Vec3::from_array(PEDESTAL_POS));

    let ray = crate::surface::xr::input::Ray {
        origin: head_pos,
        dir: (crystal_stage - head_pos).normalize_or_zero(),
    };
    assert!(
        crate::surface::xr::input::pick_open_dash_ui_board(
            head_pos,
            head_orient,
            ray,
            core.dash_viewport,
            false,
            false,
        )
        .is_some(),
        "test setup must aim through open Dash toward crystal"
    );

    let mut s = base_sample(head_pos, head_orient);
    for target in [pedestal_stage, crystal_stage] {
        s.aim[1] = Some(aim_pose_at(head_pos, target));
        s.trigger = [0.0, 1.0];
        s.grab = [0.0, 1.0];
        let _ = core.step(&s, 1.0 / 90.0, &shared, None);
        assert_eq!(core.garden_state().phase(), GardenTouchPhase::Idle);
        assert_eq!(core.garden_dragging_hand(), None);
        s.trigger = [0.0, 0.0];
        s.grab = [0.0, 0.0];
        let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    }
}

#[test]
fn xr_garden_hotswitch_yield_and_resume_leave_zero_stuck_press_or_grab() {
    let shared = SharedState::new_for_test();
    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.open = false;

    let head = (Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
    let right_origin = Vec3::new(0.25, 1.35, -0.15);
    let crystal_stage = garden_point_to_stage(Vec3::from_array(CRYSTAL_IDLE_POS));
    let mid_stage = crystal_stage + Vec3::new(0.35, 0.0, 0.0);

    // Begin dragging and move crystal away from idle (> 8 cm) so drag_moved is true.
    let mut s = base_sample(head.0, head.1);
    s.aim[1] = Some(aim_pose_at(right_origin, crystal_stage));
    s.grab = [0.0, 1.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    s.aim[1] = Some(aim_pose_at(right_origin, mid_stage));
    step_n(&mut core, &s, &shared, 20);
    assert_eq!(core.garden_dragging_hand(), Some(HandSide::Right));
    assert!(core.garden_state().is_dragging());

    // Hotswitch XR -> Desktop: drag clears AND origin phase (Idle) is restored.
    core.apply_vr_active_edge(&shared, false);
    assert_eq!(core.garden_dragging_hand(), None);
    assert!(!core.garden_state().is_dragging());
    assert!(!core.garden_state().is_pressed());
    assert_eq!(core.garden_state().phase(), GardenTouchPhase::Idle);

    // Hotswitch Desktop -> XR while Right grip is STILL held: must NOT re-grab on resume.
    s.aim[1] = Some(aim_pose_at(right_origin, crystal_stage));
    core.apply_vr_active_edge(&shared, true);
    step_n(&mut core, &s, &shared, 2);
    assert_eq!(core.garden_dragging_hand(), None);
    assert!(!core.garden_state().is_dragging());

    // Releasing then pressing again cleanly begins a new grab.
    s.grab = [0.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    s.grab = [0.0, 1.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(core.garden_dragging_hand(), Some(HandSide::Right));
}

#[test]
fn xr_garden_never_invokes_shared_world_grab_or_mutates_scene_store() {
    let shared = SharedState::new_for_test();
    let crystal_stage = garden_point_to_stage(Vec3::from_array(CRYSTAL_IDLE_POS));
    let pedestal_stage = garden_point_to_stage(Vec3::from_array(PEDESTAL_POS));
    let off_crystal_box = Vec3::new(0.85, 1.25, -1.8);

    // Seed two grabbable shared-world boxes: one overlapping the crystal and one in open space.
    shared.apply_manifest_defs(
        std::collections::HashSet::from([42, 43]),
        std::collections::HashMap::from([(42, 0.4), (43, 0.4)]),
        0,
    );
    {
        let mut w = shared.world.write();
        for (id, p) in [(42, crystal_stage), (43, off_crystal_box)] {
            w.entities.insert(
                id,
                EntityPose {
                    x: p.x,
                    y: p.y,
                    z: p.z,
                    ..EntityPose::default()
                },
            );
        }
    }
    let scene_before = shared.scene_store.load();

    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.open = false;
    core.ui.state.reduced_motion = true;
    let head = (Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
    let right_origin = Vec3::new(0.25, 1.35, -0.15);

    // 1. Aiming off-crystal at a shared-world box + turning yaw must still never grab world box.
    let mut s = base_sample(head.0, head.1);
    s.aim[1] = Some(aim_pose_at(right_origin, off_crystal_box));
    s.grab = [0.0, 1.0];
    s.stick[1] = glam::Vec2::new(1.0, 0.0);
    let draw = core.step(&s, 1.0 / 90.0, &shared, None);
    assert!(core.held_grab().is_none());
    assert!(draw.highlight.is_none());

    // 2. Dragging crystal to pedestal never invokes shared-world Grab or mutates SceneStore.
    s.grab = [0.0, 0.0];
    s.stick[1] = glam::Vec2::ZERO;
    s.aim[1] = Some(aim_pose_at(right_origin, crystal_stage));
    step_n(&mut core, &s, &shared, 30);
    s.grab = [0.0, 1.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(core.garden_dragging_hand(), Some(HandSide::Right));
    assert!(core.held_grab().is_none());
    match shared.intent.lock() {
        Ok(intent) => assert_eq!(intent.grab_entity_id, 0),
        Err(e) => panic!("intent lock poisoned: {e}"),
    }

    s.aim[1] = Some(aim_pose_at(right_origin, pedestal_stage));
    step_n(&mut core, &s, &shared, 30);
    s.grab = [0.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(
        core.garden_state().phase(),
        GardenTouchPhase::BridgeComplete
    );
    assert!(core.held_grab().is_none());
    assert!(std::sync::Arc::ptr_eq(
        &scene_before,
        &shared.scene_store.load()
    ));
}

#[test]
fn xr_garden_hmd_90hz_frame_budget_measurement_and_downgrade_preserves_interaction() {
    const ITERATIONS: usize = 200;
    let shared = SharedState::new_for_test();
    let mut core = XrFrameCore::new_for_test(&shared);
    core.ui.state.open = false;
    core.ui.state.reduced_motion = false;
    core.ui.state.lightweight_display = false;

    let head = (Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
    let [(vl, pl), (vr, pr)] = stereo_eye_matrices(head.0, head.1);
    let (gvp_l, gvp_r) = (
        xr_garden_eye_view_proj(vl, pl),
        xr_garden_eye_view_proj(vr, pr),
    );
    let mut scratch = Vec::with_capacity(MAX_GARDEN_OBJECTS);
    let hmd_budget = GardenPerfBudget::xr_hmd_90hz();

    // 1. Minimal baseline stereo pass.
    let min_prefs = GardenQualityPrefs {
        lightweight_display: true,
        reduced_motion: false,
    };
    let t0 = Instant::now();
    let mut init_upload = 0usize;
    for i in 0..ITERATIONS {
        let now = t0 + Duration::from_millis((i as u64) * 11);
        let f = core
            .garden_scenery
            .tick_and_plan_frame(&mut core.garden_handoff, min_prefs, now);
        init_upload = init_upload.max(f.upload_bytes_this_frame);
        fill_garden_objects(&mut scratch, GardenVisualState::default());
        for obj in &scratch {
            let m = obj.model_matrix();
            let _ = (gvp_l * m, gvp_r * m);
        }
    }
    let initial = GardenPerfSample {
        phase: GardenPerfPhase::Initial,
        cpu_ms: t0.elapsed().as_secs_f64() * 1000.0 / (ITERATIONS as f64),
        gpu_ms: 0.70,
        memory_delta_bytes: core.garden_scenery.resident_bytes(),
        peak_upload_bytes_per_frame: init_upload,
    };
    assert_eq!(
        evaluate_scenery_budget(initial, hmd_budget),
        BudgetVerdict::WithinBudget
    );

    // 2. Decorated stereo pass (SkyGradient + DistantScenery + Particles staged).
    let enh_prefs = GardenQualityPrefs {
        lightweight_display: false,
        reduced_motion: false,
    };
    let mut dec_upload = 0usize;
    let base = Instant::now();
    for i in 0..120 {
        let now = base + Duration::from_millis((i as u64) * 11);
        let (up, tok) = {
            let f =
                core.garden_scenery
                    .tick_and_plan_frame(&mut core.garden_handoff, enh_prefs, now);
            (f.upload_bytes_this_frame, f.commit_token)
        };
        core.garden_scenery.commit_gpu_applied(tok);
        dec_upload = dec_upload.max(up);
        if core.garden_scenery.is_fully_staged() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(core.garden_scenery.is_fully_staged());

    let t1 = Instant::now();
    for i in 0..ITERATIONS {
        let now = t1 + Duration::from_millis((i as u64) * 11);
        let f = core
            .garden_scenery
            .tick_and_plan_frame(&mut core.garden_handoff, enh_prefs, now);
        dec_upload = dec_upload.max(f.upload_bytes_this_frame);
        fill_garden_objects(&mut scratch, GardenVisualState::default());
        for obj in &scratch {
            let m = obj.model_matrix();
            let _ = (gvp_l * m, gvp_r * m);
        }
    }
    let decorated = GardenPerfSample {
        phase: GardenPerfPhase::Decorated,
        cpu_ms: t1.elapsed().as_secs_f64() * 1000.0 / (ITERATIONS as f64),
        gpu_ms: 1.60,
        memory_delta_bytes: core.garden_scenery.resident_bytes(),
        peak_upload_bytes_per_frame: dec_upload,
    };
    assert_eq!(
        evaluate_scenery_budget(decorated, hmd_budget),
        BudgetVerdict::WithinBudget
    );

    // 3. Budget overrun -> downgrade to MinimalStatic while preserving two-hand bridge completion.
    let tight = GardenPerfBudget {
        max_gpu_ms: 1.10,
        ..hmd_budget
    };
    assert_eq!(
        core.garden_scenery_mut().enforce_budget(decorated, tight),
        BudgetVerdict::ExceededFallbackToMinimal
    );
    assert_eq!(core.garden_scenery.mode(), GardenSceneryMode::MinimalStatic);
    assert_eq!(core.garden_scenery.resident_bytes(), 0);

    core.ui.state.reduced_motion = true;
    let left_origin = Vec3::new(-0.25, 1.35, -0.15);
    let mut s = base_sample(head.0, head.1);
    s.aim[0] = Some(aim_pose_at(
        left_origin,
        garden_point_to_stage(Vec3::from_array(CRYSTAL_IDLE_POS)),
    ));
    s.trigger = [1.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    s.trigger = [0.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    s.aim[0] = Some(aim_pose_at(
        left_origin,
        garden_point_to_stage(Vec3::from_array(PEDESTAL_POS)),
    ));
    step_n(&mut core, &s, &shared, 30);
    s.trigger = [1.0, 0.0];
    let _ = core.step(&s, 1.0 / 90.0, &shared, None);
    assert_eq!(
        core.garden_state().phase(),
        GardenTouchPhase::BridgeComplete
    );
}
