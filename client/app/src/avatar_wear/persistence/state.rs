//! Generation-fenced persistence state, `(operator_scope, account_sub)` cache isolation,
//! and pre-despawn avatar payload snapshots (s-1155).

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use alchemy_shared_sim::{EntityId, SubtreePrefabDocument};

use crate::api::refresh_vault::normalize_auth_url;
use crate::scene::SharedState;

const MAX_CACHED_DRIVE_NODES: usize = 64;
const MAX_PENDING_RESTORE_SPAWNS: usize = 16;

/// Normalized `(operator_assets_url, account_sub)` boundary key preventing cross-account or
/// cross-operator cache leakage (s-965 / s-1155).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AccountScopeKey {
    pub assets_url: String,
    pub account_sub: String,
}

impl AccountScopeKey {
    /// Construct a normalized scope key; returns `None` if either endpoint or `sub` is empty.
    #[must_use]
    pub fn new(assets_url: &str, account_sub: &str) -> Option<Self> {
        let norm_url = normalize_auth_url(assets_url.trim());
        let sub = account_sub.trim();
        if norm_url.is_empty() || sub.is_empty() {
            return None;
        }
        Some(Self {
            assets_url: norm_url,
            account_sub: sub.to_string(),
        })
    }
}

/// Snapshot captured at wear-proposal time so post-commit Drive save + `PUT` never rely on
/// the already-despawned preview entity.
#[derive(Clone, Debug)]
pub struct WearPersistPayload {
    pub avatar_blake3: String,
    pub display_name: String,
    pub subtree_doc: SubtreePrefabDocument,
    pub scope: AccountScopeKey,
    pub auth_work_epoch: u64,
    pub persistence_gen: u64,
    pub assets_gate_gen: u64,
}

/// Deduplication key so auto-restore runs at most once per `(room, user_root, account, gen)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RestoreSessionKey {
    pub room_id: String,
    pub local_user_root: EntityId,
    pub scope: AccountScopeKey,
    pub auth_work_epoch: u64,
    pub persistence_gen: u64,
}

/// In-flight auto-restore `EditSpawnPrefab` awaiting its host `EditCommit(accepted=true)`.
#[derive(Clone, Debug)]
pub(super) struct PendingRestoreSpawn {
    pub scope: AccountScopeKey,
    pub auth_work_epoch: u64,
    pub persistence_gen: u64,
    pub assets_gate_gen: u64,
}

/// Generation-fenced persistence and auto-restore state owned by [`super::super::AvatarWearSharedState`].
#[derive(Default)]
pub struct EquippedAvatarPersistenceState {
    generation: AtomicU64,
    cached_drive_nodes: Mutex<HashMap<(AccountScopeKey, String), String>>,
    restored_session: Mutex<Option<RestoreSessionKey>>,
    pending_restore_spawns: Mutex<HashMap<u64, PendingRestoreSpawn>>,
}

impl EquippedAvatarPersistenceState {
    /// Current persistence generation (bumped on logout / account switch / operator switch).
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Clear room-scoped restore tracking on room Leave / reset (keeps account Drive cache).
    pub fn clear_room_state(&self) {
        if let Ok(mut slot) = self.restored_session.lock() {
            *slot = None;
        }
        if let Ok(mut pending) = self.pending_restore_spawns.lock() {
            pending.clear();
        }
    }

    /// Immediately clear all account/operator caches and bump generation so any in-flight
    /// `GET` / `PUT` / blob-fetch response is discarded fail-closed (s-1155).
    pub fn clear_account_state(&self) -> u64 {
        let next = self
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        if let Ok(mut cache) = self.cached_drive_nodes.lock() {
            cache.clear();
        }
        self.clear_room_state();
        next
    }

    /// Look up a cached Drive `node_id` for `(scope, avatar_blake3)`.
    #[must_use]
    pub fn get_cached_drive_node_id(
        &self,
        scope: &AccountScopeKey,
        avatar_blake3: &str,
    ) -> Option<String> {
        let key = (scope.clone(), avatar_blake3.to_ascii_lowercase());
        self.cached_drive_nodes
            .lock()
            .ok()
            .and_then(|map| map.get(&key).cloned())
    }

    /// Remove a cached Drive `node_id` for `(scope, avatar_blake3)` (e.g. when server reports
    /// the cached node was deleted or lost grant).
    pub fn remove_cached_drive_node_id(&self, scope: &AccountScopeKey, avatar_blake3: &str) {
        let key = (scope.clone(), avatar_blake3.to_ascii_lowercase());
        if let Ok(mut map) = self.cached_drive_nodes.lock() {
            map.remove(&key);
        }
    }

    /// Insert a Drive `node_id` into the `(scope, avatar_blake3)` cache only if `expected_gen`
    /// is still current. Returns `false` if discarded as stale.
    pub fn insert_cached_drive_node_id(
        &self,
        expected_gen: u64,
        scope: AccountScopeKey,
        avatar_blake3: &str,
        drive_node_id: String,
    ) -> bool {
        if self.generation() != expected_gen || drive_node_id.trim().is_empty() {
            return false;
        }
        let lower = avatar_blake3.to_ascii_lowercase();
        if lower.len() != 64 || !lower.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let Ok(mut map) = self.cached_drive_nodes.lock() else {
            return false;
        };
        if self.generation() != expected_gen {
            return false;
        }
        let key = (scope, lower);
        if !map.contains_key(&key) && map.len() >= MAX_CACHED_DRIVE_NODES {
            if let Some(evict_key) = map.keys().next().cloned() {
                map.remove(&evict_key);
            }
        }
        map.insert(key, drive_node_id);
        true
    }

    /// Register a pending auto-restore `EditSpawnPrefab` op before publishing to Zenoh.
    pub(super) fn register_pending_restore_spawn(&self, op_id: u64, entry: PendingRestoreSpawn) {
        if let Ok(mut map) = self.pending_restore_spawns.lock() {
            if map.len() >= MAX_PENDING_RESTORE_SPAWNS {
                if let Some(&oldest) = map.keys().min() {
                    map.remove(&oldest);
                }
            }
            map.insert(op_id, entry);
        }
    }

    /// Remove and return a pending auto-restore spawn entry for `op_id`.
    pub(super) fn take_pending_restore_spawn(&self, op_id: u64) -> Option<PendingRestoreSpawn> {
        self.pending_restore_spawns
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&op_id))
    }

    /// Claim the one-shot restore slot for `key`. Returns `true` if this caller should run
    /// `GET /api/v1/profile/equipped_avatar`, `false` if already claimed for this room session.
    pub(super) fn claim_restore_session(&self, key: RestoreSessionKey) -> bool {
        let Ok(mut slot) = self.restored_session.lock() else {
            return false;
        };
        if slot.as_ref() == Some(&key) {
            return false;
        }
        *slot = Some(key);
        true
    }
}

/// True only when all generation fences and the active `(assets_url, local_sub)` scope still match.
pub fn persistence_fence_is_current(
    shared: &SharedState,
    scope: &AccountScopeKey,
    auth_work_epoch: u64,
    persistence_gen: u64,
    assets_gate_gen: u64,
) -> bool {
    if !shared.auth_work_is_current(auth_work_epoch) {
        return false;
    }
    if shared.avatar_wear.persistence.generation() != persistence_gen {
        return false;
    }
    if shared.assets_operator_gate_gen() != assets_gate_gen {
        return false;
    }
    let current_assets = normalize_auth_url(shared.get_assets_url().trim());
    if current_assets != scope.assets_url {
        return false;
    }
    let current_sub = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.local_sub.clone())
        .unwrap_or_default();
    current_sub == scope.account_sub
}

/// Capture the persistence payload for `target_avatar_entity_id` prior to wear commit / despawn.
pub(in crate::avatar_wear) fn capture_wear_persist_payload(
    shared: &SharedState,
    target_avatar_entity_id: EntityId,
    avatar_blake3: String,
) -> Option<WearPersistPayload> {
    let scene = shared.scene_store.load();
    let local_sub = shared.auth.lock().ok().and_then(|g| g.local_sub.clone())?;
    let assets_url = shared.get_assets_url();
    let scope = AccountScopeKey::new(&assets_url, &local_sub)?;
    let doc = {
        let world = shared.world.lock().ok();
        alchemy_shared_sim::export_subtree_prefab_document(
            &scene,
            target_avatar_entity_id,
            |eid| {
                world.as_ref().and_then(|w| {
                    w.entities
                        .get(&eid)
                        .map(|p| alchemy_shared_sim::PrefabNodeTrs {
                            translation: [p.x as f64, p.y as f64, p.z as f64],
                            rotation: [p.qx as f64, p.qy as f64, p.qz as f64, p.qw as f64],
                            scale: [p.sx as f64, p.sy as f64, p.sz as f64],
                        })
                })
            },
        )?
    };
    let display_name = scene
        .property(
            target_avatar_entity_id,
            alchemy_protocol::edit_field_id::NODE_NAME,
        )
        .and_then(|v| match v {
            alchemy_shared_sim::PropValue::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("avatar-{}", &avatar_blake3[..8.min(avatar_blake3.len())]));

    Some(WearPersistPayload {
        avatar_blake3,
        display_name,
        subtree_doc: doc,
        scope,
        auth_work_epoch: shared.auth_work_epoch(),
        persistence_gen: shared.avatar_wear.persistence.generation(),
        assets_gate_gen: shared.assets_operator_gate_gen(),
    })
}
