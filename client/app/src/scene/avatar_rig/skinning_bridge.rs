//! Bridge connecting `AvatarRigPool` driven secondary bones (s-1111) to GPU skinning bone
//! palettes (s-1150).
//!
//! Guarantees:
//! - Deterministic single pipeline: skeleton parent-world evaluation (with optional Humanoid
//!   local overrides) -> secondary-bone XPBD world-to-local merge -> `joint * inverse_bind_matrix`.
//! - Zero steady-state heap allocations via caller-owned [`SkinningPaletteScratch`].
//! - Fail-closed sanitization of non-finite / degenerate matrices to `Mat4::IDENTITY`.
//!
//! Non-guarantees:
//! - Full-body Humanoid IK solving (s-1151) or inter-avatar spring collision.

use alchemy_client_core::avatar_import::{
    SpringBoneSpec, MAX_AVATAR_JOINTS, MAX_AVATAR_SKELETON_DEPTH,
};
use alchemy_shared_sim::avatar_rig::AvatarRigBuffer;
use glam::{Mat4, Quat, Vec3};

use crate::mesh::Skeleton;

const MIN_DIR_LEN_SQ: f32 = 1e-8;
const MIN_BASIS_LEN_SQ: f32 = 1e-18;

/// Mapping between one driven bone in [`AvatarRigBuffer`] and one joint in [`Skeleton::joints`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecondaryBoneJointBinding {
    /// Index into [`AvatarRigBuffer`].
    pub rig_bone_index: usize,
    /// Index into [`Skeleton::joints`].
    pub joint_index: usize,
    /// Unit rest direction from parent to child in avatar-local space.
    pub rest_dir_local: Vec3,
    /// Rest-pose world rotation of this joint in avatar-local space.
    pub rest_rotation: Quat,
    /// Pinned anchor bone index in [`AvatarRigBuffer`] for this chain.
    pub pin_rig_index: usize,
    /// Optional skeleton node index of the Humanoid anchor bone (used to align pin offset).
    pub anchor_node_index: Option<usize>,
    /// Fallback rest-pose local position of the anchor when `anchor_node_index` is absent.
    pub anchor_rest_local: Vec3,
}

/// Safely extract `(scale, rotation)` from `m`, falling back fail-closed to `(Vec3::ONE, Quat::IDENTITY)`
/// when `m` is non-finite, singular, or has a near-zero basis axis (avoiding `glam_assert!` panics).
#[inline]
fn safe_extract_scale_rot(m: Mat4) -> (Vec3, Quat) {
    if !m.is_finite() {
        return (Vec3::ONE, Quat::IDENTITY);
    }
    let det = m.determinant();
    let x_len = m.x_axis.truncate().length();
    let y_len = m.y_axis.truncate().length();
    let z_len = m.z_axis.truncate().length();
    if !det.is_finite()
        || det.abs() <= 1e-12
        || !(x_len.is_finite() && x_len > 1e-6)
        || !(y_len.is_finite() && y_len > 1e-6)
        || !(z_len.is_finite() && z_len > 1e-6)
    {
        return (Vec3::ONE, Quat::IDENTITY);
    }
    let (scale, rot, _pos) = m.to_scale_rotation_translation();
    let safe_scale = if scale.is_finite() && scale.length_squared() > 1e-12 {
        scale
    } else {
        Vec3::ONE
    };
    let safe_rot = if rot.is_finite() && rot.length_squared() > 1e-12 {
        rot.normalize()
    } else {
        Quat::IDENTITY
    };
    (safe_scale, safe_rot)
}

/// Reusable scratch buffers for zero-allocation per-frame skinning palette evaluation.
#[derive(Debug, Default)]
pub struct SkinningPaletteScratch {
    node_locals: Vec<Mat4>,
    node_worlds: Vec<Mat4>,
    node_state: Vec<u8>,
    joint_worlds: Vec<Mat4>,
}

impl SkinningPaletteScratch {
    /// Pre-allocate scratch capacity for an avatar skeleton up to `MAX_AVATAR_JOINTS`.
    #[must_use]
    pub fn with_capacity(node_cap: usize, joint_cap: usize) -> Self {
        let jcap = joint_cap.min(MAX_AVATAR_JOINTS);
        Self {
            node_locals: Vec::with_capacity(node_cap),
            node_worlds: Vec::with_capacity(node_cap),
            node_state: Vec::with_capacity(node_cap),
            joint_worlds: Vec::with_capacity(jcap),
        }
    }

    #[cfg(test)]
    #[inline]
    #[must_use]
    pub(crate) fn capacities(&self) -> (usize, usize) {
        (self.node_worlds.capacity(), self.joint_worlds.capacity())
    }
}

/// Sanitize a 4×4 skinning matrix fail-closed to `Mat4::IDENTITY` when any element is
/// non-finite or when the upper-left 3×3 basis is degenerate (zero scale).
#[inline]
#[must_use]
pub fn sanitize_skin_matrix(m: Mat4) -> [f32; 16] {
    let cols = m.to_cols_array();
    if !cols.iter().all(|v| v.is_finite()) {
        return Mat4::IDENTITY.to_cols_array();
    }
    let c0 = m.x_axis.truncate();
    let c1 = m.y_axis.truncate();
    let c2 = m.z_axis.truncate();
    let max_len2 = c0
        .length_squared()
        .max(c1.length_squared())
        .max(c2.length_squared());
    if !max_len2.is_finite() || max_len2 < MIN_BASIS_LEN_SQ {
        return Mat4::IDENTITY.to_cols_array();
    }
    cols
}

/// Build an [`AvatarRigBuffer`] and matching [`SecondaryBoneJointBinding`] table from decoded
/// [`Skeleton`] and [`SpringBoneSpec`] chains (matching `populate_avatar_rig_buffer` ordering).
#[must_use]
pub fn build_secondary_bone_rig_and_bindings(
    skeleton: &Skeleton,
    spring_bones: &[SpringBoneSpec],
) -> (AvatarRigBuffer, Vec<SecondaryBoneJointBinding>) {
    let mut rig = AvatarRigBuffer::default();
    let mut bindings = Vec::new();

    for chain in spring_bones {
        if chain.joints.is_empty() {
            continue;
        }
        let anchor_pos = chain
            .anchor_node_index
            .and_then(|idx| skeleton.nodes.get(idx))
            .map(|n| n.rest_world.w_axis.truncate().to_array())
            .or_else(|| {
                skeleton
                    .nodes
                    .get(chain.joints[0].node_index)
                    .map(|n| n.rest_world.w_axis.truncate().to_array())
            })
            .unwrap_or([0.0, 0.0, 0.0]);
        let Some(pin_idx) = rig.push_pinned(chain.anchor_kind, anchor_pos) else {
            continue;
        };

        let mut chain_rig_indices: Vec<Option<u32>> = vec![None; chain.joints.len()];
        let mut chain_rest_positions: Vec<Vec3> = Vec::with_capacity(chain.joints.len());

        for (i, joint) in chain.joints.iter().enumerate() {
            // Parent rig index and parent rest position must come from the same source:
            // if the parent failed to push, both fall back to the pin (anchor) together.
            let (parent_rig_idx, parent_rest_pos) = joint
                .parent_in_chain
                .and_then(|pi| {
                    let idx = chain_rig_indices.get(pi).copied().flatten()?;
                    let pos = chain_rest_positions.get(pi).copied()?;
                    Some((idx, pos))
                })
                .unwrap_or((pin_idx, Vec3::from_array(anchor_pos)));
            let pos = skeleton
                .nodes
                .get(joint.node_index)
                .map(|n| n.rest_world.w_axis.truncate())
                .filter(|v| v.is_finite())
                .unwrap_or_else(|| {
                    Vec3::new(
                        anchor_pos[0],
                        anchor_pos[1] - joint.rest_length_m * (i as f32 + 1.0),
                        anchor_pos[2],
                    )
                });
            chain_rest_positions.push(pos);

            let diff = pos - parent_rest_pos;
            let diff_len = diff.length();
            let actual_rest_len = if diff_len.is_finite() && diff_len >= 1e-4 {
                diff_len.clamp(0.005, 2.0)
            } else {
                joint.rest_length_m
            };

            if let Some(rig_idx) = rig.push_secondary_with_dynamics(
                parent_rig_idx,
                actual_rest_len,
                joint.xpbd_compliance,
                pos.to_array(),
                joint.secondary_dynamics(),
            ) {
                chain_rig_indices[i] = Some(rig_idx);
                if let Some(joint_index) = skeleton
                    .joints
                    .iter()
                    .position(|sj| sj.node_index == joint.node_index)
                {
                    let rest_dir_local = if diff.length_squared() >= MIN_DIR_LEN_SQ {
                        diff.normalize()
                    } else {
                        Vec3::NEG_Y
                    };
                    let rest_rotation = skeleton
                        .nodes
                        .get(joint.node_index)
                        .map(|n| safe_extract_scale_rot(n.rest_world).1)
                        .unwrap_or(Quat::IDENTITY);
                    bindings.push(SecondaryBoneJointBinding {
                        rig_bone_index: rig_idx as usize,
                        joint_index,
                        rest_dir_local,
                        rest_rotation,
                        pin_rig_index: pin_idx as usize,
                        anchor_node_index: chain.anchor_node_index,
                        anchor_rest_local: Vec3::from_array(anchor_pos),
                    });
                }
            }
        }
    }

    (rig, bindings)
}

/// Evaluate the final GPU skinning matrix palette (`joint_local * inverse_bind_matrix`) for one
/// avatar, merging optional Humanoid local overrides and driven secondary bones from `rig`.
///
/// Writes `min(skeleton.joints.len(), out_palette.len(), MAX_AVATAR_JOINTS)` matrices into
/// `out_palette` and returns the number of matrices written. Performs zero heap allocations once
/// `scratch` is warmed up.
pub fn evaluate_skinned_bone_palette(
    skeleton: &Skeleton,
    local_overrides: &[(usize, Mat4)],
    avatar_world: Mat4,
    rig: Option<&AvatarRigBuffer>,
    secondary_bindings: &[SecondaryBoneJointBinding],
    scratch: &mut SkinningPaletteScratch,
    out_palette: &mut [[f32; 16]],
) -> usize {
    let joint_count = skeleton
        .joints
        .len()
        .min(out_palette.len())
        .min(MAX_AVATAR_JOINTS);
    if joint_count == 0 {
        return 0;
    }

    let node_count = skeleton.nodes.len();
    scratch.node_locals.clear();
    scratch.node_locals.reserve(node_count);
    for node in &skeleton.nodes {
        let m = if node.local_transform.is_finite() {
            node.local_transform
        } else {
            Mat4::IDENTITY
        };
        scratch.node_locals.push(m);
    }
    for &(node_idx, override_m) in local_overrides {
        if node_idx < node_count && override_m.is_finite() {
            scratch.node_locals[node_idx] = override_m;
        }
    }

    scratch.node_worlds.clear();
    scratch.node_worlds.resize(node_count, Mat4::IDENTITY);
    scratch.node_state.clear();
    // 0 = unvisited, 1 = visiting (cycle guard), 2 = resolved
    scratch.node_state.resize(node_count, 0);

    for i in 0..node_count {
        resolve_node_world(skeleton, i, 0, scratch);
    }

    scratch.joint_worlds.clear();
    scratch.joint_worlds.reserve(joint_count);
    for joint in skeleton.joints.iter().take(joint_count) {
        let m = scratch
            .node_worlds
            .get(joint.node_index)
            .copied()
            .filter(|mat| mat.is_finite())
            .unwrap_or(Mat4::IDENTITY);
        scratch.joint_worlds.push(m);
    }

    // Merge driven secondary bones from AvatarRigBuffer (world space -> avatar-local space).
    if let Some(rig_buf) = rig {
        let det = avatar_world.determinant();
        if !secondary_bindings.is_empty() && avatar_world.is_finite() && det.abs() > 1e-12 {
            let inv_avatar = avatar_world.inverse();
            if inv_avatar.is_finite() {
                for binding in secondary_bindings {
                    if binding.joint_index >= joint_count {
                        continue;
                    }
                    let Some((start_w, end_w)) = rig_buf.bone_segment(binding.rig_bone_index)
                    else {
                        continue;
                    };
                    let start_l = inv_avatar.transform_point3(Vec3::from_array(start_w));
                    let end_l = inv_avatar.transform_point3(Vec3::from_array(end_w));
                    if !(start_l.is_finite() && end_l.is_finite()) {
                        continue;
                    }
                    let diff = end_l - start_l;
                    if diff.length_squared() < MIN_DIR_LEN_SQ {
                        continue;
                    }
                    let driven_dir = diff.normalize();
                    let rest_dir = if binding.rest_dir_local.length_squared() >= MIN_DIR_LEN_SQ {
                        binding.rest_dir_local.normalize()
                    } else {
                        Vec3::NEG_Y
                    };
                    let delta_rot = Quat::from_rotation_arc(rest_dir, driven_dir);
                    if !delta_rot.is_finite() {
                        continue;
                    }
                    let base = scratch.joint_worlds[binding.joint_index];
                    let (safe_scale, _base_rot) = safe_extract_scale_rot(base);
                    let safe_rot = if binding.rest_rotation.is_finite()
                        && binding.rest_rotation.length_squared() > 1e-12
                    {
                        (delta_rot * binding.rest_rotation).normalize()
                    } else {
                        delta_rot
                    };
                    let anchor_offset_l = rig_buf
                        .pos(binding.pin_rig_index)
                        .map(|pin_w| {
                            let pin_l = inv_avatar.transform_point3(Vec3::from_array(pin_w));
                            let actual_anchor_l = binding
                                .anchor_node_index
                                .and_then(|ni| scratch.node_worlds.get(ni))
                                .map(|m| m.w_axis.truncate())
                                .filter(|v| v.is_finite())
                                .unwrap_or(binding.anchor_rest_local);
                            actual_anchor_l - pin_l
                        })
                        .filter(|v| v.is_finite())
                        .unwrap_or(Vec3::ZERO);
                    let corrected_end_l = end_l + anchor_offset_l;
                    let merged = Mat4::from_scale_rotation_translation(
                        safe_scale,
                        safe_rot,
                        corrected_end_l,
                    );
                    if merged.is_finite() {
                        scratch.joint_worlds[binding.joint_index] = merged;
                    }
                }
            }
        }
    }

    for (j, slot) in out_palette.iter_mut().enumerate().take(joint_count) {
        let ibm = skeleton.joints[j].inverse_bind_matrix;
        let combined = if ibm.is_finite() {
            scratch.joint_worlds[j] * ibm
        } else {
            Mat4::IDENTITY
        };
        *slot = sanitize_skin_matrix(combined);
    }

    joint_count
}

fn resolve_node_world(
    skeleton: &Skeleton,
    node_idx: usize,
    depth: usize,
    scratch: &mut SkinningPaletteScratch,
) -> Mat4 {
    if node_idx >= skeleton.nodes.len() || depth > MAX_AVATAR_SKELETON_DEPTH {
        return Mat4::IDENTITY;
    }
    match scratch.node_state[node_idx] {
        2 => return scratch.node_worlds[node_idx],
        1 => return Mat4::IDENTITY, // cycle guard
        _ => {}
    }
    scratch.node_state[node_idx] = 1;
    let local = scratch.node_locals[node_idx];
    let world = match skeleton.nodes[node_idx].parent {
        Some(parent_idx) if parent_idx < skeleton.nodes.len() && parent_idx != node_idx => {
            let parent_world = resolve_node_world(skeleton, parent_idx, depth + 1, scratch);
            let combined = parent_world * local;
            if combined.is_finite() {
                combined
            } else {
                Mat4::IDENTITY
            }
        }
        _ => local,
    };
    scratch.node_worlds[node_idx] = world;
    scratch.node_state[node_idx] = 2;
    world
}
