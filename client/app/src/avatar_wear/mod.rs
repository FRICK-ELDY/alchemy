//! Summoned-avatar trigger wear access evaluation, signed `AvatarWearer` `EditBatch`
//! publication, and post-commit preview cleanup (s-1154).
//!
//! # Guarantees
//! - Resolves a world hit entity (itself or ancestor within a bounded depth) to a live,
//!   enabled [`alchemy_shared_sim::ComponentKind::AvatarRoot`] entity.
//! - Enforces client-side owner-only wear gating (`AVATAR_OWNER_SUB == local_sub`) fail-closed
//!   and surfaces explicit user-facing denial reasons on non-owner trigger.
//! - Builds an atomic 1-batch signed `EditProposal` updating the local user's `user_root`
//!   `AvatarWearer` without polluting collaborative Undo history.
//! - Despawns the summoned preview `AvatarRoot` entity **only after** receiving a local-authored
//!   `EditCommit(accepted=true)`, leaving both the prior worn avatar and summoned preview intact
//!   on rejection or transport failure (fail-closed).
//!
//! # Non-guarantees
//! - Server-side ownership enforcement (enforced independently by `host-server` s-1148 ACL).
//! - Cross-operator federation license checks or multi-preset sync (`s-1155`).

#![forbid(unsafe_code)]

mod access;
mod persistence;
mod publish;
#[cfg(test)]
mod tests;

pub use access::{evaluate_avatar_wear_access, resolve_avatar_root_entity, AvatarWearAccess};
pub use persistence::maybe_start_equipped_avatar_restore;
pub use publish::{note_avatar_wear_commit, publish_avatar_wear_proposal, AvatarWearSharedState};
