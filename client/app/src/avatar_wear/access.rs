//! Summoned `AvatarRoot` entity resolution and owner-only wear access checks (s-1154).
//!
//! # Guarantees
//! - Walks up at most [`MAX_AVATAR_ROOT_ANCESTOR_DEPTH`] parent links (cycle-safe) to find a
//!   live, enabled `AvatarRoot` entity from a world collider hit.
//! - Evaluates owner-only wear access fail-closed and reports an explicit non-owner denial
//!   message before room/permission checks so foreign avatars always show a clear rights reason.
//!
//! # Non-guarantees
//! - Cryptographic ownership verification on the host (handled by `host-server` s-1148 ACL).

#![forbid(unsafe_code)]

use alchemy_shared_sim::{
    entity_avatar_root_owner_sub, entity_avatar_root_view, EntityId, SceneStore,
};

/// Upper bound on parent hops when resolving a collider hit to an ancestor `AvatarRoot`.
const MAX_AVATAR_ROOT_ANCESTOR_DEPTH: usize = 32;

/// User-facing status shown when a non-owner triggers someone else's summoned avatar.
pub const AVATAR_WEAR_DENIED_NON_OWNER: &str =
    "Wear denied: only the avatar owner can wear this avatar";

/// Client-side evaluation of whether the local user may wear a targeted summoned `AvatarRoot`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarWearAccess {
    /// Target entity is no longer live or no longer carries an enabled valid `AvatarRoot`.
    TargetMissing,
    /// Caller owns the `AvatarRoot` (`AVATAR_OWNER_SUB == local_sub`) and live edit preconditions hold.
    Allowed,
    /// Target is live, but wearing is disallowed; carries a user-facing status reason.
    Denied(&'static str),
}

/// Resolve `hit_entity_id` (or a live ancestor) to the nearest live entity carrying a valid,
/// enabled `AvatarRoot` component (`None` when not an avatar or non-live).
#[must_use]
pub fn resolve_avatar_root_entity(scene: &SceneStore, hit_entity_id: EntityId) -> Option<EntityId> {
    if hit_entity_id == 0 || !scene.is_live(hit_entity_id) {
        return None;
    }
    let mut cur = hit_entity_id;
    for _ in 0..MAX_AVATAR_ROOT_ANCESTOR_DEPTH {
        if !scene.is_live(cur) {
            return None;
        }
        if entity_avatar_root_view(scene, cur).is_some()
            && entity_avatar_root_owner_sub(scene, cur).is_some()
        {
            return Some(cur);
        }
        let parent = scene.parent(cur)?;
        if parent == 0 || parent == cur {
            return None;
        }
        cur = parent;
    }
    None
}

/// Evaluate whether `local_sub` may wear `target_entity_id` right now (fail-closed).
///
/// Ownership (`AVATAR_OWNER_SUB == local_sub`) is checked before room/edit gates so triggering
/// another user's avatar always surfaces [`AVATAR_WEAR_DENIED_NON_OWNER`].
#[must_use]
pub fn evaluate_avatar_wear_access(
    scene: &SceneStore,
    target_entity_id: EntityId,
    local_sub: Option<&str>,
    is_live_room: bool,
    can_edit_scene: bool,
    local_user_root: EntityId,
) -> AvatarWearAccess {
    if target_entity_id == 0 || !scene.is_live(target_entity_id) {
        return AvatarWearAccess::TargetMissing;
    }
    if entity_avatar_root_view(scene, target_entity_id).is_none() {
        return AvatarWearAccess::TargetMissing;
    }
    let Some(owner_sub) = entity_avatar_root_owner_sub(scene, target_entity_id) else {
        return AvatarWearAccess::TargetMissing;
    };
    let Some(caller_sub) = local_sub.filter(|s| !s.is_empty()) else {
        return AvatarWearAccess::Denied("Wear denied: sign in required");
    };
    if caller_sub != owner_sub {
        return AvatarWearAccess::Denied(AVATAR_WEAR_DENIED_NON_OWNER);
    }
    if !is_live_room {
        return AvatarWearAccess::Denied("Wear needs Live room session");
    }
    if !can_edit_scene {
        return AvatarWearAccess::Denied("Wear needs edit permission (view-only)");
    }
    if local_user_root == 0 || !scene.is_live(local_user_root) {
        return AvatarWearAccess::Denied("Wear unavailable: user_root not ready");
    }
    AvatarWearAccess::Allowed
}
