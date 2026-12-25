//! Client-local Humanoid IK pool and zero-allocation bridge to GPU skinning overrides (s-1151).
//!
//! Guarantees:
//! - Drives 55-bone Humanoid IK for local (Desktop / OpenXR / XR Emulator) and remote Presence
//!   avatars entirely client-locally without consuming `SceneStore` / `SimArena` slots or Zenoh
//!   30Hz wire bandwidth.
//! - Enforces `MAX_ACTIVE_AVATAR_RIGS` fail-closed and reuses [`IkScratch`] + caller-owned
//!   `local_pose_overrides` buffers for zero steady-state allocations per frame.
//! - Releases per-avatar IK state immediately on avatar departure, room Leave, host rotation,
//!   or endpoint switch.

use std::collections::HashMap;

use alchemy_client_core::avatar_import::{HumanoidBone, ALL_HUMANOID_BONES};
use alchemy_shared_sim::avatar_ik::{
    sanitize_quat, solve_humanoid_ik, AvatarIkState, HumanoidPoseSoA, HumanoidRigProfile,
    IkCalibration, IkInput, IkSafetyConfig, IkScratch, IkSolveOutcome, HUMANOID_BONE_COUNT,
};
use glam::{Mat4, Quat, Vec3};

use crate::mesh::Skeleton;

use super::ik_input::DEFAULT_EYE_TO_FLOOR_M;
use super::pool::{DEFAULT_AVATAR_TELEPORT_THRESHOLD_M, MAX_ACTIVE_AVATAR_RIGS};

struct AvatarIkEntry {
    state: AvatarIkState,
    profile: HumanoidRigProfile,
    calibration: IkCalibration,
    pose: HumanoidPoseSoA,
    seen_gen: u64,
    is_local: bool,
}

/// Cached immutable rest `(node_index, translation, scale)` per Humanoid bone for zero-decompose
/// per-frame override writes.
#[derive(Clone, Copy, Debug)]
struct CachedBoneNode {
    node_idx: usize,
    rest_translation: Vec3,
    rest_scale: Vec3,
}

#[derive(Clone, Debug)]
struct RegisteredProfile {
    profile: HumanoidRigProfile,
    calibration: IkCalibration,
    bone_nodes: [Option<CachedBoneNode>; HUMANOID_BONE_COUNT],
}

/// Bounded client-local Humanoid IK solver pool aligned with [`super::AvatarRigPool`].
pub struct AvatarIkPool {
    entries: HashMap<u32, AvatarIkEntry>,
    /// Registered per-entity skeleton profiles retained across transient `prune_unseen` frames
    /// until explicit [`Self::remove_avatar`] or [`Self::clear`].
    custom_profiles: HashMap<u32, RegisteredProfile>,
    scratch: IkScratch,
    config: IkSafetyConfig,
    max_avatars: usize,
    frame_gen: u64,
}

impl Default for AvatarIkPool {
    fn default() -> Self {
        Self::new()
    }
}

impl AvatarIkPool {
    /// Create a pool with default `MAX_ACTIVE_AVATAR_RIGS` and teleport threshold limits.
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(MAX_ACTIVE_AVATAR_RIGS, DEFAULT_AVATAR_TELEPORT_THRESHOLD_M)
    }

    /// Create a pool with explicit capacity and teleport threshold (for tests / tuning).
    #[must_use]
    pub fn with_limits(max_avatars: usize, teleport_threshold_m: f32) -> Self {
        Self {
            entries: HashMap::with_capacity(max_avatars.min(MAX_ACTIVE_AVATAR_RIGS)),
            custom_profiles: HashMap::with_capacity(max_avatars.min(MAX_ACTIVE_AVATAR_RIGS)),
            scratch: IkScratch::new(),
            config: IkSafetyConfig {
                teleport_threshold_m,
                ..IkSafetyConfig::default()
            },
            max_avatars,
            frame_gen: 0,
        }
    }

    /// Advance the frame generation before calling [`Self::upsert_and_solve`] for active avatars.
    #[inline]
    pub fn begin_frame(&mut self) {
        self.frame_gen = self.frame_gen.wrapping_add(1);
    }

    /// Register or update a decoded avatar skeleton's Humanoid rig profile for `entity_id`.
    ///
    /// Resets temporal IK history on swap so previous avatar proportions / pole continuity do
    /// not leak into the newly equipped skeleton.
    pub fn register_skeleton_profile(&mut self, entity_id: u32, skeleton: &Skeleton) {
        let profile = build_rig_profile_from_skeleton(skeleton);
        let calibration = IkCalibration::calibrate(&profile, DEFAULT_EYE_TO_FLOOR_M, None);
        let bone_nodes = cache_skeleton_bone_nodes(skeleton);
        if self.custom_profiles.contains_key(&entity_id)
            || self.custom_profiles.len() < self.max_avatars
        {
            self.custom_profiles.insert(
                entity_id,
                RegisteredProfile {
                    profile: profile.clone(),
                    calibration,
                    bone_nodes,
                },
            );
        }
        if let Some(entry) = self.entries.get_mut(&entity_id) {
            entry.state = AvatarIkState::new();
            entry.profile = profile;
            entry.calibration = calibration;
            entry.pose = HumanoidPoseSoA::identity();
        } else if self.entries.len() < self.max_avatars {
            self.entries.insert(
                entity_id,
                AvatarIkEntry {
                    state: AvatarIkState::new(),
                    profile,
                    calibration,
                    pose: HumanoidPoseSoA::identity(),
                    seen_gen: self.frame_gen,
                    is_local: false,
                },
            );
        }
    }

    /// Solve one frame of Humanoid IK for `entity_id` (zero steady-state heap allocations).
    ///
    /// Returns `None` fail-closed when the active avatar cap would be exceeded.
    pub fn upsert_and_solve(
        &mut self,
        entity_id: u32,
        is_local: bool,
        input: &IkInput,
        dt: f32,
    ) -> Option<IkSolveOutcome> {
        if let Some(entry) = self.entries.get_mut(&entity_id) {
            entry.seen_gen = self.frame_gen;
            entry.is_local = is_local;
            let out = solve_humanoid_ik(
                &entry.profile,
                &entry.calibration,
                input,
                &self.config,
                dt,
                &mut entry.state,
                &mut self.scratch,
                &mut entry.pose,
            );
            return Some(out);
        }

        if self.entries.len() >= self.max_avatars {
            return None;
        }

        let (profile, calibration) = self
            .custom_profiles
            .get(&entity_id)
            .map(|r| (r.profile.clone(), r.calibration))
            .unwrap_or_else(|| {
                (
                    HumanoidRigProfile::default_humanoid(),
                    IkCalibration::default(),
                )
            });
        let mut state = AvatarIkState::new();
        let mut pose = HumanoidPoseSoA::identity();
        let out = solve_humanoid_ik(
            &profile,
            &calibration,
            input,
            &self.config,
            dt,
            &mut state,
            &mut self.scratch,
            &mut pose,
        );
        self.entries.insert(
            entity_id,
            AvatarIkEntry {
                state,
                profile,
                calibration,
                pose,
                seen_gen: self.frame_gen,
                is_local,
            },
        );
        Some(out)
    }

    /// Release entries not observed in the current frame.
    pub fn prune_unseen(&mut self) -> usize {
        let gen = self.frame_gen;
        let before = self.entries.len();
        self.entries.retain(|_, e| e.seen_gen == gen);
        before.saturating_sub(self.entries.len())
    }

    /// Immediately remove a single entity's IK state and registered skeleton profile.
    pub fn remove_avatar(&mut self, entity_id: u32) -> bool {
        let removed_profile = self.custom_profiles.remove(&entity_id).is_some();
        let removed_entry = self.entries.remove(&entity_id).is_some();
        removed_entry || removed_profile
    }

    /// Immediately release all per-avatar IK states and registered skeleton profiles
    /// (Leave / host rotation / endpoint switch).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.custom_profiles.clear();
    }

    /// Read-only access to the latest solved 55-bone SoA pose for `entity_id`.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn pose_for(&self, entity_id: u32) -> Option<&HumanoidPoseSoA> {
        self.entries.get(&entity_id).map(|e| &e.pose)
    }

    /// Write solved 55-bone Humanoid IK local overrides for `entity_id` into `out_overrides`
    /// using cached rest TRS when registered (zero matrix decomposition, zero steady allocation).
    ///
    /// Clears `out_overrides` fail-closed when `entity_id` has no active IK pose.
    pub fn write_pose_overrides_for(
        &self,
        entity_id: u32,
        skeleton: &Skeleton,
        out_overrides: &mut Vec<(usize, Mat4)>,
    ) {
        let Some(entry) = self.entries.get(&entity_id) else {
            out_overrides.clear();
            return;
        };
        if let Some(reg) = self.custom_profiles.get(&entity_id) {
            out_overrides.clear();
            for bone in ALL_HUMANOID_BONES {
                let idx = bone.index();
                if let Some(cached) = reg.bone_nodes[idx] {
                    if cached.node_idx < skeleton.nodes.len() {
                        push_bone_override(
                            bone,
                            cached.node_idx,
                            cached.rest_translation,
                            cached.rest_scale,
                            &entry.pose,
                            out_overrides,
                        );
                    }
                }
            }
        } else {
            write_humanoid_pose_overrides(skeleton, &entry.pose, out_overrides);
        }
    }

    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn active_avatar_count(&self) -> usize {
        self.entries.len()
    }
}

/// Extract a sanitized [`HumanoidRigProfile`] from a decoded VRM/glTF [`Skeleton`].
#[must_use]
pub fn build_rig_profile_from_skeleton(skeleton: &Skeleton) -> HumanoidRigProfile {
    let mut rest_world = [None; HUMANOID_BONE_COUNT];
    let mut rest_local_pos = [Vec3::ZERO; HUMANOID_BONE_COUNT];
    let mut rest_local_rot = [Quat::IDENTITY; HUMANOID_BONE_COUNT];

    for bone in ALL_HUMANOID_BONES {
        let idx = bone.index();
        if let Some(node_idx) = skeleton.humanoid.get(bone) {
            if let Some(node) = skeleton.nodes.get(node_idx) {
                let w = node.rest_world.w_axis.truncate();
                if w.is_finite() {
                    rest_world[idx] = Some(w);
                }
                let (t, _s, r) = safe_extract_trs(node.local_transform);
                rest_local_pos[idx] = t;
                rest_local_rot[idx] = r;
            }
        }
    }

    HumanoidRigProfile::from_rest_world_positions(&rest_world, &rest_local_pos, &rest_local_rot)
}

/// Write solved 55-bone Humanoid IK rotations into a reusable `local_pose_overrides` scratch `Vec`
/// consumed by [`super::evaluate_skinned_bone_palette`].
///
/// Preserves each node's non-uniform rest scale and clears/reuses `out_overrides` capacity so
/// steady-state frames perform zero heap allocations.
pub fn write_humanoid_pose_overrides(
    skeleton: &Skeleton,
    pose: &HumanoidPoseSoA,
    out_overrides: &mut Vec<(usize, Mat4)>,
) {
    out_overrides.clear();
    for bone in ALL_HUMANOID_BONES {
        let Some(node_idx) = skeleton.humanoid.get(bone) else {
            continue;
        };
        let Some(node) = skeleton.nodes.get(node_idx) else {
            continue;
        };
        let (rest_t, rest_s, _) = safe_extract_trs(node.local_transform);
        push_bone_override(bone, node_idx, rest_t, rest_s, pose, out_overrides);
    }
}

#[inline]
fn push_bone_override(
    bone: HumanoidBone,
    node_idx: usize,
    rest_t: Vec3,
    rest_s: Vec3,
    pose: &HumanoidPoseSoA,
    out_overrides: &mut Vec<(usize, Mat4)>,
) {
    let idx = bone.index();
    if !pose.bone_valid[idx] {
        return;
    }
    let translation = if bone == HumanoidBone::Hips && pose.hips_local_pos.is_finite() {
        pose.hips_local_pos
    } else {
        rest_t
    };
    let local_m = Mat4::from_scale_rotation_translation(
        rest_s,
        sanitize_quat(pose.local_rotations[idx]),
        translation,
    );
    if local_m.is_finite() {
        out_overrides.push((node_idx, local_m));
    }
}

fn cache_skeleton_bone_nodes(skeleton: &Skeleton) -> [Option<CachedBoneNode>; HUMANOID_BONE_COUNT] {
    let mut nodes = [None; HUMANOID_BONE_COUNT];
    for bone in ALL_HUMANOID_BONES {
        let idx = bone.index();
        if let Some(node_idx) = skeleton.humanoid.get(bone) {
            if let Some(node) = skeleton.nodes.get(node_idx) {
                let (rest_translation, rest_scale, _) = safe_extract_trs(node.local_transform);
                nodes[idx] = Some(CachedBoneNode {
                    node_idx,
                    rest_translation,
                    rest_scale,
                });
            }
        }
    }
    nodes
}

#[inline]
fn safe_extract_trs(m: Mat4) -> (Vec3, Vec3, Quat) {
    if !m.is_finite() {
        return (Vec3::ZERO, Vec3::ONE, Quat::IDENTITY);
    }
    let t = m.w_axis.truncate();
    let safe_t = if t.is_finite() { t } else { Vec3::ZERO };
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
        return (safe_t, Vec3::ONE, Quat::IDENTITY);
    }
    let (scale, rot, _) = m.to_scale_rotation_translation();
    let safe_scale = if scale.is_finite() && scale.length_squared() > 1e-12 {
        scale
    } else {
        Vec3::ONE
    };
    (safe_t, safe_scale, sanitize_quat(rot))
}
