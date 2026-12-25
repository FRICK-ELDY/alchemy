//! Signed `AvatarWearer` `EditBatch` builder, Zenoh publication, post-commit preview cleanup,
//! and shared decoded avatar mesh cache (s-1154).
//!
//! # Guarantees
//! - Builds an atomic 1-batch `EditProposal` (attach/re-enable `AvatarWearer` on `local_user_root`
//!   if needed + `AVATAR_WEARER_SOURCE_NODE = 0` + `AVATAR_WEARER_ASSET_URI = alch:///blob/<blake3>`).
//! - Registers `op_id -> PendingAvatarWearCleanup` before publishing so fast `EditCommit`s are
//!   never missed, and rolls back the pending entry on publish error.
//! - Despawns the summoned preview entity via [`publish_despawn_node_no_undo`] **only** on a
//!   local-authored `EditCommit(accepted=true)`; rejections leave the preview and prior worn
//!   avatar completely untouched.
//! - Never records Undo entries for volatile `AvatarWearer` switches or preview cleanup.
//!
//! # Non-guarantees
//! - Remote blob download for uncached peer avatars (handled by asset fetch / `s-1155`).

#![forbid(unsafe_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id as fid, encode_blake3_hex_32, encode_entity_ref, EditAttachComponent, EditCommit,
    EditOp, EditSetComponentEnabled, EditSetField,
};
use alchemy_shared_sim::{
    entity_avatar_root_owner_sub, entity_avatar_root_view, ComponentId, ComponentKind, EntityId,
    SceneStore,
};
use anyhow::{anyhow, Result};

use crate::inventory::publish_edit_proposal;
use crate::mesh::CpuSkinnedMesh;
use crate::scene::{SharedState, LOCAL_USER_ROOT_UNSET};
use crate::spatial_lens::inspector_edit::publish_despawn_node_no_undo;

use super::persistence::{
    capture_wear_persist_payload, handle_restore_spawn_commit,
    spawn_persist_worn_avatar_background, EquippedAvatarPersistenceState, WearPersistPayload,
};

/// Upper bound on cached decoded `CpuSkinnedMesh` entries held in [`AvatarWearSharedState`].
const MAX_CACHED_AVATAR_MESHES: usize = 32;
/// Upper bound on in-flight wear proposals waiting for host `EditCommit` cleanup.
const MAX_PENDING_AVATAR_WEAR_OPS: usize = 64;

#[derive(Default)]
struct SkinnedMeshCache {
    map: HashMap<String, Arc<CpuSkinnedMesh>>,
    order: VecDeque<String>,
}

/// In-flight wear proposal waiting for host `EditCommit(accepted=true)` before despawning
/// the summoned preview `AvatarRoot` entity (s-1154) and persisting equipped state (s-1155).
#[derive(Clone, Debug)]
pub struct PendingAvatarWearCleanup {
    pub target_avatar_entity_id: EntityId,
    pub persist_payload: Option<WearPersistPayload>,
    /// True for auto-restore temporary spawns so a rejected wear commit still cleans up
    /// the temporary `AvatarRoot` instead of leaving an orphan at the origin (s-1155).
    pub despawn_on_reject: bool,
}

/// Thread-safe shared state owned by [`SharedState`] for summoned-avatar wearing, decoded
/// avatar mesh caching (s-1154), and account-scoped Drive/profile persistence (s-1155).
#[derive(Default)]
pub struct AvatarWearSharedState {
    /// XR Context Radial → Desktop Zenoh queue of summoned `AvatarRoot` entity IDs to wear.
    pub requests: Mutex<Vec<EntityId>>,
    /// In-flight wear proposal `op_id` → summoned preview entity to despawn after `EditCommit` accept.
    pub pending_ops: Mutex<HashMap<u64, PendingAvatarWearCleanup>>,
    /// Latest user-facing wear status message (e.g. host rejection hint) surfaced to UI/HUD.
    pub status: Mutex<Option<String>>,
    /// Account-scoped Drive / equipped_avatar persistence and auto-restore state (s-1155).
    pub persistence: EquippedAvatarPersistenceState,
    /// Decoded `CpuSkinnedMesh` FIFO-bounded cache keyed by lowercase 64-hex `blake3`.
    skinned_meshes: Mutex<SkinnedMeshCache>,
    /// Monotonic epoch bumped whenever `skinned_meshes` changes so `SceneGpu` syncs in O(1).
    skinned_meshes_epoch: AtomicU64,
}

impl AvatarWearSharedState {
    /// Create an empty [`AvatarWearSharedState`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all room-scoped queues and in-flight wear cleanup entries on room Leave / reset.
    pub fn clear_room_state(&self) {
        if let Ok(mut reqs) = self.requests.lock() {
            reqs.clear();
        }
        if let Ok(mut ops) = self.pending_ops.lock() {
            ops.clear();
        }
        if let Ok(mut st) = self.status.lock() {
            *st = None;
        }
        self.persistence.clear_room_state();
    }

    /// Immediately clear all account/operator-scoped avatar caches and bump persistence
    /// generation on logout, account switch, or operator endpoint switch (s-1155).
    pub fn clear_account_state(&self) {
        self.persistence.clear_account_state();
        if let Ok(mut cache) = self.skinned_meshes.lock() {
            if !cache.map.is_empty() {
                cache.map.clear();
                cache.order.clear();
                self.skinned_meshes_epoch.fetch_add(1, Ordering::Release);
            }
        }
        self.clear_room_state();
    }

    /// Enqueue a summoned-avatar wear request from XR for Desktop's Zenoh-owning loop.
    pub fn enqueue_request(&self, target_entity_id: EntityId) {
        if target_entity_id == 0 {
            return;
        }
        if let Ok(mut reqs) = self.requests.lock() {
            if reqs.len() < 8 {
                reqs.push(target_entity_id);
            }
        }
    }

    /// Drain all queued XR wear requests.
    pub fn drain_requests(&self) -> Vec<EntityId> {
        self.requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    /// Cache a decoded [`CpuSkinnedMesh`] under its lowercase 64-hex `blake3` digest.
    pub fn insert_skinned_mesh(&self, blake3_hex: impl Into<String>, mesh: Arc<CpuSkinnedMesh>) {
        let key = blake3_hex.into().to_ascii_lowercase();
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return;
        }
        if let Ok(mut cache) = self.skinned_meshes.lock() {
            if cache.map.contains_key(&key) {
                cache.order.retain(|existing| existing != &key);
            } else if cache.map.len() >= MAX_CACHED_AVATAR_MESHES {
                while let Some(oldest) = cache.order.pop_front() {
                    if cache.map.remove(&oldest).is_some() {
                        break;
                    }
                }
            }
            cache.order.push_back(key.clone());
            cache.map.insert(key, mesh);
            self.skinned_meshes_epoch.fetch_add(1, Ordering::Release);
        }
    }

    /// Look up a cached decoded [`CpuSkinnedMesh`] by lowercase 64-hex `blake3`.
    #[must_use]
    pub fn get_skinned_mesh(&self, blake3_hex: &str) -> Option<Arc<CpuSkinnedMesh>> {
        let cache = self.skinned_meshes.lock().ok()?;
        cache.map.get(blake3_hex).cloned()
    }

    /// Current monotonic epoch of the decoded avatar mesh cache.
    #[must_use]
    pub fn skinned_meshes_epoch(&self) -> u64 {
        self.skinned_meshes_epoch.load(Ordering::Acquire)
    }

    /// Record a user-facing wear status message.
    pub fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut slot) = self.status.lock() {
            *slot = Some(msg.into());
        }
    }

    /// Take the latest pending wear status message, if any.
    #[must_use]
    pub fn take_status(&self) -> Option<String> {
        self.status.lock().ok().and_then(|mut s| s.take())
    }
}

/// Fail-closed validation errors when constructing an avatar wear `EditBatch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarWearBuildError {
    MissingUserRoot,
    MissingLocalSub,
    TargetMissing,
    NotOwner,
}

impl std::fmt::Display for AvatarWearBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingUserRoot => f.write_str("user_root is not ready"),
            Self::MissingLocalSub => f.write_str("sign in required"),
            Self::TargetMissing => f.write_str("target avatar is no longer in the room"),
            Self::NotOwner => f.write_str("only the avatar owner can wear this avatar"),
        }
    }
}

impl std::error::Error for AvatarWearBuildError {}

/// Find the deterministic (minimum `ComponentId`) attached `AvatarWearer` component on `user_root`.
fn find_attached_avatar_wearer(
    scene: &SceneStore,
    user_root: EntityId,
) -> Option<(ComponentId, bool)> {
    scene
        .entity_components(user_root)
        .filter(|rec| rec.attached && rec.kind == ComponentKind::AvatarWearer)
        .min_by_key(|rec| rec.id)
        .map(|rec| (rec.id, rec.enabled))
}

/// Build the atomic `EditBatch` ops that equip `target_avatar_entity_id` onto `user_root` (s-1154).
///
/// Sets `AVATAR_WEARER_SOURCE_NODE = 0` and `AVATAR_WEARER_ASSET_URI = alch:///blob/<blake3>`
/// so the subsequent preview `Despawn` leaves no dangling `EntityRef` while still satisfying
/// `host-server`'s `owned_avatar_root_contains_blake3` ACL check at wear-commit time.
pub fn build_avatar_wear_batch_ops<F>(
    scene: &SceneStore,
    user_root: EntityId,
    target_avatar_entity_id: EntityId,
    local_sub: &str,
    alloc_component_id: F,
) -> std::result::Result<Vec<EditOp>, AvatarWearBuildError>
where
    F: FnOnce() -> ComponentId,
{
    if user_root == 0 || user_root == LOCAL_USER_ROOT_UNSET || !scene.is_live(user_root) {
        return Err(AvatarWearBuildError::MissingUserRoot);
    }
    if local_sub.is_empty() {
        return Err(AvatarWearBuildError::MissingLocalSub);
    }
    if target_avatar_entity_id == 0 || !scene.is_live(target_avatar_entity_id) {
        return Err(AvatarWearBuildError::TargetMissing);
    }
    let Some(view) = entity_avatar_root_view(scene, target_avatar_entity_id) else {
        return Err(AvatarWearBuildError::TargetMissing);
    };
    let Some(owner_sub) = entity_avatar_root_owner_sub(scene, target_avatar_entity_id) else {
        return Err(AvatarWearBuildError::TargetMissing);
    };
    if owner_sub != local_sub {
        return Err(AvatarWearBuildError::NotOwner);
    }

    let mut ops = Vec::with_capacity(4);
    let wearer_cid = match find_attached_avatar_wearer(scene, user_root) {
        Some((cid, true)) => cid,
        Some((cid, false)) => {
            ops.push(EditOp {
                op: Some(Op::SetComponentEnabled(EditSetComponentEnabled {
                    component_id: cid,
                    enabled: true,
                })),
            });
            cid
        }
        None => {
            let cid = alloc_component_id();
            ops.push(EditOp {
                op: Some(Op::AttachComponent(EditAttachComponent {
                    entity_id: user_root,
                    component_id: cid,
                    component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
                })),
            });
            cid
        }
    };

    let b3_hex = encode_blake3_hex_32(&view.blake3);
    let asset_uri = format!("alch:///blob/{b3_hex}");

    ops.push(EditOp {
        op: Some(Op::SetField(EditSetField {
            entity_id: user_root,
            component_id: wearer_cid,
            field_id: fid::AVATAR_WEARER_SOURCE_NODE,
            value: encode_entity_ref(0).to_vec(),
            expected_value_hash: Vec::new(),
        })),
    });
    ops.push(EditOp {
        op: Some(Op::SetField(EditSetField {
            entity_id: user_root,
            component_id: wearer_cid,
            field_id: fid::AVATAR_WEARER_ASSET_URI,
            value: asset_uri.into_bytes(),
            expected_value_hash: Vec::new(),
        })),
    });

    Ok(ops)
}

/// Sign and publish an atomic `EditBatch` wearing `target_avatar_entity_id` onto the local
/// user's `user_root`, registering the pending preview cleanup and background persistence
/// payload prior to publish (s-1154 / s-1155).
///
/// Does not push any entry onto `SharedState::undo_stack`.
pub fn publish_avatar_wear_proposal(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    target_avatar_entity_id: EntityId,
) -> Result<u64> {
    publish_avatar_wear_proposal_with_persist(shared, zenoh, target_avatar_entity_id, true)
}

/// Internal wear publisher allowing auto-restore (s-1155) to wear without re-PUTting the
/// already-persisted equipped avatar.
pub(super) fn publish_avatar_wear_proposal_with_persist(
    shared: &SharedState,
    zenoh: &zenoh::Session,
    target_avatar_entity_id: EntityId,
    persist_on_commit: bool,
) -> Result<u64> {
    let Some(wire_cap) = shared.wire_cap() else {
        return Err(anyhow!("no wire_cap"));
    };
    let Some((room_key, room_key_epoch)) = shared.live_room_aead() else {
        return Err(anyhow!("room_key missing"));
    };
    let local_sub = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.local_sub.clone())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("sign in required"))?;
    let user_root = shared.local_user_root();
    let scene = shared.scene_store.load();
    let actor_id = shared.local_actor_id();
    let ops = build_avatar_wear_batch_ops(
        &scene,
        user_root,
        target_avatar_entity_id,
        &local_sub,
        || alchemy_client_core::undo_stack::allocate_undo_component_id(actor_id),
    )
    .map_err(|err| anyhow!("avatar wear rejected: {err}"))?;

    let persist_payload = if persist_on_commit {
        entity_avatar_root_view(&scene, target_avatar_entity_id)
            .map(|v| encode_blake3_hex_32(&v.blake3))
            .and_then(|b3| capture_wear_persist_payload(shared, target_avatar_entity_id, b3))
    } else {
        None
    };

    let room_id = shared.get_room_id();
    let proposal = {
        let Ok(mut gate) = shared.intent_session.lock() else {
            return Err(anyhow!("intent_session lock failed"));
        };
        let Some(intent) = gate.as_mut() else {
            return Err(anyhow!("Intent session required"));
        };
        let base_scene_rev = shared
            .last_edit_scene_rev
            .lock()
            .ok()
            .and_then(|g| *g)
            .unwrap_or(0);
        intent.sign_edit_batch(room_id.as_ref(), base_scene_rev, ops)
    };
    let op_id = proposal.op_id;

    if let Ok(mut pending) = shared.avatar_wear.pending_ops.lock() {
        if pending.len() >= MAX_PENDING_AVATAR_WEAR_OPS {
            if let Some(&oldest_op_id) = pending.keys().min() {
                pending.remove(&oldest_op_id);
            }
        }
        pending.insert(
            op_id,
            PendingAvatarWearCleanup {
                target_avatar_entity_id,
                persist_payload,
                despawn_on_reject: !persist_on_commit,
            },
        );
    }

    if let Err(err) = publish_edit_proposal(
        zenoh,
        room_id.as_ref(),
        &wire_cap,
        &room_key,
        room_key_epoch,
        &proposal,
    ) {
        if let Ok(mut pending) = shared.avatar_wear.pending_ops.lock() {
            pending.remove(&op_id);
        }
        return Err(err);
    }

    Ok(op_id)
}

fn is_local_author(shared: &SharedState, commit: &EditCommit) -> bool {
    if commit.author_session_pub.len() != 32 {
        return false;
    }
    let Ok(gate) = shared.intent_session.lock() else {
        return false;
    };
    let Some(intent) = gate.as_ref() else {
        return false;
    };
    commit.author_session_pub.as_slice() == intent.session_pub().as_slice()
}

/// Pure decision helper for testing post-commit preview cleanup without a Zenoh session.
///
/// Returns `Some(target_avatar_entity_id)` to despawn **only** when `commit` is local-authored,
/// matches a pending wear `op_id`, and `commit.accepted == true`. On rejection, removes the
/// pending entry, records a failure status, and returns `None` (preview preserved fail-closed).
#[cfg(test)]
pub(super) fn resolve_avatar_wear_commit_action(
    shared: &SharedState,
    commit: &EditCommit,
) -> Option<EntityId> {
    resolve_avatar_wear_commit_outcome(shared, commit).and_then(|(eid, _)| eid)
}

fn resolve_avatar_wear_commit_outcome(
    shared: &SharedState,
    commit: &EditCommit,
) -> Option<(Option<EntityId>, Option<WearPersistPayload>)> {
    if !is_local_author(shared, commit) {
        return None;
    }
    let pending = shared
        .avatar_wear
        .pending_ops
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&commit.op_id))?;

    if !commit.accepted {
        let msg = match commit.reject_reason {
            alchemy_protocol::edit_reject::AUTH => "Wear rejected: not avatar owner",
            alchemy_protocol::edit_reject::NOT_FOUND => "Wear failed: avatar no longer exists",
            _ => "Wear rejected by host",
        };
        shared.avatar_wear.set_status(msg);
        let target = pending.target_avatar_entity_id;
        return (pending.despawn_on_reject && shared.scene_store.load().is_live(target))
            .then_some((Some(target), None));
    }

    shared.avatar_wear.set_status("Avatar equipped");
    let target = pending.target_avatar_entity_id;
    let preview_eid = shared.scene_store.load().is_live(target).then_some(target);
    Some((preview_eid, pending.persist_payload))
}

/// Post-commit hook invoked by `bus::edit::subscriber` on every verified `EditCommit` (s-1154 / s-1155).
pub fn note_avatar_wear_commit(
    shared: &Arc<SharedState>,
    zenoh: &zenoh::Session,
    commit: &EditCommit,
) {
    if is_local_author(shared, commit) && handle_restore_spawn_commit(shared, zenoh, commit) {
        return;
    }
    let Some((preview_eid, persist_payload)) = resolve_avatar_wear_commit_outcome(shared, commit)
    else {
        return;
    };
    if let Some(eid) = preview_eid {
        if let Err(err) = publish_despawn_node_no_undo(shared, zenoh, eid) {
            log::warn!("avatar wear preview despawn failed entity={eid}: {err:#}");
        }
    }
    if let Some(payload) = persist_payload {
        spawn_persist_worn_avatar_background(Arc::clone(shared), payload);
    }
}
