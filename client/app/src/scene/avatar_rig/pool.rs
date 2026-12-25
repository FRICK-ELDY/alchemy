//! Bounded per-avatar local [`AvatarRigBuffer`] pool (s-1111).

use std::collections::HashMap;

use alchemy_shared_sim::avatar_rig::{
    snap_to_anchors, step, AvatarAnchorKind, AvatarAnchorWorld, AvatarRigBuffer,
};

use super::anchors::{
    build_default_avatar_rig, is_anchor_pos_safe, AvatarAnchorInput, DEFAULT_AVATAR_RIG_BONE_COUNT,
};

/// Maximum concurrently simulated avatar rigs in the client-local pool.
pub const MAX_ACTIVE_AVATAR_RIGS: usize = 32;

/// Maximum total secondary/pinned bones across all active avatar rigs in the pool.
pub const MAX_TOTAL_AVATAR_RIG_BONES: usize = 2_048;

/// Anchor jump distance (meters) above which secondary bones snap cleanly instead of stretching.
pub const DEFAULT_AVATAR_TELEPORT_THRESHOLD_M: f32 = 3.0;

/// World gravity magnitude (m/s²) for secondary sway bones. Each bone scales it by its own
/// `gravity_power` and pulls along its own `gravity_dir` (VRM `gravityPower` / `gravityDir`).
pub const DEFAULT_RIG_GRAVITY: [f32; 3] = [0.0, -9.81, 0.0];

/// Default XPBD substep count per frame.
pub const DEFAULT_RIG_SUBSTEPS: u32 = 4;

/// Result of a single [`AvatarRigPool::upsert_and_step`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarRigStepOutcome {
    /// Newly created and snapped to initial anchors.
    Created,
    /// Updated anchors and advanced XPBD by one frame.
    Stepped,
    /// Anchor jumped past the teleport threshold; snapped to rest pose with zero velocity.
    SnappedTeleport,
    /// Skipped new registration because active avatar limit was reached (fail-closed).
    SkippedAvatarCap,
    /// Skipped new registration because total bone budget would be exceeded (fail-closed).
    SkippedBoneCap,
    /// Skipped new registration because initial anchor input contained non-finite/unsafe values.
    SkippedInvalidInput,
}

struct AvatarRigEntry {
    rig: AvatarRigBuffer,
    anchors: AvatarAnchorWorld,
    last_root: [f32; 3],
    last_head: [f32; 3],
    seen_gen: u64,
    is_local: bool,
    /// `0` for default s-1111 proxy rigs; monotonically increasing non-zero ID for custom VRM rigs.
    rig_gen: u64,
}

/// Client-local pool of per-avatar [`AvatarRigBuffer`] instances.
///
/// Guarantees bounded memory (`max_avatars`, `max_total_bones`), fail-closed quarantine of
/// non-finite anchor inputs, teleport snap recovery, and immediate cleanup on avatar departure
/// or room teardown.
pub struct AvatarRigPool {
    entries: HashMap<u32, AvatarRigEntry>,
    total_bones: usize,
    max_avatars: usize,
    max_total_bones: usize,
    teleport_threshold_sq: f32,
    frame_gen: u64,
    next_rig_gen: u64,
}

impl Default for AvatarRigPool {
    fn default() -> Self {
        Self::new()
    }
}

impl AvatarRigPool {
    /// Create a pool with default capacity and teleport limits.
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(
            MAX_ACTIVE_AVATAR_RIGS,
            MAX_TOTAL_AVATAR_RIG_BONES,
            DEFAULT_AVATAR_TELEPORT_THRESHOLD_M,
        )
    }

    /// Create a pool with explicit caps (primarily for unit tests and tuning).
    #[must_use]
    pub fn with_limits(
        max_avatars: usize,
        max_total_bones: usize,
        teleport_threshold_m: f32,
    ) -> Self {
        let safe_thresh = if teleport_threshold_m.is_finite() && teleport_threshold_m > 0.0 {
            teleport_threshold_m
        } else {
            DEFAULT_AVATAR_TELEPORT_THRESHOLD_M
        };
        Self {
            entries: HashMap::with_capacity(max_avatars.min(MAX_ACTIVE_AVATAR_RIGS)),
            total_bones: 0,
            max_avatars,
            max_total_bones,
            teleport_threshold_sq: safe_thresh * safe_thresh,
            frame_gen: 0,
            next_rig_gen: 1,
        }
    }

    /// Advance the frame generation before calling [`Self::upsert_and_step`] for active avatars.
    #[inline]
    pub fn begin_frame(&mut self) {
        self.frame_gen = self.frame_gen.wrapping_add(1);
    }

    /// Update or create an avatar's secondary-bone rig and step XPBD for the current frame.
    pub fn upsert_and_step(
        &mut self,
        entity_id: u32,
        is_local: bool,
        input: AvatarAnchorInput,
        dt: f32,
    ) -> AvatarRigStepOutcome {
        if let Some(entry) = self.entries.get_mut(&entity_id) {
            entry.seen_gen = self.frame_gen;
            entry.is_local = is_local;

            let mut teleported = false;
            if is_anchor_pos_safe(input.root) {
                if dist_sq(entry.last_root, input.root) > self.teleport_threshold_sq {
                    teleported = true;
                }
                if entry.anchors.set(AvatarAnchorKind::Root, input.root) {
                    entry.last_root = input.root;
                }
            }
            if is_anchor_pos_safe(input.head) {
                if dist_sq(entry.last_head, input.head) > self.teleport_threshold_sq {
                    teleported = true;
                }
                if entry.anchors.set(AvatarAnchorKind::Head, input.head) {
                    entry.last_head = input.head;
                }
            }
            if is_anchor_pos_safe(input.left_hand) {
                let _ = entry
                    .anchors
                    .set(AvatarAnchorKind::LeftHand, input.left_hand);
            }
            if is_anchor_pos_safe(input.right_hand) {
                let _ = entry
                    .anchors
                    .set(AvatarAnchorKind::RightHand, input.right_hand);
            }

            if teleported {
                snap_to_anchors(&mut entry.rig, &entry.anchors);
                return AvatarRigStepOutcome::SnappedTeleport;
            }

            step(
                &mut entry.rig,
                &entry.anchors,
                dt,
                DEFAULT_RIG_SUBSTEPS,
                DEFAULT_RIG_GRAVITY,
            );
            return AvatarRigStepOutcome::Stepped;
        }

        // New avatar registration — validate all four anchors fail-closed first.
        if !(is_anchor_pos_safe(input.root)
            && is_anchor_pos_safe(input.head)
            && is_anchor_pos_safe(input.left_hand)
            && is_anchor_pos_safe(input.right_hand))
        {
            return AvatarRigStepOutcome::SkippedInvalidInput;
        }
        if self.entries.len() >= self.max_avatars {
            return AvatarRigStepOutcome::SkippedAvatarCap;
        }
        if self
            .total_bones
            .saturating_add(DEFAULT_AVATAR_RIG_BONE_COUNT)
            > self.max_total_bones
        {
            return AvatarRigStepOutcome::SkippedBoneCap;
        }

        let mut anchors = AvatarAnchorWorld::default();
        if !(anchors.set(AvatarAnchorKind::Root, input.root)
            && anchors.set(AvatarAnchorKind::Head, input.head)
            && anchors.set(AvatarAnchorKind::LeftHand, input.left_hand)
            && anchors.set(AvatarAnchorKind::RightHand, input.right_hand))
        {
            return AvatarRigStepOutcome::SkippedInvalidInput;
        }

        let rig = build_default_avatar_rig(&anchors);
        let bone_count = rig.bone_count();
        if self.total_bones.saturating_add(bone_count) > self.max_total_bones {
            return AvatarRigStepOutcome::SkippedBoneCap;
        }
        self.total_bones = self.total_bones.saturating_add(bone_count);
        self.entries.insert(
            entity_id,
            AvatarRigEntry {
                rig,
                anchors,
                last_root: input.root,
                last_head: input.head,
                seen_gen: self.frame_gen,
                is_local,
                rig_gen: 0,
            },
        );
        AvatarRigStepOutcome::Created
    }

    /// Release rigs that were not observed in the current frame (avatar left room / went out of view).
    pub fn prune_unseen(&mut self) -> usize {
        let gen = self.frame_gen;
        let mut removed = 0usize;
        let mut removed_bones = 0usize;
        self.entries.retain(|_, entry| {
            if entry.seen_gen == gen {
                true
            } else {
                removed += 1;
                removed_bones = removed_bones.saturating_add(entry.rig.bone_count());
                false
            }
        });
        self.total_bones = self.total_bones.saturating_sub(removed_bones);
        removed
    }

    /// Immediately release all rigs and reset bone accounting (Leave / host rotation / endpoint switch).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bones = 0;
    }

    /// Number of currently active avatar rigs in the pool.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn active_avatar_count(&self) -> usize {
        self.entries.len()
    }

    /// Total bone count across all active avatar rigs in the pool.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn total_bone_count(&self) -> usize {
        self.total_bones
    }

    /// True when no avatar rigs are active.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Read-only access to an avatar's driven [`AvatarRigBuffer`] (skinned-mesh output port; s-1150).
    #[inline]
    #[must_use]
    pub fn rig_for(&self, entity_id: u32) -> Option<&AvatarRigBuffer> {
        self.entries.get(&entity_id).map(|e| &e.rig)
    }

    /// Register or replace an avatar's secondary-bone rig with a decoded [`AvatarRigBuffer`]
    /// (for example built from VRM `SpringBoneSpec` via `build_secondary_bone_rig_and_bindings`).
    ///
    /// Enforces `max_avatars` and `max_total_bones` caps fail-closed.
    pub fn register_custom_rig(
        &mut self,
        entity_id: u32,
        is_local: bool,
        input: AvatarAnchorInput,
        mut rig: AvatarRigBuffer,
    ) -> AvatarRigStepOutcome {
        if !(is_anchor_pos_safe(input.root)
            && is_anchor_pos_safe(input.head)
            && is_anchor_pos_safe(input.left_hand)
            && is_anchor_pos_safe(input.right_hand))
        {
            return AvatarRigStepOutcome::SkippedInvalidInput;
        }
        let mut anchors = AvatarAnchorWorld::default();
        if !(anchors.set(AvatarAnchorKind::Root, input.root)
            && anchors.set(AvatarAnchorKind::Head, input.head)
            && anchors.set(AvatarAnchorKind::LeftHand, input.left_hand)
            && anchors.set(AvatarAnchorKind::RightHand, input.right_hand))
        {
            return AvatarRigStepOutcome::SkippedInvalidInput;
        }

        let new_bones = rig.bone_count();
        let existing_bones = self
            .entries
            .get(&entity_id)
            .map_or(0, |e| e.rig.bone_count());
        if !self.entries.contains_key(&entity_id) && self.entries.len() >= self.max_avatars {
            return AvatarRigStepOutcome::SkippedAvatarCap;
        }
        let projected_bones = self
            .total_bones
            .saturating_sub(existing_bones)
            .saturating_add(new_bones);
        if projected_bones > self.max_total_bones {
            return AvatarRigStepOutcome::SkippedBoneCap;
        }

        snap_to_anchors(&mut rig, &anchors);
        self.total_bones = projected_bones;
        let rig_gen = self.next_rig_gen;
        self.next_rig_gen = self.next_rig_gen.wrapping_add(1).max(1);
        self.entries.insert(
            entity_id,
            AvatarRigEntry {
                rig,
                anchors,
                last_root: input.root,
                last_head: input.head,
                seen_gen: self.frame_gen,
                is_local,
                rig_gen,
            },
        );
        AvatarRigStepOutcome::Created
    }

    /// Return the custom rig generation ID (`0` for default proxy rigs, non-zero for custom VRM rigs).
    #[inline]
    #[must_use]
    pub fn rig_gen_for(&self, entity_id: u32) -> Option<u64> {
        self.entries.get(&entity_id).map(|e| e.rig_gen)
    }

    /// Immediately remove a single entity's rig from the pool and decrement `total_bones`.
    pub fn remove_rig(&mut self, entity_id: u32) -> bool {
        if let Some(entry) = self.entries.remove(&entity_id) {
            self.total_bones = self.total_bones.saturating_sub(entry.rig.bone_count());
            true
        } else {
            false
        }
    }

    /// Iterate all active driven rigs `(entity_id, is_local, &AvatarRigBuffer)` without allocation.
    pub fn iter_rigs(&self) -> impl Iterator<Item = (u32, bool, &AvatarRigBuffer)> {
        self.entries
            .iter()
            .map(|(&entity_id, entry)| (entity_id, entry.is_local, &entry.rig))
    }
}

#[inline]
fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}
