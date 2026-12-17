//! Spawn/Despawn mirrors, per-operator Undo/Redo stacks, overlay/save-pending tracking,
//! and barrier-failure mirror rollback (x00b9 / x00e1 / x00e2 / x0110).
//!
//! Guarantees: `preflight_live_despawn` and `note_live_despawn` preserve SceneStore <->
//! Save-body projection invariants; `rollback_mirrors` reverts optimistic sparse mutations
//! in LIFO order on barrier failure.
//! Non-guarantees: crash durability of unsaved pending sets or production Undo Intent wiring.

use alchemy_protocol::{edit_field_id, SceneEntry};
use alchemy_shared_sim::{
    is_trash_entity_id, ApplyOutcome, PropValue, SlotTransition, SlotUndoStack,
};
#[cfg(test)]
use alchemy_shared_sim::{UndoError, TRASH_ENTITY_ID};

#[cfg(test)]
use super::HOST_ACTOR_ID;
use super::{
    prop_from_field_bytes, wire_parent, LiveEditLedger, NoteLiveDespawn, PendingSpawn,
    ReadyLiveEdit,
};

impl LiveEditLedger {
    /// Drop trash index + Save projection (and hard-remove if still under trash)
    /// so [`SceneStore::seed_node`] can insert cleanly (no silent un-trash /
    /// no stale `pending_despawns` after GC).
    fn clear_trashed_for_reseed(&mut self, entity_id: u32) {
        let under_trash = self.store.is_trashed(entity_id);
        let pending = self.pending_despawns.contains(&entity_id);
        if !under_trash && !pending {
            return;
        }
        self.trash.forget(entity_id);
        self.pending_despawns.remove(&entity_id);
        self.soft_leases.clear(entity_id);
        if under_trash {
            let _ = self.store.remove_node_sparse(entity_id);
        }
    }

    /// Record a newly spawned entity. Preserves an existing live parent if already set
    /// (`seed` with root only when absent — does not clobber a prior Reparent on re-note).
    /// Returns `false` if seed or props apply fails.
    ///
    /// Rollback on props failure: **fresh** insert → `remove_node_sparse` (no half-write).
    /// **Re-note** (`!fresh`): any props already applied in this call are **left
    /// as-is** (no snapshot undo); caller sees `false` and must not treat the note
    /// as fully successful. Same contract as [`Self::note_spawn_with_parent`].
    /// Trashed / pending-despawn ids are cleared (forget + optional hard remove)
    /// before seed — including GC'd rows that only linger in `pending_despawns`.
    #[must_use = "seed/props failure; do not ignore"]
    pub fn note_spawn(
        &mut self,
        entity_id: u32,
        flags: u32,
        color: [f32; 4],
        blake3: String,
    ) -> bool {
        self.clear_trashed_for_reseed(entity_id);
        let fresh = !self.store.contains(entity_id);
        if fresh && !self.store.seed_node(entity_id, None) {
            return false;
        }
        if !self.write_spawn_props(entity_id, flags, color, blake3) {
            if fresh {
                let _ = self.store.remove_node_sparse(entity_id);
            }
            return false;
        }
        true
    }

    /// Seed a full [`SceneEntry`] (including `half_extent` for cuboid proxies; S12).
    #[must_use = "seed/props failure; do not ignore"]
    pub fn note_spawn_entry(&mut self, entry: &SceneEntry) -> bool {
        let was_live = self.store.is_live(entry.entity_id);
        let color = [
            entry.r,
            entry.g,
            entry.b,
            if entry.a == 0.0 { 1.0 } else { entry.a },
        ];
        if !self.note_spawn_with_parent(
            entry.entity_id,
            entry.parent_entity_id,
            entry.flags,
            color,
            entry.blake3.clone(),
        ) {
            return false;
        }
        if entry.half_extent.is_finite()
            && entry.half_extent > 0.0
            && !self
                .apply_set_field(
                    entry.entity_id,
                    edit_field_id::HALF_EXTENT,
                    PropValue::F32(entry.half_extent),
                )
                .is_success()
        {
            if !was_live {
                let _ = self.store.remove_node_sparse(entry.entity_id);
            }
            return false;
        }
        true
    }

    /// Seed or overwrite including creative parent (x00b8 boot / scene install).
    /// Returns `false` if seed or props apply fails.
    ///
    /// Rollback on props failure: **fresh** insert → `remove_node_sparse` (no half-write).
    /// **Re-seed** (`was_live`): parent link from `seed_node` and any props already
    /// applied in this call are **left as-is** (no snapshot undo); caller sees
    /// `false` and must not treat the note as fully successful.
    /// Trashed / pending-despawn ids are cleared before seed (see [`Self::note_spawn`]).
    #[must_use = "seed/props failure; do not ignore"]
    pub fn note_spawn_with_parent(
        &mut self,
        entity_id: u32,
        parent_entity_id: u32,
        flags: u32,
        color: [f32; 4],
        blake3: String,
    ) -> bool {
        self.clear_trashed_for_reseed(entity_id);
        let was_live = self.store.is_live(entity_id);
        if !self
            .store
            .seed_node(entity_id, wire_parent(parent_entity_id))
        {
            return false;
        }
        if !self.write_spawn_props(entity_id, flags, color, blake3) {
            if !was_live {
                let _ = self.store.remove_node_sparse(entity_id);
            }
            return false;
        }
        true
    }

    /// Write FLAGS / COLOR / BLAKE3. Returns `false` on the first SetProperty failure
    /// (does not continue applying later fields — limits lamport advance / partial write).
    fn write_spawn_props(
        &mut self,
        entity_id: u32,
        flags: u32,
        color: [f32; 4],
        blake3: String,
    ) -> bool {
        if !self
            .apply_set_field(entity_id, edit_field_id::FLAGS, PropValue::U32(flags))
            .is_success()
        {
            return false;
        }
        if !self
            .apply_set_field(
                entity_id,
                edit_field_id::COLOR_RGBA,
                PropValue::F32x4(color),
            )
            .is_success()
        {
            return false;
        }
        if !blake3.is_empty()
            && !self
                .apply_set_field(
                    entity_id,
                    edit_field_id::BLAKE3,
                    PropValue::Bytes(blake3.into_bytes()),
                )
                .is_success()
        {
            return false;
        }
        true
    }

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

    /// Record a barrier-confirmed Reparent for the operator's undo stack (x00e1).
    ///
    /// `from_parent` / `to_parent` are wire parents (`0` = world root).
    /// Recording only — applying inverse still requires Intent / edit lane
    /// (tip + EditCommit + FrameBridge) before production use.
    ///
    /// No-op when `child` is no longer live (e.g. trash / GC raced ahead of
    /// barrier Ok) so missing ids do not re-enter the stack.
    pub fn note_reparent_undo(
        &mut self,
        operator: &[u8],
        child: u32,
        from_parent: u32,
        to_parent: u32,
    ) {
        if !self.store.is_live(child) {
            return;
        }
        if is_trash_entity_id(to_parent) {
            // Despawn undo uses [`Self::note_despawn_undo`].
            return;
        }
        let t = SlotTransition {
            child,
            from: wire_parent(from_parent),
            to: wire_parent(to_parent),
        };
        if let Some(stack) = self.undo_stacks.get_mut(operator) {
            stack.push(t);
        } else {
            let mut stack = SlotUndoStack::default();
            stack.push(t);
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
    }

    /// Record logical delete for undo (MoveNode → [`TRASH_ENTITY_ID`]).
    ///
    /// Call after a successful [`Self::note_despawn`] / [`Self::note_live_despawn`]
    /// while the node is still under trash (before GC). `from_parent` is the wire
    /// parent before trash (`0` = world root).
    ///
    /// **Test / Intent peel only** — HostLoop does not call this yet; drop
    /// `cfg(test)` when Undo Intent wires operator + first-trash `from_parent`.
    #[cfg(test)]
    pub fn note_despawn_undo(&mut self, operator: &[u8], child: u32, from_parent: u32) {
        if !self.store.is_trashed(child) {
            return;
        }
        let t = SlotTransition {
            child,
            from: wire_parent(from_parent),
            to: Some(TRASH_ENTITY_ID),
        };
        if let Some(stack) = self.undo_stacks.get_mut(operator) {
            stack.push(t);
        } else {
            let mut stack = SlotUndoStack::default();
            stack.push(t);
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
    }

    /// Drop undo/redo entries whose **`child`** is `entity_id` (session spawn cancel).
    ///
    /// Does **not** strip entries that only mention the id as `from` / `to`
    /// (parent role). Canonical trash deletes keep stack entries for restore /
    /// GC No-op.
    fn prune_undo_for_entity(&mut self, entity_id: u32) {
        self.undo_stacks.retain(|_, stack| {
            stack.discard_child(entity_id);
            stack.undo_len() > 0 || stack.redo_len() > 0
        });
    }

    /// **Test / library peel only** — sparse Move without tip / EditCommit /
    /// FrameBridge. Production must not call this until Undo Intent is wired
    /// (§3.3). Uses host-sequenced `actor_id` (0); operator key is `session_pub`.
    #[cfg(test)]
    pub fn undo_reparent(&mut self, operator: &[u8]) -> Result<Option<SlotTransition>, UndoError> {
        self.undo_reparent_sparse_peel(operator, HOST_ACTOR_ID)
    }

    /// **Test / library peel only** — see [`Self::undo_reparent`].
    #[cfg(test)]
    pub fn redo_reparent(&mut self, operator: &[u8]) -> Result<Option<SlotTransition>, UndoError> {
        self.redo_reparent_sparse_peel(operator, HOST_ACTOR_ID)
    }

    #[cfg(test)]
    fn undo_reparent_sparse_peel(
        &mut self,
        operator: &[u8],
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(mut stack) = self.undo_stacks.remove(operator) else {
            return Ok(None);
        };
        let result = stack.undo_checked_store_sparse(&mut self.store, actor_id);
        if let Ok(Some(inv)) = &result {
            // Restore-from-trash: drop Save projection + trash index.
            if self.store.is_live(inv.child) {
                self.trash.forget(inv.child);
                self.pending_despawns.remove(&inv.child);
            }
        }
        if stack.undo_len() > 0 || stack.redo_len() > 0 {
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
        result
    }

    #[cfg(test)]
    fn redo_reparent_sparse_peel(
        &mut self,
        operator: &[u8],
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(mut stack) = self.undo_stacks.remove(operator) else {
            return Ok(None);
        };
        let result = stack.redo_store_sparse(&mut self.store, actor_id);
        if stack.undo_len() > 0 || stack.redo_len() > 0 {
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
        result
    }

    #[cfg(test)]
    pub(super) fn undo_len_for(&self, operator: &[u8]) -> usize {
        self.undo_stacks
            .get(operator)
            .map(|s| s.undo_len())
            .unwrap_or(0)
    }

    /// Record a session spawn for Save body `spawns` (overlay live path skips; tests / fold residual).
    #[allow(dead_code)]
    pub fn note_pending_spawn(&mut self, pending: PendingSpawn) {
        let eid = pending.entry.entity_id;
        self.reserved.remove(&eid);
        self.pending_despawns.remove(&eid);
        self.pending_spawns.insert(eid, pending);
    }

    /// Mark an overlay CAS success (before physics). Save merges overlay, not `spawns`.
    pub fn note_overlay_spawn(&mut self, entity_id: u32) {
        self.reserved.remove(&entity_id);
        self.pending_despawns.remove(&entity_id);
        self.pending_spawns.remove(&entity_id);
        // A fresh CAS supersedes any older resync memory; a forget *after* this re-inserts.
        self.resync_forgot_overlay.remove(&entity_id);
        self.overlay_entity_ids.insert(entity_id);
    }

    pub fn is_overlay_entity(&self, entity_id: u32) -> bool {
        self.overlay_entity_ids.contains(&entity_id)
    }

    /// Drop overlay membership after world DELETE compensate / failed spawn cleanup.
    pub fn clear_overlay_entity(&mut self, entity_id: u32) {
        self.overlay_entity_ids.remove(&entity_id);
        self.resync_forgot_overlay.remove(&entity_id);
    }

    /// Drop a reserved id when spawn never reaches physics-ok (x00b9); return to freelist.
    pub fn release_reserved(&mut self, entity_id: u32) {
        if self.reserved.remove(&entity_id) {
            self.freelist.push(entity_id);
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
        self.prune_undo_for_entity(entity_id);
    }

    /// Re-mark an overlay spawn **only if** a resync forgot its mark between CAS and physics
    /// apply (world-reused id, P2-6). Unlike an unconditional [`Self::note_overlay_spawn`] this
    /// never revives a mark that Save legitimately cleared (the row became canonical).
    pub fn reassert_overlay_if_forgotten(&mut self, entity_id: u32) {
        if self.resync_forgot_overlay.remove(&entity_id) {
            self.note_overlay_spawn(entity_id);
        }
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

    /// Clear only the Save-folded pending ids actually sent in `patches` (and the overlay ids
    /// snapshotted at Save start) so concurrent spawns/duplicates/despawns added during the HTTP
    /// round-trip are never lost (S12).
    pub fn clear_save_pending_matching(
        &mut self,
        patches: &crate::room_token::SceneSavePatches,
        saved_overlays: &[u32],
    ) {
        for s in &patches.spawns {
            self.pending_spawns.remove(&s.entry.entity_id);
        }
        for d in &patches.duplicates {
            self.session_duplicates.remove(&d.entry.entity_id);
            self.duplicate_committed_poses.remove(&d.entry.entity_id);
        }
        for &eid in saved_overlays {
            self.overlay_entity_ids.remove(&eid);
            self.resync_forgot_overlay.remove(&eid);
        }
        for &entity_id in &patches.despawns {
            if self.pending_despawns.remove(&entity_id) {
                let _ = self.store.remove_node_sparse(entity_id);
                self.trash.forget(entity_id);
                self.soft_leases.clear(entity_id);
            }
        }
    }

    /// Clear all Save-folded pending state (used in tests / full room reset).
    #[cfg(test)]
    pub fn clear_save_pending(&mut self) {
        self.pending_spawns.clear();
        self.overlay_entity_ids.clear();
        self.session_duplicates.clear();
        self.in_flight_duplicate_ids.clear();
        self.duplicate_committed_poses.clear();
        self.resync_forgot_overlay.clear();
        for entity_id in self.pending_despawns.drain() {
            let _ = self.store.remove_node_sparse(entity_id);
            self.trash.forget(entity_id);
            self.soft_leases.clear(entity_id);
        }
    }

    /// Restore store after a live op that never completed barrier (tip unchanged).
    ///
    /// Returns `false` if the compensating apply failed (SSoT may remain optimistic).
    /// Callers that rolled forward several ops must invoke this in **reverse** order.
    #[must_use = "rollback failure leaves optimistic SSoT; callers must not ignore"]
    pub fn rollback_mirrors(&mut self, ready: &ReadyLiveEdit) -> bool {
        let ok = match ready {
            ReadyLiveEdit::Reparent {
                op, prev_parent, ..
            } => self
                .apply_reparent(op.child_entity_id, *prev_parent)
                .is_success(),
            ReadyLiveEdit::SetField {
                ops, prev_values, ..
            } => {
                // Reverse order so multi-axis POS / multi-field batches undo LIFO.
                if ops.len() != prev_values.len() {
                    log::error!(
                        "live edit rollback: ops/prev_values len mismatch {} vs {}",
                        ops.len(),
                        prev_values.len()
                    );
                    return false;
                }
                let mut ok = true;
                for (op, prev_value) in ops.iter().zip(prev_values.iter()).rev() {
                    // None = POS SoftLease-only (no-op) or unset sparse field (remove on rollback).
                    let Some(prev_bytes) = prev_value.as_deref() else {
                        if !alchemy_protocol::is_transform_field_id(op.field_id) {
                            let _ = self.store.remove_property(op.entity_id, op.field_id);
                        }
                        continue;
                    };
                    let Some(value) = prop_from_field_bytes(op.field_id, prev_bytes) else {
                        log::error!(
                            "live edit rollback: cannot decode prev_value field_id={} entity={}",
                            op.field_id,
                            op.entity_id
                        );
                        return false;
                    };
                    if !self
                        .apply_set_field(op.entity_id, op.field_id, value)
                        .is_success()
                    {
                        ok = false;
                    }
                }
                ok
            }
            ReadyLiveEdit::Duplicate { plan, .. } => {
                let mut ok = true;
                for &(_, new_cid) in &plan.remap.component_map {
                    if self.store.component(new_cid).is_some()
                        && !self.apply_detach_component(new_cid).is_success()
                    {
                        ok = false;
                    }
                }
                for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                    self.soft_leases.clear(new_eid);
                    self.session_duplicates.remove(&new_eid);
                    self.in_flight_duplicate_ids.remove(&new_eid);
                    self.duplicate_committed_poses.remove(&new_eid);
                    if self.store.contains(new_eid) && !self.store.remove_node_sparse(new_eid) {
                        ok = false;
                    }
                }
                ok
            }
            ReadyLiveEdit::CreateNode { entity_id, .. } => {
                self.soft_leases.clear(*entity_id);
                self.session_created_nodes.remove(entity_id);
                if self.store.contains(*entity_id) {
                    self.store.remove_node_sparse(*entity_id)
                } else {
                    true
                }
            }
            ReadyLiveEdit::RestoreFromTrash {
                entity_id,
                was_canonical,
                ..
            } => {
                if *was_canonical {
                    self.pending_despawns.insert(*entity_id);
                }
                self.note_despawn(*entity_id).is_some()
            }
            ReadyLiveEdit::SpawnPrefab { plan, .. } => {
                let mut ok = true;
                for &(_, new_cid) in &plan.remap.component_map {
                    if self.store.component(new_cid).is_some()
                        && !self.apply_detach_component(new_cid).is_success()
                    {
                        ok = false;
                    }
                }
                for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                    self.soft_leases.clear(new_eid);
                    self.session_created_nodes.remove(&new_eid);
                    self.overlay_entity_ids.remove(&new_eid);
                    if self.store.contains(new_eid) && !self.store.remove_node_sparse(new_eid) {
                        ok = false;
                    }
                }
                ok
            }
            ReadyLiveEdit::Batch { rollback, .. } => {
                self.restore_batch_snapshot(rollback);
                true
            }
        };
        if !ok {
            log::error!(
                "live edit rollback failed (tip unchanged; SSoT may stay optimistic): {:?}",
                ready.proposal().op_id
            );
        }
        ok
    }
}
