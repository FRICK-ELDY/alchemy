//! World mesh remount gating, StaticMesh URI submission, and pending mesh snapshot polling.
//!
//! Guarantees: generation-gated upsert/clear under `pending_world_mesh` writer lock order
//! (`pending_world_mesh -> remounted_blake3 -> remount_enqueued_static_uris`) so stale GETs
//! from prior sessions cannot pollute re-Join or MainHub empty shells. Readers load the
//! published snapshot without the writer mutex (s-1094).
//! Non-guarantees: HTTP asset download transport or GPU buffer upload (`gpu::frame_sync`).

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

use crate::mesh::CpuMesh;
use crate::scene::pose_uniforms::{
    AssetStatusUpdate, MeshRemountJob, PendingWorldMeshState, RemountedBlake3Update,
};

use super::state::SharedState;

impl SharedState {
    /// Remount-worker upsert: under `pending_world_mesh`, require matching
    /// [`Self::remount_generation`] + joined `wire_cap`, then upsert mesh **and** apply
    /// `remounted_blake3` / `asset_status` before releasing the lock (x007d / #354).
    ///
    /// Leave / host-generation invalidate under the same pending lock so a successful mesh
    /// queue cannot be followed by a stale remounted insert (which would skip the same hex on
    /// re-Join while MainHub stayed empty).
    ///
    /// Lock order: `pending_world_mesh` → `wire_cap` (brief) → `remounted_blake3` /
    /// `asset_status` (brief).
    pub fn try_apply_world_remount(
        &self,
        blake3: String,
        mesh: CpuMesh,
        job_generation: u64,
        remounted: RemountedBlake3Update,
        asset_status: AssetStatusUpdate,
    ) -> bool {
        let mut pending = self.pending_world_mesh.write();
        if self.remount_generation.load(Ordering::SeqCst) != job_generation {
            pending.abort();
            return false;
        }
        if self.wire_cap().is_none() {
            pending.abort();
            return false;
        }
        let budget_fallback_reason = pending.upsert_with_budget(blake3.clone(), mesh);
        if let Some(reason) = budget_fallback_reason {
            log::warn!(
                "mesh remount over budget (fallback box) blake3={}: {reason}",
                &blake3[..8.min(blake3.len())]
            );
            Self::apply_remounted_update(&self.remounted_blake3, RemountedBlake3Update::Unchanged);
            Self::apply_asset_status_update(&self.asset_status, AssetStatusUpdate::Set(reason));
        } else {
            Self::apply_remounted_update(&self.remounted_blake3, remounted);
            Self::apply_asset_status_update(&self.asset_status, asset_status);
        }
        pending.commit();
        self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
        true
    }

    /// Remount-worker: joined Manifest with no mesh blake3 — clear GLB cache, keep session shell.
    ///
    /// Bumps [`Self::remount_generation`] after the gate so in-flight GETs snapshotted under the
    /// old generation cannot upsert stale blake3s back into pending.
    pub fn try_apply_world_remount_clear_meshes(
        &self,
        job_generation: u64,
        remounted: RemountedBlake3Update,
        asset_status: AssetStatusUpdate,
    ) -> bool {
        let mut pending = self.pending_world_mesh.write();
        if self.remount_generation.load(Ordering::SeqCst) != job_generation {
            pending.abort();
            return false;
        }
        if self.wire_cap().is_none() {
            pending.abort();
            return false;
        }
        pending.clear_meshes_keep_session();
        self.bump_remount_generation();
        Self::apply_remounted_update(&self.remounted_blake3, remounted);
        if let Ok(mut enqueued) = self.remount_enqueued_static_uris.lock() {
            enqueued.clear();
        }
        Self::apply_asset_status_update(&self.asset_status, asset_status);
        pending.commit();
        self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
        true
    }

    /// Drop pending / remounted blake3s not in the current Manifest + StaticMesh set (#354 / s-814).
    ///
    /// Lock order matches remount apply: `pending_world_mesh` → `remounted_blake3` → `remount_enqueued_static_uris`.
    pub fn prune_pending_world_meshes(&self, keep: &HashSet<String>) {
        let mut pending = self.pending_world_mesh.write();
        if pending.empty_shell {
            pending.abort();
            return;
        }
        let before = pending.meshes.len();
        pending.retain_keys(keep);
        if let Ok(mut remounted) = self.remounted_blake3.lock() {
            remounted.retain(|blake3| keep.contains(blake3));
        }
        if let Ok(mut enqueued) = self.remount_enqueued_static_uris.lock() {
            enqueued.retain(|(blake3, _)| keep.contains(blake3));
        }
        let changed = pending.meshes.len() != before;
        if changed {
            pending.commit();
            self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
        } else {
            pending.abort();
        }
    }

    /// Install or clear the active `mesh-remount` worker sender (s-814).
    ///
    /// Installing a sender immediately enqueues any resolved `StaticMesh` URIs already present in
    /// `scene_store` (e.g. from an initial snapshot received right as the bus starts).
    pub(crate) fn set_mesh_remount_tx(
        &self,
        tx: Option<std::sync::mpsc::SyncSender<MeshRemountJob>>,
    ) {
        if let Ok(mut slot) = self.mesh_remount_tx.lock() {
            *slot = tx;
        }
        if let Ok(mut enqueued) = self.remount_enqueued_static_uris.lock() {
            enqueued.clear();
        }
        let store = self.scene_store.load();
        self.enqueue_static_mesh_remounts_from_store(&store);
    }

    /// Collect resolved `(blake3, canonical_uri)` pairs for all live `StaticMesh` entities in `scene_store` (s-814).
    pub(crate) fn static_mesh_remount_entries(&self) -> Vec<(String, String)> {
        let store = self.scene_store.load();
        alchemy_shared_sim::collect_resolved_static_mesh_uris(&store)
            .into_iter()
            .filter_map(|(_eid, uri)| {
                let b3 = alchemy_protocol::asset_uri_blob_blake3_bytes(&uri)?;
                Some((alchemy_protocol::encode_blake3_hex_32(&b3), uri))
            })
            .collect()
    }

    /// Enqueue download/authority-check jobs for any newly resolved `StaticMesh` URIs in `store` (s-814).
    ///
    /// Single source of truth for `StaticMesh` remount submission (Manifest / RoomSnapshot / live
    /// EditCommit all route here). Holds `remount_enqueued_static_uris` across retain + check +
    /// non-blocking `try_send` + insert so concurrent threads cannot double-enqueue and removed
    /// URIs are cleaned up immediately for later re-add. Must be called without holding
    /// `box_defs` or `scene_meshes` locks.
    pub(crate) fn enqueue_static_mesh_remounts_from_store(
        &self,
        store: &alchemy_shared_sim::SceneStore,
    ) {
        let resolved: Vec<(String, String)> =
            alchemy_shared_sim::collect_resolved_static_mesh_uris(store)
                .into_iter()
                .filter_map(|(_eid, uri)| {
                    let b3_bytes = alchemy_protocol::asset_uri_blob_blake3_bytes(&uri)?;
                    Some((alchemy_protocol::encode_blake3_hex_32(&b3_bytes), uri))
                })
                .collect();
        if resolved.is_empty() {
            if let Ok(mut enqueued) = self.remount_enqueued_static_uris.lock() {
                enqueued.clear();
            }
            return;
        }
        // Check `remounted_blake3` once (deduped via `active_keys`) BEFORE acquiring
        // `remount_enqueued_static_uris` so lock acquisition strictly follows
        // `pending_world_mesh -> remounted_blake3 -> remount_enqueued_static_uris`.
        let active_keys: HashSet<(String, String)> = resolved.into_iter().collect();
        let pending_to_enqueue: Vec<(String, String)> = {
            let remounted = self
                .remounted_blake3
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            active_keys
                .iter()
                .filter(|(blake3, _)| !remounted.contains(blake3))
                .cloned()
                .collect()
        };
        let tx = match self.mesh_remount_tx.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => None,
        };
        let Ok(mut enqueued) = self.remount_enqueued_static_uris.lock() else {
            return;
        };
        // Drop URIs no longer referenced by live StaticMesh components so re-adding them later retries.
        enqueued.retain(|k| active_keys.contains(k));
        let Some(tx) = tx else {
            return;
        };
        for (blake3, uri) in pending_to_enqueue {
            let key = (blake3.clone(), uri.clone());
            if enqueued.contains(&key) {
                continue;
            }
            match tx.try_send(MeshRemountJob::StaticMeshUri { blake3, uri }) {
                Ok(()) => {
                    enqueued.insert(key);
                }
                Err(err) => {
                    log::warn!("StaticMesh remount channel full/closed: {err}");
                    break;
                }
            }
        }
    }

    /// Leave: bump generation, clear remounted/status, queue empty shell — all under
    /// `pending_world_mesh` so remount cannot write back remounted after clear.
    pub(super) fn finish_leave_empty_shell(&self) {
        let mut pending = self.pending_world_mesh.write();
        self.bump_remount_generation();
        Self::apply_remounted_update(&self.remounted_blake3, RemountedBlake3Update::Clear);
        Self::apply_asset_status_update(&self.asset_status, AssetStatusUpdate::Clear);
        pending.clear_to_empty_shell();
        pending.commit();
        self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Host-generation: bump + clear remounted set under `pending_world_mesh`.
    /// GPU mesh intentionally unchanged until the next remount GET.
    pub(super) fn invalidate_remount_for_host_generation(&self) {
        let mut pending = self.pending_world_mesh.write();
        self.bump_remount_generation();
        Self::apply_remounted_update(&self.remounted_blake3, RemountedBlake3Update::Clear);
        pending.abort();
    }

    pub(super) fn apply_remounted_update(
        slot: &Mutex<HashSet<String>>,
        update: RemountedBlake3Update,
    ) {
        match update {
            RemountedBlake3Update::Unchanged => {}
            RemountedBlake3Update::Insert(hex) => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.insert(hex);
            }
            RemountedBlake3Update::Clear => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.clear();
            }
        }
    }

    pub(super) fn apply_asset_status_update(
        slot: &Mutex<Option<String>>,
        update: AssetStatusUpdate,
    ) {
        match update {
            AssetStatusUpdate::Unchanged => {}
            AssetStatusUpdate::Clear => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                *guard = None;
            }
            AssetStatusUpdate::Set(status) => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                *guard = Some(status);
            }
        }
    }

    /// If `applied_epoch` is behind the pending epoch, return a cumulative snapshot and advance.
    /// Epoch is sampled around the ArcSwap load so a concurrent writer cannot pair an older
    /// epoch with a newer map (s-1094; readers do not take the pending writer mutex).
    pub fn pending_mesh_if_newer(&self, applied_epoch: &mut u64) -> Option<PendingWorldMeshState> {
        const MAX_STABLE_READS: u8 = 8;
        for _ in 0..MAX_STABLE_READS {
            let epoch = self.pending_mesh_epoch.load(Ordering::SeqCst);
            if epoch == *applied_epoch {
                return None;
            }
            let state = (*self.pending_world_mesh.load()).clone();
            let epoch_after = self.pending_mesh_epoch.load(Ordering::SeqCst);
            if epoch == epoch_after {
                *applied_epoch = epoch;
                return Some(state);
            }
        }
        None
    }

    pub fn remounted_blake3_contains(&self, hex: &str) -> bool {
        self.remounted_blake3
            .lock()
            .ok()
            .is_some_and(|g| g.contains(hex))
    }

    /// Early-out hint before expensive GET. Authoritative apply is
    /// [`Self::try_apply_world_remount`] (mesh + remounted/status under pending lock).
    pub fn remount_apply_allowed(&self, job_generation: u64) -> bool {
        self.remount_generation.load(Ordering::SeqCst) == job_generation
            && self.wire_cap().is_some()
    }

    pub(super) fn bump_remount_generation(&self) {
        self.remount_generation.fetch_add(1, Ordering::SeqCst);
    }
}
