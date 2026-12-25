use super::*;
use crate::mesh::{Skeleton, SkeletonNode, SkinJoint};
use crate::scene::pose_uniforms::{CameraLook, EntityPose};
use alchemy_client_core::avatar_import::{AvatarImportSourceKind, HumanoidBone, HumanoidBoneMap};
use alchemy_shared_sim::avatar_ik::{IkBone, HUMANOID_BONE_COUNT};
use glam::{Mat4, Quat, Vec3};

#[test]
fn ik_bone_indices_match_client_core_humanoid_bone_taxonomy() {
    use alchemy_client_core::avatar_import::ALL_HUMANOID_BONES;
    use alchemy_shared_sim::avatar_ik::ALL_IK_BONES;

    assert_eq!(ALL_HUMANOID_BONES.len(), ALL_IK_BONES.len());
    for (core_b, ik_b) in ALL_HUMANOID_BONES.iter().zip(ALL_IK_BONES.iter()) {
        assert_eq!(
            core_b.index(),
            ik_b.index(),
            "taxonomy index mismatch: {core_b:?} vs {ik_b:?}"
        );
        assert_eq!(
            format!("{core_b:?}"),
            format!("{ik_b:?}"),
            "taxonomy variant name mismatch at index {}",
            core_b.index()
        );
    }
}

#[test]
fn ik_pool_drives_desktop_xr_and_remote_to_skinning_palette_zero_steady_alloc(
) -> Result<(), &'static str> {
    let nodes = vec![
        SkeletonNode {
            node_index: 0,
            name: Some("Hips".into()),
            parent: None,
            local_transform: Mat4::from_translation(Vec3::new(0.0, 0.94, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 0.94, 0.0)),
        },
        SkeletonNode {
            node_index: 1,
            name: Some("Spine".into()),
            parent: Some(0),
            local_transform: Mat4::from_translation(Vec3::new(0.0, 0.30, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 1.24, 0.0)),
        },
        SkeletonNode {
            node_index: 2,
            name: Some("Head".into()),
            parent: Some(1),
            local_transform: Mat4::from_translation(Vec3::new(0.0, 0.36, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 1.60, 0.0)),
        },
        SkeletonNode {
            node_index: 3,
            name: Some("LeftUpperArm".into()),
            parent: Some(1),
            local_transform: Mat4::from_translation(Vec3::new(-0.17, 0.20, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(-0.17, 1.44, 0.0)),
        },
        SkeletonNode {
            node_index: 4,
            name: Some("RightUpperArm".into()),
            parent: Some(1),
            local_transform: Mat4::from_translation(Vec3::new(0.17, 0.20, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.17, 1.44, 0.0)),
        },
        SkeletonNode {
            node_index: 5,
            name: Some("LeftUpperLeg".into()),
            parent: Some(0),
            local_transform: Mat4::from_translation(Vec3::new(-0.10, 0.0, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(-0.10, 0.94, 0.0)),
        },
    ];
    let joints: Vec<SkinJoint> = nodes
        .iter()
        .map(|n| SkinJoint {
            node_index: n.node_index,
            inverse_bind_matrix: n.rest_world.inverse(),
        })
        .collect();
    let mut humanoid = HumanoidBoneMap::new();
    humanoid.insert(HumanoidBone::Hips, 0);
    humanoid.insert(HumanoidBone::Spine, 1);
    humanoid.insert(HumanoidBone::Head, 2);
    humanoid.insert(HumanoidBone::LeftUpperArm, 3);
    humanoid.insert(HumanoidBone::RightUpperArm, 4);
    humanoid.insert(HumanoidBone::LeftUpperLeg, 5);

    let skeleton = Skeleton {
        nodes,
        joints,
        humanoid,
        source_kind: AvatarImportSourceKind::Vrm10,
        max_depth: 3,
    };

    let mut ik_pool = AvatarIkPool::with_limits(2, 3.0);
    ik_pool.register_skeleton_profile(101, &skeleton);

    let mut overrides = Vec::with_capacity(HUMANOID_BONE_COUNT);
    let initial_cap = overrides.capacity();
    let mut scratch =
        SkinningPaletteScratch::with_capacity(skeleton.nodes.len(), skeleton.joints.len());
    let mut palette = [[0.0_f32; 16]; 6];

    // Drive Desktop local (101) and Remote (202); cap=2 must reject a third (303) fail-closed.
    for frame in 0..20 {
        ik_pool.begin_frame();
        let eye = EntityPose {
            x: 0.0,
            y: 1.6,
            z: -(frame as f32) * 0.05,
            ..EntityPose::default()
        };
        let desktop_in = derive_local_desktop_ik_input(
            eye,
            CameraLook {
                yaw: 0.2,
                pitch: -0.1,
            },
            1.0,
        )
        .ok_or("desktop ik input")?;
        assert!(ik_pool
            .upsert_and_solve(101, true, &desktop_in, 1.0 / 60.0)
            .is_some());

        let remote_pose = EntityPose {
            x: 2.0,
            y: 1.6,
            z: -(frame as f32) * 0.03,
            ..EntityPose::default()
        };
        let remote_in = derive_remote_ik_input(remote_pose).ok_or("remote ik input")?;
        assert!(ik_pool
            .upsert_and_solve(202, false, &remote_in, 1.0 / 60.0)
            .is_some());

        // Cap exceeded -> fail-closed None
        assert!(ik_pool
            .upsert_and_solve(303, false, &remote_in, 1.0 / 60.0)
            .is_none());
        assert_eq!(ik_pool.prune_unseen(), 0);
        assert_eq!(ik_pool.active_avatar_count(), 2);

        let pose = ik_pool.pose_for(101).ok_or("missing local pose")?;
        write_humanoid_pose_overrides(&skeleton, pose, &mut overrides);
        ik_pool.write_pose_overrides_for(101, &skeleton, &mut overrides);
        assert_eq!(
            overrides.capacity(),
            initial_cap,
            "write_pose_overrides_for must not reallocate in steady state"
        );
        assert!(!overrides.is_empty());

        let written = evaluate_skinned_bone_palette(
            &skeleton,
            &overrides,
            Mat4::IDENTITY,
            None,
            &[],
            &mut scratch,
            &mut palette,
        );
        assert_eq!(written, 6);
        for m in &palette {
            assert!(m.iter().all(|v| v.is_finite()));
        }
    }

    // XR 3-point anchor input test: head pitch/roll must NOT tilt root_rot or Hips off vertical.
    let xr = derive_local_xr_avatar_anchors(
        (Vec3::new(0.0, 1.55, 0.0), Quat::from_rotation_x(-0.6)),
        Some((Vec3::new(-0.35, 1.15, -0.25), Quat::IDENTITY)),
        Some((Vec3::new(0.35, 1.15, -0.25), Quat::IDENTITY)),
        Mat4::IDENTITY,
        1.0,
    )
    .ok_or("xr anchors")?;
    let xr_in = derive_local_xr_ik_input(&xr, Quat::IDENTITY);
    assert_eq!(xr_in.root_rot, Quat::IDENTITY);
    ik_pool.begin_frame();
    assert!(ik_pool
        .upsert_and_solve(101, true, &xr_in, 1.0 / 60.0)
        .is_some());
    let xr_pose = ik_pool.pose_for(101).ok_or("xr pose")?;
    let hips_up = xr_pose.rotation(IkBone::Hips) * Vec3::Y;
    assert!(
        hips_up.y > 0.99,
        "head pitch must not tilt Hips away from +Y: hips_up={hips_up:?}"
    );
    assert_eq!(ik_pool.prune_unseen(), 1); // remote 202 pruned
    assert_eq!(ik_pool.active_avatar_count(), 1);

    ik_pool.clear();
    assert_eq!(ik_pool.active_avatar_count(), 0);
    Ok(())
}
