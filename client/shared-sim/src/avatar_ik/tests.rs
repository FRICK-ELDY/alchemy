//! Unit and property-style tests for `shared-sim::avatar_ik` (s-1151).

use glam::{Quat, Vec3};

use super::*;

struct TestHarness {
    profile: HumanoidRigProfile,
    cal: IkCalibration,
    cfg: IkSafetyConfig,
    state: AvatarIkState,
    scratch: IkScratch,
    pose: HumanoidPoseSoA,
}

impl TestHarness {
    fn new(profile: HumanoidRigProfile) -> Self {
        Self {
            profile,
            cal: IkCalibration::default(),
            cfg: IkSafetyConfig::default(),
            state: AvatarIkState::new(),
            scratch: IkScratch::new(),
            pose: HumanoidPoseSoA::identity(),
        }
    }

    fn step(&mut self, inp: &IkInput, dt: f32) -> IkSolveOutcome {
        solve_humanoid_ik(
            &self.profile,
            &self.cal,
            inp,
            &self.cfg,
            dt,
            &mut self.state,
            &mut self.scratch,
            &mut self.pose,
        )
    }
}

fn assert_pose_finite_and_normalized(pose: &HumanoidPoseSoA) {
    assert!(
        pose.hips_local_pos.is_finite(),
        "hips_local_pos non-finite: {:?}",
        pose.hips_local_pos
    );
    for (idx, q) in pose.local_rotations.iter().enumerate() {
        assert!(q.is_finite(), "bone {idx} non-finite: {q:?}");
        assert!(q.is_normalized(), "bone {idx} unnormalized: {q:?}");
    }
}

fn vr_input(head_pos: Vec3, head_rot: Quat, lh: Vec3, rh: Vec3) -> IkInput {
    IkInput {
        mode: IkMode::VrThreePoint,
        root_pos: Vec3::new(head_pos.x, 0.0, head_pos.z),
        root_rot: Quat::IDENTITY,
        head: IkPoseTarget::new(head_pos, head_rot),
        left_hand: Some(IkPoseTarget::new(lh, Quat::IDENTITY)),
        right_hand: Some(IkPoseTarget::new(rh, Quat::IDENTITY)),
        trackers: FullBodyTrackers::default(),
        floor_y: 0.0,
        grounded: true,
        look_dir: None,
        user_scale: 1.0,
    }
}

fn desktop_input(root_pos: Vec3, yaw: f32, look_dir: Option<Vec3>) -> IkInput {
    let rot = Quat::from_rotation_y(-yaw);
    IkInput {
        mode: IkMode::Desktop,
        root_pos,
        root_rot: rot,
        head: IkPoseTarget::new(root_pos + Vec3::new(0.0, 1.6, 0.0), rot),
        left_hand: None,
        right_hand: None,
        trackers: FullBodyTrackers::default(),
        floor_y: root_pos.y,
        grounded: true,
        look_dir,
        user_scale: 1.0,
    }
}

#[test]
fn bone_taxonomy_has_55_unique_dense_indices() {
    assert_eq!(HUMANOID_BONE_COUNT, 55);
    assert_eq!(ALL_IK_BONES.len(), 55);
    for (i, bone) in ALL_IK_BONES.iter().enumerate() {
        assert_eq!(bone.index(), i);
    }
}

#[test]
fn vr_three_point_crouch_and_in_place_yaw_preserve_root_frame() {
    let mut h = TestHarness::new(HumanoidRigProfile::default_humanoid());
    let stand = vr_input(
        Vec3::new(0.0, 1.60, 0.0),
        Quat::IDENTITY,
        Vec3::new(-0.35, 1.15, -0.25),
        Vec3::new(0.35, 1.15, -0.25),
    );
    assert!(matches!(
        h.step(&stand, 1.0 / 60.0),
        IkSolveOutcome::SnappedTeleport { .. }
    ));
    assert_pose_finite_and_normalized(&h.pose);
    let stand_hips_y = h.pose.hips_local_pos.y;

    let crouch = vr_input(
        Vec3::new(0.0, 1.05, 0.0),
        Quat::IDENTITY,
        Vec3::new(-0.35, 0.80, -0.30),
        Vec3::new(0.35, 0.80, -0.30),
    );
    assert!(matches!(
        h.step(&crouch, 1.0 / 60.0),
        IkSolveOutcome::Solved { .. }
    ));
    assert_pose_finite_and_normalized(&h.pose);
    assert!(h.pose.hips_local_pos.y < stand_hips_y - 0.15);

    // Turning 90 deg right while root_rot stays IDENTITY must rotate Hips in root space.
    let turned = vr_input(
        Vec3::new(0.0, 1.60, 0.0),
        Quat::from_rotation_y(-core::f32::consts::FRAC_PI_2),
        Vec3::new(0.25, 1.15, -0.35),
        Vec3::new(0.25, 1.15, 0.35),
    );
    for _ in 0..30 {
        let _ = h.step(&turned, 1.0 / 60.0);
    }
    let hips_fwd = h.pose.rotation(IkBone::Hips) * Vec3::NEG_Z;
    assert!(
        hips_fwd.x > 0.7,
        "Hips should follow 90-deg right turn relative to root_rot: fwd={hips_fwd:?}"
    );
}

#[test]
fn optional_chest_neck_and_shoulder_absence_folds_rotations_consistently() {
    let full = HumanoidRigProfile::default_humanoid();
    let mut minimal = full.clone();
    minimal.bone_present[IkBone::Chest.index()] = false;
    minimal.bone_present[IkBone::UpperChest.index()] = false;
    minimal.bone_present[IkBone::Neck.index()] = false;
    minimal.bone_present[IkBone::LeftShoulder.index()] = false;
    minimal.bone_present[IkBone::RightShoulder.index()] = false;

    let inp = vr_input(
        Vec3::new(0.0, 1.52, -0.10),
        Quat::from_euler(glam::EulerRot::YXZ, 0.35, -0.25, 0.1),
        Vec3::new(-0.30, 1.75, -0.20),
        Vec3::new(0.30, 1.75, -0.20),
    );

    let mut hf = TestHarness::new(full);
    let mut hm = TestHarness::new(minimal);
    let _ = hf.step(&inp, 1.0 / 60.0);
    let _ = hm.step(&inp, 1.0 / 60.0);

    // Cumulative world rotation from Hips -> Head must match whether Chest/Neck exist or not.
    let full_head_w = hf.pose.rotation(IkBone::Hips)
        * hf.pose.rotation(IkBone::Spine)
        * hf.pose.rotation(IkBone::Chest)
        * hf.pose.rotation(IkBone::Neck)
        * hf.pose.rotation(IkBone::Head);
    let min_head_w = hm.pose.rotation(IkBone::Hips)
        * hm.pose.rotation(IkBone::Spine)
        * hm.pose.rotation(IkBone::Head);
    assert!(
        full_head_w.dot(min_head_w).abs() > 0.999,
        "missing Chest/Neck should fold into Spine/Head: dot={}",
        full_head_w.dot(min_head_w)
    );

    // Cumulative world rotation for raised LeftUpperArm must match without LeftShoulder.
    let full_arm_w = hf.pose.rotation(IkBone::Hips)
        * hf.pose.rotation(IkBone::Spine)
        * hf.pose.rotation(IkBone::Chest)
        * hf.pose.rotation(IkBone::LeftShoulder)
        * hf.pose.rotation(IkBone::LeftUpperArm);
    let min_arm_w = hm.pose.rotation(IkBone::Hips)
        * hm.pose.rotation(IkBone::Spine)
        * hm.pose.rotation(IkBone::LeftUpperArm);
    assert!(
        full_arm_w.dot(min_arm_w).abs() > 0.999,
        "missing LeftShoulder must not shift LeftUpperArm: dot={}",
        full_arm_w.dot(min_arm_w)
    );
}

#[test]
fn unreachable_targets_clamp_cleanly_without_nan_or_stretch() {
    let (l1, l2) = (0.28_f32, 0.26_f32);
    for target in [
        Vec3::new(100.0, 50.0, -80.0),
        Vec3::ZERO,
        Vec3::new(1e-7, 0.0, 0.0),
        Vec3::new(0.0, -50.0, 0.0),
        Vec3::new(-50.0, 0.0, 0.0),
    ] {
        let res = solve_two_bone_ik(
            Vec3::ZERO,
            target,
            l1,
            l2,
            Vec3::NEG_X,
            Vec3::new(-0.3, -0.3, 0.9),
            Vec3::Z,
        );
        assert!(res.upper_rot.is_finite() && res.upper_rot.is_normalized());
        assert!(res.lower_rot.is_finite() && res.lower_rot.is_normalized());
        assert!(res.mid_pos.is_finite() && res.end_pos.is_finite());
        assert!(res.end_pos.length() <= l1 + l2 + 1e-3);
    }
}

#[test]
fn knee_and_elbow_prevent_hyperextension_and_sudden_pole_flip() {
    let hip = Vec3::new(0.0, 0.94, 0.0);
    let foot = Vec3::new(0.0, 0.45, 0.0);
    let res = solve_two_bone_ik(hip, foot, 0.42, 0.42, Vec3::NEG_Y, Vec3::NEG_Z, Vec3::NEG_Z);
    assert!(res.mid_pos.z < hip.z, "knee must bend forward (-Z)");

    let inverted = solve_two_bone_ik(hip, foot, 0.42, 0.42, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z);
    assert!(
        inverted.stabilized_pole.dot(Vec3::NEG_Z) > 0.0,
        "pole hysteresis must resist instant 180-deg flip"
    );
}

#[test]
fn nan_inf_extreme_coords_and_zero_length_bones_fail_closed() {
    let bad_world = [Some(Vec3::new(f32::NAN, 0.0, 0.0)); HUMANOID_BONE_COUNT];
    let bad_local = [Vec3::ZERO; HUMANOID_BONE_COUNT];
    let bad_rot = [Quat::from_xyzw(f32::NAN, 0.0, 0.0, 0.0); HUMANOID_BONE_COUNT];
    let profile = HumanoidRigProfile::from_rest_world_positions(&bad_world, &bad_local, &bad_rot);
    assert!(profile.upper_arm_len >= MIN_BONE_LENGTH_M);
    assert!(profile.upper_leg_len >= MIN_BONE_LENGTH_M);

    let mut h = TestHarness::new(profile);
    h.cal = IkCalibration::calibrate(&h.profile, f32::NAN, Some(-10.0));
    assert!(h.cal.scale_uniform.is_finite() && h.cal.scale_uniform >= MIN_AVATAR_SCALE);

    let good = desktop_input(Vec3::ZERO, 0.0, None);
    let _ = h.step(&good, 1.0 / 60.0);
    let saved = h.pose;

    for hostile in [
        Vec3::new(f32::NAN, 1.6, 0.0),
        Vec3::new(f32::INFINITY, 1.6, 0.0),
        Vec3::new(1e9, 1.6, 0.0),
    ] {
        let mut bad_in = good;
        bad_in.head.position = hostile;
        assert_eq!(
            h.step(&bad_in, f32::NAN),
            IkSolveOutcome::QuarantinedFallback
        );
        assert_eq!(h.pose, saved);
        assert_pose_finite_and_normalized(&h.pose);
    }
}

#[test]
fn teleport_snaps_locomotion_history_cleanly() {
    let mut h = TestHarness::new(HumanoidRigProfile::default_humanoid());
    for step in 0..20 {
        let inp = desktop_input(
            Vec3::new(0.0, 0.0, -(step as f32) * 0.05),
            0.0,
            Some(Vec3::NEG_Z),
        );
        let _ = h.step(&inp, 1.0 / 60.0);
    }
    assert!(h.state.walk_weight > 0.2);

    let far = desktop_input(Vec3::new(50.0, 0.0, 0.0), 0.0, Some(Vec3::NEG_Z));
    assert!(matches!(
        h.step(&far, 1.0 / 60.0),
        IkSolveOutcome::SnappedTeleport { .. }
    ));
    assert_eq!(h.state.smoothed_velocity, Vec3::ZERO);
    assert_eq!(h.state.walk_weight, 0.0);
    assert_pose_finite_and_normalized(&h.pose);
}

#[test]
fn iteration_budget_hard_cap_is_always_respected() {
    let mut h = TestHarness::new(HumanoidRigProfile::default_humanoid());
    let inp = vr_input(
        Vec3::new(0.0, 1.35, -0.25),
        Quat::IDENTITY,
        Vec3::new(-0.4, 1.2, -0.4),
        Vec3::new(0.4, 1.2, -0.4),
    );
    for raw_cap in [0u8, 1, 2, 4, 8, 50, 255] {
        h.cfg.max_iterations = raw_cap;
        let expected_max = h.cfg.effective_max_iterations();
        assert!((1..=MAX_IK_ITERATIONS).contains(&expected_max));
        match h.step(&inp, 1.0 / 60.0) {
            IkSolveOutcome::Solved { iterations_used }
            | IkSolveOutcome::SnappedTeleport { iterations_used } => {
                assert!(iterations_used >= 1 && iterations_used <= expected_max);
            }
            IkSolveOutcome::QuarantinedFallback => panic!("valid input must not quarantine"),
        }
    }
}

#[test]
fn full_body_trackers_blend_and_fallback_gracefully() {
    let mut h = TestHarness::new(HumanoidRigProfile::default_humanoid());
    let base = vr_input(
        Vec3::new(0.0, 1.60, 0.0),
        Quat::IDENTITY,
        Vec3::new(-0.35, 1.20, -0.25),
        Vec3::new(0.35, 1.20, -0.25),
    );
    let _ = h.step(&base, 1.0 / 60.0);
    let pose_3pt = h.pose;

    let mut fbt = base;
    fbt.mode = IkMode::VrFullBody;
    fbt.trackers = FullBodyTrackers {
        pelvis: Some(IkPoseTarget::new(
            Vec3::new(0.0, 0.88, 0.05),
            Quat::from_rotation_y(0.2),
        )),
        chest: Some(IkPoseTarget::new(
            Vec3::new(0.0, 1.28, 0.0),
            Quat::from_rotation_x(-0.1),
        )),
        left_foot: Some(IkPoseTarget::new(
            Vec3::new(-0.15, 0.30, -0.25),
            Quat::IDENTITY,
        )),
        right_foot: None,
        left_elbow_hint: Some(Vec3::new(-0.55, 1.10, 0.15)),
        right_elbow_hint: None,
        left_knee_hint: Some(Vec3::new(-0.15, 0.65, -0.45)),
        right_knee_hint: None,
    };
    let _ = h.step(&fbt, 1.0 / 60.0);
    assert_pose_finite_and_normalized(&h.pose);
    assert_ne!(
        pose_3pt.rotation(IkBone::LeftUpperLeg),
        h.pose.rotation(IkBone::LeftUpperLeg)
    );
}

#[test]
fn property_randomized_inputs_always_yield_finite_normalized_55_bones() {
    let profile = HumanoidRigProfile::default_humanoid();
    let mut h = TestHarness::new(profile);
    h.cal = IkCalibration::calibrate(&h.profile, 1.75, Some(1.70));

    let mut seed: u64 = 0x5EED_1151_CAFE_BABE;
    let mut next_f32 = || -> f32 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (((seed >> 40) as u32) as f32 / ((1u32 << 24) as f32)) * 2.0 - 1.0
    };

    for step in 0..200 {
        let mode = match step % 3 {
            0 => IkMode::Desktop,
            1 => IkMode::VrThreePoint,
            _ => IkMode::VrFullBody,
        };
        let (rx, rz) = (next_f32() * 5.0, next_f32() * 5.0);
        let hy = 0.6 + (next_f32() * 0.5 + 0.5) * 1.4;
        let dt = (next_f32() * 0.5 + 0.5) * 0.1;
        let inp = IkInput {
            mode,
            root_pos: Vec3::new(rx, 0.0, rz),
            root_rot: Quat::from_rotation_y(next_f32() * core::f32::consts::PI),
            head: IkPoseTarget::new(
                Vec3::new(rx + next_f32() * 0.3, hy, rz + next_f32() * 0.3),
                Quat::from_euler(
                    glam::EulerRot::YXZ,
                    next_f32() * 3.0,
                    next_f32() * 1.2,
                    next_f32() * 0.5,
                ),
            ),
            left_hand: Some(IkPoseTarget::new(
                Vec3::new(
                    rx + next_f32() * 1.5,
                    hy - 0.4 + next_f32() * 0.8,
                    rz + next_f32() * 1.5,
                ),
                Quat::IDENTITY,
            )),
            right_hand: Some(IkPoseTarget::new(
                Vec3::new(
                    rx + next_f32() * 1.5,
                    hy - 0.4 + next_f32() * 0.8,
                    rz + next_f32() * 1.5,
                ),
                Quat::IDENTITY,
            )),
            trackers: FullBodyTrackers::default(),
            floor_y: 0.0,
            grounded: step % 5 != 0,
            look_dir: Some(Vec3::new(next_f32(), next_f32() * 0.5, -1.0)),
            user_scale: 0.5 + (next_f32() * 0.5 + 0.5) * 2.0,
        };
        let _ = h.step(&inp, dt);
        assert_pose_finite_and_normalized(&h.pose);
    }
}

#[test]
fn ik_solver_consumes_zero_scene_store_and_sim_arena_slots() {
    let store = crate::scene_store::SceneStore::new();
    let arena = crate::sim_arena::SimArena::with_slots(64);
    let (slots_before, comps_before, arena_before) =
        (store.len(), store.component_count(), arena.slot_count());

    let mut h = TestHarness::new(HumanoidRigProfile::default_humanoid());
    let inp = vr_input(
        Vec3::new(0.0, 1.6, 0.0),
        Quat::IDENTITY,
        Vec3::new(-0.3, 1.1, -0.2),
        Vec3::new(0.3, 1.1, -0.2),
    );
    let _ = h.step(&inp, 1.0 / 60.0);
    assert_eq!(store.len(), slots_before);
    assert_eq!(store.component_count(), comps_before);
    assert_eq!(arena.slot_count(), arena_before);
}
