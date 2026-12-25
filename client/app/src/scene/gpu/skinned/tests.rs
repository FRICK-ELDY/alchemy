//! Unit tests for GPU skinning WGSL validation, BlendShape packing, FirstPerson visibility,
//! bone palette pool caps/recycling, and `avatar_rig` secondary-bone merge (s-1150).

use alchemy_client_core::avatar_import::{
    AvatarImportSourceKind, HumanoidBone, HumanoidBoneMap, SpringBoneJointSpec, SpringBoneSpec,
    MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS,
};
use alchemy_shared_sim::avatar_rig::{step, AvatarAnchorKind, AvatarAnchorWorld};
use glam::{Mat4, Quat, Vec3};

use crate::mesh::{BlendShapeDelta, BlendShapeTarget, Skeleton, SkeletonNode, SkinJoint};
use crate::scene::avatar_rig::{
    build_secondary_bone_rig_and_bindings, evaluate_skinned_bone_palette, sanitize_skin_matrix,
    AvatarAnchorInput, AvatarRigPool, AvatarRigStepOutcome, SkinningPaletteScratch,
};

use super::*;

fn sample_humanoid_skeleton() -> Skeleton {
    // 0: Hips -> 1: Spine -> 2: Head -> 3: HairRoot -> 4: HairTip
    let nodes = vec![
        SkeletonNode {
            node_index: 0,
            name: Some("Hips".into()),
            parent: None,
            local_transform: Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0)),
        },
        SkeletonNode {
            node_index: 1,
            name: Some("Spine".into()),
            parent: Some(0),
            local_transform: Mat4::from_translation(Vec3::new(0.0, 0.3, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 1.3, 0.0)),
        },
        SkeletonNode {
            node_index: 2,
            name: Some("Head".into()),
            parent: Some(1),
            local_transform: Mat4::from_translation(Vec3::new(0.0, 0.3, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 1.6, 0.0)),
        },
        SkeletonNode {
            node_index: 3,
            name: Some("HairRoot".into()),
            parent: Some(2),
            local_transform: Mat4::from_translation(Vec3::new(0.0, -0.1, -0.1)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 1.5, -0.1)),
        },
        SkeletonNode {
            node_index: 4,
            name: Some("HairTip".into()),
            parent: Some(3),
            local_transform: Mat4::from_translation(Vec3::new(0.0, -0.2, 0.0)),
            rest_world: Mat4::from_translation(Vec3::new(0.0, 1.3, -0.1)),
        },
    ];
    let joints = nodes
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

    Skeleton {
        nodes,
        joints,
        humanoid,
        source_kind: AvatarImportSourceKind::Vrm10,
        max_depth: 4,
    }
}

#[test]
fn skinned_wgsl_shaders_pass_offline_naga_validation() -> Result<(), String> {
    validate_skinned_wgsl(SHADER_SKINNED_PBS_WGSL, &["vs_main", "fs_main"])?;
    validate_skinned_wgsl(
        SHADER_SKINNED_TOON_WGSL,
        &["vs_main", "vs_outline", "fs_toon", "fs_outline"],
    )?;

    // Uniform struct sizes must remain 16-byte aligned.
    assert_eq!(std::mem::size_of::<SkinParamsUniform>() % 16, 0);
    assert_eq!(std::mem::size_of::<GpuMorphDelta>() % 16, 0);
    assert_eq!(std::mem::size_of::<SkinnedMeshVertex>(), 80);
    Ok(())
}

#[test]
fn palette_pool_enforces_avatar_cap_and_recycles_slots_without_leaks() -> Result<(), &'static str> {
    let mut pool = SkinnedPaletteCpuPool::new(2, 256);
    assert_eq!(pool.max_avatars(), 2);
    assert_eq!(pool.active_count(), 0);
    assert_eq!(pool.free_count(), 2);

    let s1 = pool.acquire_slot(10).ok_or("slot 1")?;
    let s2 = pool.acquire_slot(20).ok_or("slot 2")?;
    assert_ne!(s1.slot_index, s2.slot_index);
    assert_eq!(pool.active_count(), 2);
    assert_eq!(pool.free_count(), 0);

    // 3rd avatar must fail closed without panicking.
    assert!(pool.acquire_slot(30).is_none());
    // Re-acquiring an existing avatar returns its same slot idempotently.
    assert_eq!(pool.acquire_slot(10), Some(s1));

    // Releasing avatar 10 immediately frees its slot for avatar 30.
    assert!(pool.release_avatar(10));
    assert!(!pool.release_avatar(10));
    assert_eq!(pool.active_count(), 1);
    assert_eq!(pool.free_count(), 1);

    let s3 = pool.acquire_slot(30).ok_or("recycled slot")?;
    assert_eq!(s3.slot_index, s1.slot_index);
    assert_eq!(pool.active_count(), 2);

    // Teardown clear resets all slots without leaks.
    pool.clear();
    assert_eq!(pool.active_count(), 0);
    assert_eq!(pool.free_count(), 2);
    assert!(pool.slot_for(20).is_none());
    assert!(pool.slot_for(30).is_none());
    Ok(())
}

#[test]
fn morph_packing_caps_active_targets_and_sanitizes_non_finite_weights() {
    let mut raw = vec![0.0f32; MAX_AVATAR_MORPH_TARGETS + 8];
    raw[0] = f32::NAN;
    raw[1] = f32::INFINITY;
    raw[2] = -0.5;
    // Populate 24 valid non-zero weights (exceeding MAX_ACTIVE_MORPH_TARGETS = 16).
    for (i, slot) in raw.iter_mut().enumerate().take(27).skip(3) {
        *slot = ((i - 2) as f32) / 24.0;
    }
    raw[26] = 2.5; // Clamped to 1.0

    let (packed, active_count) = pack_active_morph_weights(&raw);
    assert_eq!(active_count, MAX_ACTIVE_MORPH_TARGETS);

    let mut nonzero = 0usize;
    for chunk in &packed {
        for &w in chunk {
            assert!(w.is_finite() && (0.0..=1.0).contains(&w));
            if w > 0.0 {
                nonzero += 1;
            }
        }
    }
    assert_eq!(nonzero, MAX_ACTIVE_MORPH_TARGETS);
    // Strongest weight at index 26 must be retained and clamped to 1.0.
    assert!((packed[26 >> 2][26 & 3] - 1.0).abs() < 1e-6);
    // Weakest weights (indices 3..11) must be dropped.
    assert_eq!(packed[3 >> 2][3 & 3], 0.0);
}

#[test]
fn morph_packing_supports_targets_above_legacy_64_cap() {
    // Regression: targets 64..128 must pack without out-of-bounds access (uniform = 32 x vec4).
    let mut raw = vec![0.0f32; MAX_AVATAR_MORPH_TARGETS];
    raw[100] = 0.75;
    raw[127] = 0.5;

    let (packed, active_count) = pack_active_morph_weights(&raw);
    assert_eq!(active_count, 2);
    assert!((packed[100 >> 2][100 & 3] - 0.75).abs() < 1e-6);
    assert!((packed[127 >> 2][127 & 3] - 0.5).abs() < 1e-6);
    assert_eq!(std::mem::size_of::<SkinParamsUniform>() % 16, 0);
}

#[test]
fn sparse_morph_buffers_fail_closed_when_target_or_delta_caps_exceeded() {
    // 1. Target count exceeding MAX_AVATAR_MORPH_TARGETS fails closed.
    let too_many_targets = vec![
        BlendShapeTarget {
            name: None,
            deltas: Vec::new(),
        };
        MAX_AVATAR_MORPH_TARGETS + 1
    ];
    assert!(build_sparse_morph_buffers(16, &too_many_targets).is_err());

    // 2. Non-finite and out-of-range deltas are safely skipped; valid deltas pack into CSR.
    let targets = vec![
        BlendShapeTarget {
            name: Some("Blink".into()),
            deltas: vec![
                BlendShapeDelta {
                    vertex_index: 1,
                    position_delta: [0.0, -0.02, 0.0],
                    normal_delta: [0.0, 0.0, 0.0],
                },
                BlendShapeDelta {
                    vertex_index: 99, // out-of-range vertex skipped
                    position_delta: [1.0, 0.0, 0.0],
                    normal_delta: [0.0, 0.0, 0.0],
                },
                BlendShapeDelta {
                    vertex_index: 1,
                    position_delta: [f32::NAN, 0.0, 0.0], // non-finite skipped
                    normal_delta: [0.0, 0.0, 0.0],
                },
            ],
        },
        BlendShapeTarget {
            name: Some("Smile".into()),
            deltas: vec![BlendShapeDelta {
                vertex_index: 1,
                position_delta: [0.01, 0.01, 0.0],
                normal_delta: [0.0, 0.1, 0.0],
            }],
        },
    ];
    let (ranges, deltas) = match build_sparse_morph_buffers(4, &targets) {
        Ok(res) => res,
        Err(err) => panic!("unexpected error building valid sparse morph buffers: {err}"),
    };
    assert_eq!(ranges, vec![[0, 0], [0, 2], [2, 0], [2, 0]]);
    assert_eq!(deltas.len(), 2);
    assert_eq!(deltas[0].target_idx, 0);
    assert_eq!(deltas[1].target_idx, 1);
}

#[test]
fn first_person_head_mask_and_visibility_modes_behave_deterministically() {
    let skeleton = sample_humanoid_skeleton();
    let mask = compute_head_joint_mask(&skeleton);

    // Hips (0) and Spine (1) are NOT head descendants; Head (2), HairRoot (3), HairTip (4) ARE.
    assert!(!head_joint_mask_contains(&mask, 0));
    assert!(!head_joint_mask_contains(&mask, 1));
    assert!(head_joint_mask_contains(&mask, 2));
    assert!(head_joint_mask_contains(&mask, 3));
    assert!(head_joint_mask_contains(&mask, 4));
    assert!(!head_joint_mask_contains(&mask, MAX_AVATAR_JOINTS));

    // LocalFirstPerson: Auto draws with head mask, ThirdPersonOnly skips, FirstPersonOnly draws.
    assert_eq!(
        resolve_submesh_first_person_visibility(
            FirstPersonMode::Auto,
            AvatarViewMode::LocalFirstPerson
        ),
        (true, true)
    );
    assert_eq!(
        resolve_submesh_first_person_visibility(
            FirstPersonMode::ThirdPersonOnly,
            AvatarViewMode::LocalFirstPerson
        ),
        (false, false)
    );
    assert_eq!(
        resolve_submesh_first_person_visibility(
            FirstPersonMode::FirstPersonOnly,
            AvatarViewMode::LocalFirstPerson
        ),
        (true, false)
    );
    assert_eq!(
        resolve_submesh_first_person_visibility(
            FirstPersonMode::Both,
            AvatarViewMode::LocalFirstPerson
        ),
        (true, false)
    );

    // ThirdPersonOrMirror and Remote: full body (no head mask), FirstPersonOnly skipped.
    for view in [
        AvatarViewMode::LocalThirdPersonOrMirror,
        AvatarViewMode::Remote,
    ] {
        assert_eq!(
            resolve_submesh_first_person_visibility(FirstPersonMode::Auto, view),
            (true, false)
        );
        assert_eq!(
            resolve_submesh_first_person_visibility(FirstPersonMode::Both, view),
            (true, false)
        );
        assert_eq!(
            resolve_submesh_first_person_visibility(FirstPersonMode::ThirdPersonOnly, view),
            (true, false)
        );
        assert_eq!(
            resolve_submesh_first_person_visibility(FirstPersonMode::FirstPersonOnly, view),
            (false, false)
        );
    }
}

#[test]
fn non_finite_and_degenerate_skin_matrices_sanitize_to_identity() {
    let id = Mat4::IDENTITY.to_cols_array();
    assert_eq!(
        sanitize_skin_matrix(Mat4::from_cols_array(&[f32::NAN; 16])),
        id
    );
    assert_eq!(sanitize_skin_matrix(Mat4::ZERO), id);
    let tiny = Mat4::from_scale(Vec3::splat(1e-12));
    assert_eq!(sanitize_skin_matrix(tiny), id);

    let valid =
        Mat4::from_rotation_translation(Quat::from_rotation_y(0.5), Vec3::new(1.0, 2.0, -3.0));
    assert_eq!(sanitize_skin_matrix(valid), valid.to_cols_array());

    // Vertex skin weights sanitize NaN / negative / out-of-range joints fail-closed.
    let (j, w) = sanitize_vertex_skin_weights([0, 999, 2, 1], [f32::NAN, 0.5, -1.0, 0.0], 5);
    assert_eq!(j, [0, 0, 0, 0]);
    assert_eq!(w, [1.0, 0.0, 0.0, 0.0]);
}

#[test]
fn secondary_bone_xpbd_merges_into_skinning_palette_without_steady_alloc(
) -> Result<(), &'static str> {
    let skeleton = sample_humanoid_skeleton();
    let spring_specs = vec![SpringBoneSpec {
        name: Some("BackHair".into()),
        anchor_kind: AvatarAnchorKind::Head,
        anchor_node_index: Some(2),
        joints: vec![
            SpringBoneJointSpec {
                node_index: 3,
                parent_in_chain: None,
                rest_length_m: 0.14,
                stiffness: 1.0,
                damping: 0.3,
                gravity_power: 1.0,
                gravity_dir: [0.0, -1.0, 0.0],
                xpbd_compliance: 0.05,
            },
            SpringBoneJointSpec {
                node_index: 4,
                parent_in_chain: Some(0),
                rest_length_m: 0.20,
                stiffness: 1.0,
                damping: 0.3,
                gravity_power: 1.0,
                gravity_dir: [0.0, -1.0, 0.0],
                xpbd_compliance: 0.05,
            },
        ],
    }];

    let (mut rig, bindings) = build_secondary_bone_rig_and_bindings(&skeleton, &spring_specs);
    assert_eq!(bindings.len(), 2);
    assert_eq!(bindings[0].joint_index, 3);
    assert_eq!(bindings[1].joint_index, 4);

    // Register into AvatarRigPool and also step directly to induce horizontal sway.
    let mut rig_pool = AvatarRigPool::new();
    rig_pool.begin_frame();
    let anchor_in = AvatarAnchorInput {
        root: [0.0, 1.0, 0.0],
        head: [0.0, 1.6, 0.0],
        left_hand: [-0.3, 1.1, 0.0],
        right_hand: [0.3, 1.1, 0.0],
    };
    assert_eq!(
        rig_pool.register_custom_rig(42, false, anchor_in, rig.clone()),
        AvatarRigStepOutcome::Created
    );

    // Step rig with lateral head movement so secondary bones swing away from rest.
    let mut anchors = AvatarAnchorWorld::default();
    let _ = anchors.set(AvatarAnchorKind::Root, [0.0, 1.0, 0.0]);
    let _ = anchors.set(AvatarAnchorKind::Head, [0.4, 1.6, 0.0]);
    for _ in 0..8 {
        step(&mut rig, &anchors, 1.0 / 60.0, 4, [0.0, -9.81, 0.0]);
    }

    let mut scratch =
        SkinningPaletteScratch::with_capacity(skeleton.nodes.len(), MAX_AVATAR_JOINTS);
    let mut rest_palette = vec![Mat4::IDENTITY.to_cols_array(); MAX_AVATAR_JOINTS];
    let mut driven_palette = vec![Mat4::IDENTITY.to_cols_array(); MAX_AVATAR_JOINTS];

    let n_rest = evaluate_skinned_bone_palette(
        &skeleton,
        &[],
        Mat4::IDENTITY,
        None,
        &bindings,
        &mut scratch,
        &mut rest_palette,
    );
    assert_eq!(n_rest, 5);
    // In rest pose with no secondary override, joint_world * IBM == IDENTITY.
    for (j, cols) in rest_palette.iter().take(5).enumerate() {
        let m = Mat4::from_cols_array(cols);
        assert!(
            (m - Mat4::IDENTITY).abs_diff_eq(Mat4::ZERO, 1e-4),
            "joint {j} rest skin matrix must equal IDENTITY"
        );
    }

    let cap_before = scratch.capacities();
    let n_driven = evaluate_skinned_bone_palette(
        &skeleton,
        &[],
        Mat4::IDENTITY,
        Some(&rig),
        &bindings,
        &mut scratch,
        &mut driven_palette,
    );
    assert_eq!(n_driven, 5);
    assert_eq!(
        scratch.capacities(),
        cap_before,
        "steady-state palette evaluation must not reallocate scratch buffers"
    );

    // Non-spring joints (Hips=0, Spine=1, Head=2) stay identity; driven hair joints (3, 4) move!
    let head_m = Mat4::from_cols_array(&driven_palette[2]);
    assert!((head_m - Mat4::IDENTITY).abs_diff_eq(Mat4::ZERO, 1e-4));

    let hair_tip_m = Mat4::from_cols_array(&driven_palette[4]);
    assert!(hair_tip_m.is_finite());
    assert!(
        !(hair_tip_m - Mat4::IDENTITY).abs_diff_eq(Mat4::ZERO, 1e-3),
        "driven secondary hair tip joint must deviate from rest identity"
    );

    // Singular / zero-scale local override must not panic in debug builds (`glam_assert!`)
    // and must keep all output palette entries finite.
    let zero_scale_override = [(3usize, Mat4::from_scale(Vec3::ZERO))];
    let mut safe_palette = vec![Mat4::IDENTITY.to_cols_array(); MAX_AVATAR_JOINTS];
    let n_safe = evaluate_skinned_bone_palette(
        &skeleton,
        &zero_scale_override,
        Mat4::IDENTITY,
        Some(&rig),
        &bindings,
        &mut scratch,
        &mut safe_palette,
    );
    assert_eq!(n_safe, 5);
    for cols in safe_palette.iter().take(5) {
        assert!(Mat4::from_cols_array(cols).is_finite());
    }

    assert!(rig_pool.remove_rig(42));
    assert!(rig_pool.rig_for(42).is_none());
    Ok(())
}
