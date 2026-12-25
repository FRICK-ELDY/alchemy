//! Account-scoped equipped avatar Drive persistence, cross-room/restart auto-restore,
//! `(operator_scope, account_sub)` cache isolation, and generation fencing (s-1155).
//!
//! # Guarantees
//! - Persists newly worn avatars in the background (`put_back_subtree_prefab` when not yet
//!   cached in Drive → `PUT /api/v1/profile/equipped_avatar`), checking `AssetsOperatorGate`
//!   and `(auth_work_epoch, persistence_gen, assets_gate_gen, local_sub)` before and after
//!   every HTTP step so delayed responses after logout / account switch / operator retarget
//!   are discarded fail-closed.
//! - Automatically restores the account's equipped avatar once per live room entry
//!   (`GET /api/v1/profile/equipped_avatar?room_id=<room_id>` → optional blob fetch & decode
//!   → `EditSpawnPrefab` with `AVATAR_OWNER_SUB = local_sub` → wear `EditBatch` → preview
//!   `Despawn`), falling back cleanly to the default avatar on missing/deleted/revoked/error
//!   responses without blocking room entry or rendering.
//! - Immediately clears all `(operator_scope, account_sub)` Drive node caches, decoded avatar
//!   mesh caches, and in-flight restore/persist state on logout, account switch, or operator
//!   endpoint switch.
//!
//! # Non-guarantees
//! - Local-only SSoT persistence (`assets-server` is the canonical SSoT).
//! - Cross-operator federation license checks or multi-preset sync.

#![forbid(unsafe_code)]

mod persist;
mod restore;
mod state;
#[cfg(test)]
mod tests;

pub(super) use persist::spawn_persist_worn_avatar_background;
pub(super) use restore::handle_restore_spawn_commit;
pub use restore::maybe_start_equipped_avatar_restore;
pub use state::WearPersistPayload;
pub(super) use state::{capture_wear_persist_payload, EquippedAvatarPersistenceState};
