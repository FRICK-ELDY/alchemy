use glam::{Mat4, Quat, Vec3};

use crate::scene::pose_uniforms::{CameraLook, EntityPose};

use super::*;

fn sample_input(offset_x: f32) -> AvatarAnchorInput {
    AvatarAnchorInput {
        root: [offset_x, 1.15, 0.0],
        head: [offset_x, 1.60, 0.0],
        left_hand: [offset_x - 0.28, 1.15, -0.22],
        right_hand: [offset_x + 0.28, 1.15, -0.22],
    }
}

#[test]
fn pool_creates_steps_and_exports_segments_without_steady_alloc() -> Result<(), &'static str> {
    let mut pool = AvatarRigPool::new();
    let mut segments = Vec::with_capacity(256);

    pool.begin_frame();
    assert_eq!(
        pool.upsert_and_step(101, true, sample_input(0.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    assert_eq!(
        pool.upsert_and_step(202, false, sample_input(2.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    assert_eq!(pool.prune_unseen(), 0);
    assert_eq!(pool.active_avatar_count(), 2);
    assert_eq!(pool.total_bone_count(), DEFAULT_AVATAR_RIG_BONE_COUNT * 2);

    collect_bone_segments(&pool, &mut segments);
    let initial_cap = segments.capacity();
    assert!(!segments.is_empty());

    // Steady-state frames: move anchors gently and verify XPBD updates + zero Vec reallocation.
    for frame in 1..=30 {
        let sway = (frame as f32 * 0.1).sin() * 0.25;
        pool.begin_frame();
        assert_eq!(
            pool.upsert_and_step(101, true, sample_input(sway), 1.0 / 60.0),
            AvatarRigStepOutcome::Stepped
        );
        assert_eq!(
            pool.upsert_and_step(202, false, sample_input(2.0 + sway), 1.0 / 60.0),
            AvatarRigStepOutcome::Stepped
        );
        assert_eq!(pool.prune_unseen(), 0);
        collect_bone_segments(&pool, &mut segments);
        assert_eq!(
            segments.capacity(),
            initial_cap,
            "steady-state segment export must not reallocate"
        );
    }

    let rig = pool.rig_for(101).ok_or("local rig missing")?;
    for i in 0..rig.bone_count() {
        let p = rig.pos(i).ok_or("pos missing")?;
        assert!(
            p.iter().all(|v| v.is_finite()),
            "bone {i} non-finite: {p:?}"
        );
    }
    Ok(())
}

#[test]
fn pool_enforces_avatar_cap_and_total_bone_cap_fail_closed() {
    // 1. Avatar count cap
    let mut cap_pool = AvatarRigPool::with_limits(2, 10_000, 3.0);
    cap_pool.begin_frame();
    assert_eq!(
        cap_pool.upsert_and_step(1, true, sample_input(0.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    assert_eq!(
        cap_pool.upsert_and_step(2, false, sample_input(1.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    assert_eq!(
        cap_pool.upsert_and_step(3, false, sample_input(2.0), 1.0 / 60.0),
        AvatarRigStepOutcome::SkippedAvatarCap
    );
    assert_eq!(cap_pool.active_avatar_count(), 2);

    // 2. Total bone count cap (room for 1 rig only, not 2)
    let bone_limit = DEFAULT_AVATAR_RIG_BONE_COUNT + 5;
    let mut bone_pool = AvatarRigPool::with_limits(16, bone_limit, 3.0);
    bone_pool.begin_frame();
    assert_eq!(
        bone_pool.upsert_and_step(10, false, sample_input(0.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    assert_eq!(
        bone_pool.upsert_and_step(11, false, sample_input(1.0), 1.0 / 60.0),
        AvatarRigStepOutcome::SkippedBoneCap
    );
    assert_eq!(bone_pool.active_avatar_count(), 1);
    assert_eq!(bone_pool.total_bone_count(), DEFAULT_AVATAR_RIG_BONE_COUNT);
}

#[test]
fn pool_quarantines_non_finite_anchors_and_preserves_last_good_pose() -> Result<(), &'static str> {
    let mut pool = AvatarRigPool::new();
    pool.begin_frame();

    // Non-finite on first registration must fail-closed without inserting an entry.
    let bad_init = AvatarAnchorInput {
        head: [f32::NAN, 1.6, 0.0],
        ..sample_input(0.0)
    };
    assert_eq!(
        pool.upsert_and_step(50, false, bad_init, 1.0 / 60.0),
        AvatarRigStepOutcome::SkippedInvalidInput
    );
    assert!(pool.is_empty());

    // Valid registration followed by NaN / Inf injection keeps last valid pin pose.
    assert_eq!(
        pool.upsert_and_step(50, false, sample_input(1.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    let good_head_pos = pool
        .rig_for(50)
        .and_then(|r| r.pos(0))
        .ok_or("head pin missing")?;

    pool.begin_frame();
    let bad_update = AvatarAnchorInput {
        root: [f32::INFINITY, 1.0, 0.0],
        head: [f32::NAN, 1.6, 0.0],
        left_hand: [f32::NEG_INFINITY, 1.0, 0.0],
        right_hand: [1.0e9, 1.0, 0.0],
    };
    assert_eq!(
        pool.upsert_and_step(50, false, bad_update, 1.0 / 60.0),
        AvatarRigStepOutcome::Stepped
    );
    let rig = pool.rig_for(50).ok_or("rig missing after bad update")?;
    assert_eq!(
        rig.pos(0),
        Some(good_head_pos),
        "head pin must keep last good position when NaN is injected"
    );
    for i in 0..rig.bone_count() {
        let p = rig.pos(i).ok_or("bone pos")?;
        assert!(p.iter().all(|v| v.is_finite()), "bone {i} finite: {p:?}");
    }
    Ok(())
}

#[test]
fn pool_snaps_on_teleport_distance_exceeding_threshold() -> Result<(), &'static str> {
    let mut pool = AvatarRigPool::with_limits(8, 2_048, 3.0);
    pool.begin_frame();
    assert_eq!(
        pool.upsert_and_step(77, false, sample_input(0.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );

    // Jump 20 meters (> 3.0m threshold).
    pool.begin_frame();
    assert_eq!(
        pool.upsert_and_step(77, false, sample_input(20.0), 1.0 / 60.0),
        AvatarRigStepOutcome::SnappedTeleport
    );

    let rig = pool.rig_for(77).ok_or("rig missing")?;
    assert_eq!(rig.bone_count(), DEFAULT_AVATAR_RIG_BONE_COUNT);
    assert_eq!(rig.pos(0), Some([20.0, 1.60, 0.0]));
    // Distinct hair strands (roots at indices 1, 5, 9) must remain separated after teleport snap.
    let hair_back = rig.pos(1).ok_or("hair back")?;
    let hair_left = rig.pos(5).ok_or("hair left")?;
    let hair_right = rig.pos(9).ok_or("hair right")?;
    assert_ne!(hair_back, hair_left);
    assert_ne!(hair_left, hair_right);
    assert_ne!(hair_back, hair_right);
    // Velocity must be zeroed on every bone after teleport snap.
    for i in 0..rig.bone_count() {
        assert_eq!(
            rig.pos(i),
            rig.prev_pos(i),
            "bone {i} velocity must be zero after teleport snap"
        );
    }
    Ok(())
}

#[test]
fn pool_releases_departed_avatars_and_clears_completely_on_teardown() {
    let mut pool = AvatarRigPool::new();
    pool.begin_frame();
    assert_eq!(
        pool.upsert_and_step(1, true, sample_input(0.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    assert_eq!(
        pool.upsert_and_step(2, false, sample_input(2.0), 1.0 / 60.0),
        AvatarRigStepOutcome::Created
    );
    assert_eq!(pool.prune_unseen(), 0);
    assert_eq!(pool.active_avatar_count(), 2);

    // Avatar 2 leaves: next frame only observes avatar 1.
    pool.begin_frame();
    assert_eq!(
        pool.upsert_and_step(1, true, sample_input(0.1), 1.0 / 60.0),
        AvatarRigStepOutcome::Stepped
    );
    assert_eq!(pool.prune_unseen(), 1);
    assert_eq!(pool.active_avatar_count(), 1);
    assert!(pool.rig_for(2).is_none());
    assert_eq!(pool.total_bone_count(), DEFAULT_AVATAR_RIG_BONE_COUNT);

    // Room leave / endpoint switch clears the entire pool.
    pool.clear();
    assert!(pool.is_empty());
    assert_eq!(pool.active_avatar_count(), 0);
    assert_eq!(pool.total_bone_count(), 0);
}

#[test]
fn anchor_derivation_handles_desktop_remote_and_xr_coordinates() -> Result<(), &'static str> {
    let pose = EntityPose {
        x: 3.0,
        y: 1.6,
        z: -2.0,
        ..Default::default()
    };
    let remote = derive_remote_avatar_anchors(pose).ok_or("remote anchors")?;
    assert_eq!(remote.head, [3.0, 1.6, -2.0]);
    assert!(remote.root[1] < remote.head[1]);

    let desktop = derive_local_desktop_avatar_anchors(
        pose,
        CameraLook {
            yaw: 0.5,
            pitch: 0.0,
        },
        1.0,
    )
    .ok_or("desktop anchors")?;
    assert_eq!(desktop.head, [3.0, 1.6, -2.0]);
    assert!(derive_local_desktop_avatar_anchors(
        pose,
        CameraLook {
            yaw: f32::NAN,
            pitch: 0.0
        },
        1.0
    )
    .is_none());

    // XR: floor_model translates world -> stage by (-10, 0, 0), so stage (0, 1.6, 0) -> world (10, 1.6, 0).
    let floor_model = Mat4::from_translation(Vec3::new(-10.0, 0.0, 0.0));
    let xr = derive_local_xr_avatar_anchors(
        (Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY),
        Some((Vec3::new(-0.3, 1.1, -0.2), Quat::IDENTITY)),
        Some((Vec3::new(0.3, 1.1, -0.2), Quat::IDENTITY)),
        floor_model,
        1.0,
    )
    .ok_or("xr anchors")?;
    assert!((xr.input.head[0] - 10.0).abs() < 1e-4);
    assert!((xr.input.left_hand[0] - 9.7).abs() < 1e-4);
    assert!((xr.input.right_hand[0] - 10.3).abs() < 1e-4);

    // Singular floor_model must fail closed.
    assert!(derive_local_xr_avatar_anchors(
        (Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY),
        None,
        None,
        Mat4::ZERO,
        1.0,
    )
    .is_none());

    // Segment matrix sanity.
    let m = bone_segment_model_matrix(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.8, 0.0), 0.03)
        .ok_or("segment matrix")?;
    assert!(m.is_finite());
    assert!(bone_segment_model_matrix(Vec3::ZERO, Vec3::ZERO, 0.03).is_none());
    Ok(())
}

#[test]
fn shared_state_lifecycle_bumps_avatar_rig_clear_epoch_and_clears_xr_anchors() {
    let shared = crate::scene::SharedState::new_for_test();
    let e0 = shared.avatar_rig_clear_epoch();

    shared.set_local_xr_avatar_anchors(Some(LocalXrAvatarAnchors {
        input: sample_input(1.0),
    }));
    assert!(shared.local_xr_avatar_anchors().is_some());

    // Leave room must bump clear epoch and clear XR anchors.
    shared.leave_room_local();
    let e1 = shared.avatar_rig_clear_epoch();
    assert!(e1 > e0, "leave_room_local must bump avatar_rig_clear_epoch");
    assert!(shared.local_xr_avatar_anchors().is_none());

    // Host generation rotation must also bump clear epoch and clear XR anchors.
    shared.set_local_xr_avatar_anchors(Some(LocalXrAvatarAnchors {
        input: sample_input(2.0),
    }));
    shared.reset_for_host_generation();
    let e2 = shared.avatar_rig_clear_epoch();
    assert!(
        e2 > e1,
        "reset_for_host_generation must bump avatar_rig_clear_epoch"
    );
    assert!(shared.local_xr_avatar_anchors().is_none());

    // Endpoint switch must also bump clear epoch and clear XR anchors.
    shared.set_local_xr_avatar_anchors(Some(LocalXrAvatarAnchors {
        input: sample_input(3.0),
    }));
    let _env_lock = crate::prefs::operator::prefs_env_lock_for_tests();
    let saved = [
        ("AUTH_URL", std::env::var("AUTH_URL").ok()),
        ("WORLD_URL", std::env::var("WORLD_URL").ok()),
        ("ASSETS_URL", std::env::var("ASSETS_URL").ok()),
        ("ZENOH_CONNECT", std::env::var("ZENOH_CONNECT").ok()),
    ];
    shared.apply_endpoints(&crate::prefs::operator::Endpoints {
        auth_url: "http://127.0.0.1:4002".into(),
        world_url: "http://127.0.0.1:4003".into(),
        assets_url: "http://127.0.0.1:4004".into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    for (k, v) in saved {
        match v {
            Some(val) => std::env::set_var(k, val),
            None => std::env::remove_var(k),
        }
    }
    let e3 = shared.avatar_rig_clear_epoch();
    assert!(e3 > e2, "apply_endpoints must bump avatar_rig_clear_epoch");
    assert!(shared.local_xr_avatar_anchors().is_none());
}
