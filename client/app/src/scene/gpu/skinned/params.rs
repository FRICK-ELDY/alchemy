//! GPU-ready vertex, uniform, BlendShape, FirstPerson visibility, and budget contract for
//! skinned mesh rendering (s-1150).
//!
//! Guarantees:
//! - All GPU-uploaded structs are `#[repr(C)]` + `bytemuck::Pod` + `bytemuck::Zeroable` with
//!   explicit 16-byte uniform alignment (`SkinParamsUniform` = 560 bytes).
//! - Hard caps (`MAX_SKINNED_AVATARS = 32`, `MAX_AVATAR_JOINTS = 256`,
//!   `MAX_AVATAR_MORPH_TARGETS = 128`, `MAX_ACTIVE_MORPH_TARGETS = 16`,
//!   `MAX_GPU_MORPH_DELTAS = 524_288`) prevent unbounded GPU allocations fail-closed.
//! - Deterministic `FirstPersonMode` visibility gating and 256-bit head-descendant joint mask.

use alchemy_client_core::avatar_import::{
    HumanoidBone, MAX_AVATAR_JOINTS, MAX_AVATAR_MORPH_TARGETS, MAX_AVATAR_SKELETON_DEPTH,
};
use bytemuck::{Pod, Zeroable};

use crate::mesh::Skeleton;

/// Maximum concurrently resident skinned avatar palette slots on GPU.
pub const MAX_SKINNED_AVATARS: usize = 32;

/// Maximum non-zero BlendShape weights evaluated simultaneously per avatar per frame.
pub const MAX_ACTIVE_MORPH_TARGETS: usize = 16;

/// Maximum sparse [`GpuMorphDelta`] entries uploaded for one skinned mesh (16 MiB @ 32B/entry).
pub const MAX_GPU_MORPH_DELTAS: usize = 524_288;

/// `SkinParamsUniform::skin_info[3]` flag: mask vertices influenced by `head_joint_mask`.
pub const SKIN_FLAG_APPLY_HEAD_MASK: u32 = 1 << 0;

/// `SkinParamsUniform::skin_info[3]` flag: evaluate sparse BlendShape morph deltas.
pub const SKIN_FLAG_APPLY_MORPHS: u32 = 1 << 1;

/// Interleaved GPU vertex for skinned meshes (`80 bytes`, matching `shader_skinned.wgsl` /
/// `shader_toon_skinned.wgsl` locations `0..=5`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SkinnedMeshVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub tangent: [f32; 4],
    pub uv0: [f32; 2],
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

/// One sparse per-vertex BlendShape position + normal delta (`32 bytes`, 16B aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuMorphDelta {
    pub pos_delta: [f32; 3],
    pub target_idx: u32,
    pub normal_delta: [f32; 3],
    pub _pad: u32,
}

/// Dynamic-offset uniform block for `@group(3) @binding(0)` (`560 bytes`, 16B aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SkinParamsUniform {
    /// `[joint_base, joint_count, vertex_count, flags]`.
    pub skin_info: [u32; 4],
    /// 256-bit mask (`8 x u32`) of head + descendant joints hidden in local first-person `Auto`.
    pub head_joint_mask: [[u32; 4]; 2],
    /// 128 BlendShape weights packed as `32 x vec4<f32>`.
    pub morph_weights: [[f32; 4]; 32],
}

impl Default for SkinParamsUniform {
    fn default() -> Self {
        Self::zeroed()
    }
}

/// VRM FirstPerson per-submesh visibility mode (s-1150).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
// 未結線 (s-1150): VRM FirstPersonMode のサブメッシュ別モード分岐は s-1151 アバター導入時に接続する
#[allow(dead_code)]
pub enum FirstPersonMode {
    /// Hide head + descendant joints in local first-person view; full body elsewhere.
    #[default]
    Auto,
    /// Render in both first-person and third-person / mirror / remote views.
    Both,
    /// Render only for the local user's first-person camera.
    FirstPersonOnly,
    /// Render only for third-person, mirror, or remote viewers (skipped in local first-person).
    ThirdPersonOnly,
}

/// Viewer perspective relative to a drawn skinned avatar (s-1150).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AvatarViewMode {
    /// Local user's own first-person camera (Desktop 1P or XR HMD).
    LocalFirstPerson,
    /// Local user's third-person camera (Desktop F5) or mirror pass.
    LocalThirdPersonOrMirror,
    /// Another user's remote avatar.
    Remote,
}

/// Decide whether a submesh with `mode` should be drawn under `view`, and whether the GPU
/// shader must enable `SKIN_FLAG_APPLY_HEAD_MASK`.
#[inline]
#[must_use]
pub const fn resolve_submesh_first_person_visibility(
    mode: FirstPersonMode,
    view: AvatarViewMode,
) -> (bool, bool) {
    match (view, mode) {
        (AvatarViewMode::LocalFirstPerson, FirstPersonMode::ThirdPersonOnly) => (false, false),
        (AvatarViewMode::LocalFirstPerson, FirstPersonMode::FirstPersonOnly) => (true, false),
        (AvatarViewMode::LocalFirstPerson, FirstPersonMode::Both) => (true, false),
        (AvatarViewMode::LocalFirstPerson, FirstPersonMode::Auto) => (true, true),
        (
            AvatarViewMode::LocalThirdPersonOrMirror | AvatarViewMode::Remote,
            FirstPersonMode::FirstPersonOnly,
        ) => (false, false),
        (
            AvatarViewMode::LocalThirdPersonOrMirror | AvatarViewMode::Remote,
            FirstPersonMode::Auto | FirstPersonMode::Both | FirstPersonMode::ThirdPersonOnly,
        ) => (true, false),
    }
}

/// Compute the 256-bit `head_joint_mask` marking `HumanoidBone::Head` and all of its
/// descendant joints in `skeleton` (fail-closed on cycles / depth cap).
#[must_use]
pub fn compute_head_joint_mask(skeleton: &Skeleton) -> [[u32; 4]; 2] {
    let mut mask = [[0u32; 4]; 2];
    let Some(head_node) = skeleton.humanoid.get(HumanoidBone::Head) else {
        return mask;
    };
    if head_node >= skeleton.nodes.len() {
        return mask;
    }

    for (joint_idx, joint) in skeleton.joints.iter().take(MAX_AVATAR_JOINTS).enumerate() {
        if is_node_equal_or_descendant(skeleton, joint.node_index, head_node) {
            let word = joint_idx >> 5;
            let bit = joint_idx & 31;
            mask[word >> 2][word & 3] |= 1u32 << bit;
        }
    }
    mask
}

/// Test whether bit `joint_idx` is set in a 256-bit `head_joint_mask`.
#[cfg(test)]
#[inline]
#[must_use]
pub const fn head_joint_mask_contains(mask: &[[u32; 4]; 2], joint_idx: usize) -> bool {
    if joint_idx >= MAX_AVATAR_JOINTS {
        return false;
    }
    let word = joint_idx >> 5;
    let bit = joint_idx & 31;
    (mask[word >> 2][word & 3] & (1u32 << bit)) != 0
}

fn is_node_equal_or_descendant(skeleton: &Skeleton, start_node: usize, ancestor: usize) -> bool {
    let mut cur = Some(start_node);
    let mut depth = 0usize;
    while let Some(idx) = cur {
        if idx == ancestor {
            return true;
        }
        if depth >= MAX_AVATAR_SKELETON_DEPTH || idx >= skeleton.nodes.len() {
            return false;
        }
        cur = skeleton.nodes[idx].parent;
        depth += 1;
    }
    false
}

/// Pack and sanitize up to [`MAX_AVATAR_MORPH_TARGETS`] BlendShape weights into the uniform
/// layout, clamping values to `[0.0, 1.0]` (non-finite -> `0.0`) and retaining at most
/// [`MAX_ACTIVE_MORPH_TARGETS`] strongest non-zero weights (fail-closed deterministic tie-break
/// by lower index).
///
/// Returns `(packed_weights, active_count)`.
#[must_use]
pub fn pack_active_morph_weights(weights: &[f32]) -> ([[f32; 4]; 32], usize) {
    let mut candidates: [(usize, f32); MAX_AVATAR_MORPH_TARGETS] =
        [(0, 0.0); MAX_AVATAR_MORPH_TARGETS];
    let mut cand_len = 0usize;

    for (idx, &raw) in weights.iter().take(MAX_AVATAR_MORPH_TARGETS).enumerate() {
        if !raw.is_finite() {
            continue;
        }
        let clamped = raw.clamp(0.0, 1.0);
        if clamped > 1e-5 {
            candidates[cand_len] = (idx, clamped);
            cand_len += 1;
        }
    }

    let slice = &mut candidates[..cand_len];
    if slice.len() > MAX_ACTIVE_MORPH_TARGETS {
        slice.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    }

    let active_len = slice.len().min(MAX_ACTIVE_MORPH_TARGETS);
    let mut packed = [[0.0f32; 4]; 32];
    for &(idx, w) in &slice[..active_len] {
        packed[idx >> 2][idx & 3] = w;
    }
    (packed, active_len)
}

/// Sanitize a single vertex's 4 joint indices and 4 weights fail-closed against `joint_count`.
#[inline]
#[must_use]
pub fn sanitize_vertex_skin_weights(
    raw_joints: [u16; 4],
    raw_weights: [f32; 4],
    joint_count: usize,
) -> ([u32; 4], [f32; 4]) {
    let max_joint = joint_count.min(MAX_AVATAR_JOINTS).saturating_sub(1) as u32;
    let mut joints = [0u32; 4];
    let mut weights = [0.0f32; 4];
    let mut sum = 0.0f32;

    for k in 0..4 {
        let j = u32::from(raw_joints[k]);
        let w = raw_weights[k];
        if j <= max_joint && w.is_finite() && w > 0.0 {
            joints[k] = j;
            weights[k] = w;
            sum += w;
        }
    }

    if !sum.is_finite() || sum <= 1e-6 {
        return ([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
    }
    let inv = 1.0 / sum;
    for w in &mut weights {
        *w *= inv;
    }
    (joints, weights)
}
