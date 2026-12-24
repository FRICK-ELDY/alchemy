//! Deterministic edit lane (`…/edit`) — Spawn/Despawn + live Reparent/SetField + Save
//! (x00b2–x00b9 / x00e0 facade / x00e2 SoftLease / x00e3 TRASH).
//!
//! Guarantees: AEAD `EditProposal` → session Ed25519 → Dual-auth / shared control rate /
//! `control_seq`; **one structural op**, or **POS_* batch** (x00f4: 1..=3 same-entity
//! unique axes in one proposal).
//! Spawn/Despawn (#305): live **session overlay CAS** (SpawnTicket on append); canonical
//! despawn stays host-local hide until Save; inbox enqueue only here; **tip + accept Commit
//! after physics/local apply in HostLoop** (inbox closed / apply fail → reject `APPLY`, tip
//! unchanged; best-effort overlay DELETE compensate on spawn inbox fail).
//! Reparent/SetField: SoftLease gate (x00e2) then quarantine then optimistic
//! [`LiveEditLedger`] → `scene_store` apply; SoftLease conflict → reject `SOFT_LEASE`
//! with `lease_holder_actor_id` (x00f3); `TRASH_ENTITY_ID` as reparent parent →
//! `NOT_FOUND` (despawn path only; x00e3); **tip + accept Commit after** FrameBridge
//! queue **and** barrier — never rewind tip; queue/barrier/inbox fail → reject `APPLY`.
//! Save (x00b7–x00b9): world packed CAS merges overlay→canonical + optional
//! pending spawns/despawns + parent/SetField; install + `force_reseal` when revision advances;
//! **tip unchanged**; accept Commit with current tip.
//!
//! Non-guarantees: arbitrary multi-op mixes; Undo UI; old inventory key removal; Spatial VCS;
//! crash durability of unsaved overlay; SoftLease ↔ physical grab;
//! **`control_seq` is committed before physics/apply** — later HostLoop `APPLY` reject
//! still leaves seq advanced (same window as inventory HTTP-era; wider now that tip waits).
//!
//! ## Submodules
//!
//! - `acl`: subtree partial ACL (`EDIT_SCOPE_OWNER_SUB`) and protection-lock checks
//! - `batch`: atomic multi-op transaction (`apply_batch`)
//! - `commit`: op classification (`OpKind`, `BatchSubOp`) and `EditCommit` signing/publication
//! - `listener`: Zenoh subscriber (`edit_listener`) and proposal gate/dispatch (`process_proposal`)
//! - `ops`: single-op appliers (`lifecycle`, `field`, `component`, `node`)
//! - `prefab`: atomic Prefab subtree spawn (`apply_spawn_prefab`)
//! - `save`: packed-CAS Save (`apply_save`) and ledger patch extraction

mod acl;
mod batch;
#[cfg(test)]
mod box_row_prefab_tests;
mod commit;
#[cfg(test)]
mod formula_collab_tests;
#[cfg(test)]
mod formula_diff_tests;
#[cfg(test)]
mod formula_tests;
#[cfg(test)]
mod lil_toon_tests;
mod listener;
#[cfg(test)]
mod mesh_renderer_materials_tests;
#[cfg(test)]
mod node_browser_spawn_tests;
mod ops;
mod prefab;
mod prefab_assets;
mod save;
#[cfg(test)]
mod shader_diff_tests;
#[cfg(test)]
mod shader_node_tests;
#[cfg(test)]
mod shader_root_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod texture_2d_tests;

#[allow(unused_imports)]
pub use acl::subtree_acl_allows;
pub(crate) use acl::{despawn_logic_author_root, logic_ring1_target_allowed};
pub use listener::edit_listener;

// Shared by unchanged `acl.rs` / `save.rs` (`use super::*;`).
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{edit_reject, EditCommit, EditProposal};
use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::live_edit::{LiveEditLedger, SharedLiveEdit};
use crate::room_token::{
    install_shared_scene_if_newer, save_overlay_to_canonical, RoomScene, SceneDuplicatePatch,
    SceneFieldPatch, SceneParentPatch, SceneSaveError, SceneSavePatches, SceneSpawnPatch,
};
use commit::{accept_commit, reject_commit, BatchSubOp, OpKind, ReadyEdit};

// Shared by unchanged `tests.rs` (`use super::*;`).
#[cfg(test)]
use crate::live_edit::ReadyLiveEdit;
#[cfg(test)]
use crate::room_token::SharedHostHttpAuth;
#[cfg(test)]
use acl::{
    op_blocked_by_context_radial_acl_locked, op_blocked_by_protection_lock,
    op_blocked_by_subtree_acl,
};
#[cfg(test)]
use alchemy_protocol::{
    EditAttachComponent, EditCreateNode, EditDetachComponent, EditDuplicate, EditReparent,
    EditRestoreFromTrash, EditSetComponentEnabled, EditSetField, UNSET_FIELD_HASH,
};
#[cfg(test)]
use alchemy_shared_sim::{actor_id_from_sub, PropValue};
#[cfg(test)]
use batch::apply_batch;
#[cfg(test)]
use commit::classify_ops;
#[cfg(test)]
use listener::process_proposal;
#[cfg(test)]
use ops::{
    apply_attach_component, apply_create_node, apply_despawn, apply_detach_component,
    apply_duplicate, apply_reparent, apply_restore_from_trash, apply_set_component_enabled,
    apply_set_field, apply_set_fields_pos, spawn_payload_ok, spawn_world_reject_reason,
};
#[cfg(test)]
use prefab::apply_spawn_prefab;
#[cfg(test)]
use save::save_patches_from_ledger;
