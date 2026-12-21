//! Logical delete (Trash), live despawn preflight/apply, and world-absent entity cleanup
//! (x00e2 / x0110 / S12 / S13 / P2-6).
//!
//! Guarantees: `preflight_live_despawn` and `note_live_despawn` preserve SceneStore <->
//! Save-body `pending_despawns` invariants and transfer `SpawnTicket` provenance to confirmed
//! duplicates when a pending-spawn source is despawned.
//! Non-guarantees: production despawn Undo recording.

use alchemy_shared_sim::{is_trash_entity_id, ApplyOutcome};

use super::super::{LiveEditLedger, NoteLiveDespawn};

impl LiveEditLedger {
    /// Logical delete: MoveNode to trash (no FreeSlot; FrameBridge owns dense free).
    ///
    /// On **first** success returns the restore parent for Undo (`None` = world
    /// root) and records [`TrashStore`]. Does **not** prune undo (use
    /// [`Self::note_despawn_undo`]). Caller owns [`Self::pending_despawns`].
    ///
    /// **Idempotent re-entry** (already trashed): returns `Some(None)` — this is
    /// **not** a restore parent. Intent wiring must keep `from_parent` from the
    /// first trash (or `note_despawn_undo`), never from a later re-entry.
    ///
    /// On failure the store is left unchanged (child 退避 is atomic). Missing /
    /// invalid ids only clear SoftLease / trash index — **no** hard remove of a
    /// still-present node after a failed evacuate.
    #[must_use = "prev_parent needed for note_despawn_undo (first trash only)"]
    pub fn note_despawn(&mut self, entity_id: u32) -> Option<Option<u32>> {
        if is_trash_entity_id(entity_id) || entity_id == u32::MAX {
            return None;
        }
        // Idempotent: already trashed — keep index / SoftLease clear; no Ok(TRASH).
        // `Some(None)` ≠ "was world-rooted"; do not feed Undo from_parent.
        if self.store.is_trashed(entity_id) {
            self.trash.note(entity_id, self.lease_tick);
            self.soft_leases.clear(entity_id);
            return Some(None);
        }
        let ts = self.next_ts();
        match self.store.move_to_trash_sparse(entity_id, ts) {
            Ok(restore_parent) => {
                self.trash.note(entity_id, self.lease_tick);
                self.soft_leases.clear(entity_id);
                Some(restore_parent)
            }
            Err(ApplyOutcome::RejectedMissing) | Err(ApplyOutcome::RejectedInvalidId) => {
                if !self.store.contains(entity_id) {
                    self.trash.forget(entity_id);
                    self.soft_leases.clear(entity_id);
                }
                None
            }
            Err(_) => None,
        }
    }

    /// Whether [`Self::note_live_despawn`] would succeed without mutating (x0110).
    ///
    /// Overlay / pending-spawn cancel and already-trashed re-entry are `true`.
    /// Canonical trash uses [`SceneStore::preflight_move_to_trash_sparse`] with
    /// the same host `next_ts` the mutating path would take. Call **before**
    /// overlay DELETE / XPBD remove so a would-be [`NoteLiveDespawn::Failed`]
    /// never follows irreversible side effects.
    #[must_use]
    pub fn preflight_live_despawn(&self, entity_id: u32) -> bool {
        if is_trash_entity_id(entity_id) || entity_id == u32::MAX {
            return false;
        }
        if self.pending_spawns.contains_key(&entity_id)
            || self.overlay_entity_ids.contains(&entity_id)
            || self.session_duplicates.contains_key(&entity_id)
        {
            return true;
        }
        if self.store.is_trashed(entity_id) {
            return true;
        }
        let ts = self.next_ts();
        self.store
            .preflight_move_to_trash_sparse(entity_id, ts)
            .is_ok()
    }

    /// Live despawn: overlay / pending spawn cancel → freelist hard remove; canonical →
    /// trash MoveNode + Save `pending_despawns` projection.
    ///
    /// Already-trashed re-entry keeps `pending_despawns` (idempotent
    /// [`NoteLiveDespawn::Trashed`]). Production HostLoop does **not** record
    /// despawn Undo yet (non-guarantee; Intent).
    ///
    /// Prefer [`Self::preflight_live_despawn`] before physics/overlay side
    /// effects. Overlay HTTP may still race after prepare; HostLoop restores
    /// XPBD from `ReadyDespawn.compensate_entry` when
    /// [`NoteLiveDespawn::Failed`] leaves sparse live.
    #[must_use = "outcome distinguishes trash / recycle / failure for tip Accept"]
    pub fn note_live_despawn(&mut self, entity_id: u32) -> NoteLiveDespawn {
        self.note_live_despawn_inner(entity_id, false)
    }

    /// Variant for `DespawnPrepare::Overlay` where world-server already deleted the overlay row;
    /// never records `pending_despawns` even if a concurrent `EditDuplicate` raced between HTTP
    /// DELETE and physics apply (S12).
    #[must_use = "outcome distinguishes trash / recycle / failure for tip Accept"]
    pub fn note_live_despawn_overlay_deleted(&mut self, entity_id: u32) -> NoteLiveDespawn {
        self.note_live_despawn_inner(entity_id, true)
    }

    fn note_live_despawn_inner(
        &mut self,
        entity_id: u32,
        overlay_already_deleted: bool,
    ) -> NoteLiveDespawn {
        self.reserved.remove(&entity_id);
        self.resync_forgot_overlay.remove(&entity_id);
        for desc_id in self.subtree_entity_ids(entity_id) {
            self.grab_leases.remove(&desc_id);
        }
        // S12: if a pending_spawn source is despawned while barrier-confirmed live duplicates
        // still depend on it, transfer its SpawnTicket to the lowest confirmed duplicate and
        // repoint sibling duplicates so Room Save keeps full SpawnTicket provenance.
        // Never promote `in_flight_duplicate_ids` (not yet confirmed in physics; may roll back).
        let removed_pending = self.pending_spawns.remove(&entity_id);
        if let Some(mut pending) = removed_pending {
            let mut dependents: Vec<u32> = self
                .session_duplicates
                .iter()
                .filter_map(|(&dup_id, &src_id)| {
                    (src_id == entity_id
                        && self.store.is_live(dup_id)
                        && !self.in_flight_duplicate_ids.contains(&dup_id))
                    .then_some(dup_id)
                })
                .collect();
            dependents.sort_unstable();
            if let Some(&promoted_id) = dependents.first() {
                self.session_duplicates.remove(&promoted_id);
                if let Some(pose) = self.duplicate_committed_poses.remove(&promoted_id) {
                    pending.entry.x = pose.x;
                    pending.entry.y = pose.y;
                    pending.entry.z = pose.z;
                    pending.entry.qx = pose.qx;
                    pending.entry.qy = pose.qy;
                    pending.entry.qz = pose.qz;
                    pending.entry.qw = pose.qw;
                    if pose.sx > 0.0 && pose.sx.is_finite() {
                        pending.entry.sx = pose.sx;
                    }
                    if pose.sy > 0.0 && pose.sy.is_finite() {
                        pending.entry.sy = pose.sy;
                    }
                    if pose.sz > 0.0 && pose.sz.is_finite() {
                        pending.entry.sz = pose.sz;
                    }
                }
                pending.entry.entity_id = promoted_id;
                self.pending_spawns.insert(promoted_id, pending);
                for &sibling_id in &dependents[1..] {
                    self.session_duplicates.insert(sibling_id, promoted_id);
                }
            }
            self.freelist.push(entity_id);
            let _ = self.store.remove_node_sparse(entity_id);
            self.trash.forget(entity_id);
            self.soft_leases.clear(entity_id);
            self.logic_authors.remove(&entity_id);
            self.prune_undo_for_entity(entity_id);
            return NoteLiveDespawn::SessionRecycled;
        }
        // S12: if an overlay source still exists in world-server (`!overlay_already_deleted`)
        // and has barrier-confirmed live duplicates, defer deletion to Save (`pending_despawns`)
        // so world-server verifies duplicates against pre-despawn `merged_entries`.
        let keep_overlay_for_dup_save = !overlay_already_deleted
            && self.overlay_entity_ids.contains(&entity_id)
            && self.has_live_duplicate_from_source(entity_id);
        let session_cancel = if keep_overlay_for_dup_save {
            self.overlay_entity_ids.remove(&entity_id);
            false
        } else {
            self.overlay_entity_ids.remove(&entity_id)
                || self.session_duplicates.remove(&entity_id).is_some()
                || overlay_already_deleted
        };
        self.in_flight_duplicate_ids.remove(&entity_id);
        self.duplicate_committed_poses.remove(&entity_id);
        if session_cancel {
            self.freelist.push(entity_id);
            let _ = self.store.remove_node_sparse(entity_id);
            self.trash.forget(entity_id);
            self.soft_leases.clear(entity_id);
            self.logic_authors.remove(&entity_id);
            self.prune_undo_for_entity(entity_id);
            NoteLiveDespawn::SessionRecycled
        } else if self.session_created_nodes.contains(&entity_id) {
            // S13: session-created nodes move to Trash (supporting Despawn Undo) without
            // emitting a world-server `pending_despawns` entry (canonical scene has no row).
            match self.note_despawn(entity_id) {
                Some(restore_parent) => NoteLiveDespawn::Trashed { restore_parent },
                None => {
                    if self.store.is_trashed(entity_id) {
                        NoteLiveDespawn::Trashed {
                            restore_parent: None,
                        }
                    } else {
                        NoteLiveDespawn::Failed
                    }
                }
            }
        } else {
            self.pending_despawns.insert(entity_id);
            match self.note_despawn(entity_id) {
                Some(restore_parent) => NoteLiveDespawn::Trashed { restore_parent },
                None => {
                    if self.store.is_trashed(entity_id) {
                        // Race: still trashed — keep Save projection.
                        NoteLiveDespawn::Trashed {
                            restore_parent: None,
                        }
                    } else {
                        // Never left the live tree — do not claim a Save delete.
                        self.pending_despawns.remove(&entity_id);
                        NoteLiveDespawn::Failed
                    }
                }
            }
        }
    }

    /// Drop every session trace of an id that the **world already lacks** (overlay DELETE
    /// committed; P2-6 resync). Never records a Save `pending_despawns` projection — the
    /// canonical world has nothing to delete, so projecting one would make Save fail.
    ///
    /// Overlay / pending-spawn ids take the [`Self::note_live_despawn`] session path
    /// (freelist recycle). If the overlay mark was already lost (concurrent Save /
    /// compensate), the row is hard-removed without touching the freelist.
    pub fn forget_world_absent_entity(&mut self, entity_id: u32) {
        let was_overlay = self.overlay_entity_ids.contains(&entity_id);
        if was_overlay {
            // World already lacks this overlay row — never defer to `pending_despawns` (S12).
            let _ = self.note_live_despawn_overlay_deleted(entity_id);
            // After the despawn (which clears stale memory): remember this forget.
            self.resync_forgot_overlay.insert(entity_id);
            return;
        }
        if self.pending_spawns.contains_key(&entity_id) {
            let _ = self.note_live_despawn(entity_id);
            return;
        }
        self.reserved.remove(&entity_id);
        self.pending_despawns.remove(&entity_id);
        self.session_duplicates.remove(&entity_id);
        let _ = self.store.remove_node_sparse(entity_id);
        self.trash.forget(entity_id);
        self.soft_leases.clear(entity_id);
        self.logic_authors.remove(&entity_id);
        self.prune_undo_for_entity(entity_id);
    }

    /// True when Failed-path must put the mesh back so SceneStore live ↔ XPBD
    /// existence stay aligned (x0110). Pure decision for HostLoop + tests.
    #[inline]
    #[must_use]
    pub fn despawn_failed_needs_physics_restore(
        physics_removed: bool,
        sparse_still_live: bool,
    ) -> bool {
        physics_removed && sparse_still_live
    }
}
