//! Spawn seeding, overlay/pending-spawn tracking, and Save-completion pending clear
//! (x00b8 / x00b9 / S12 / P2-6).
//!
//! Guarantees: fresh spawns roll back on props failure; trashed/pending-despawn IDs are cleared
//! before reseed; `clear_save_pending_matching` only drops IDs actually folded into Save.
//! Non-guarantees: crash durability of unsaved pending sets.

use alchemy_protocol::{edit_field_id, SceneEntry};
use alchemy_shared_sim::PropValue;

use super::super::{wire_parent, LiveEditLedger, PendingSpawn};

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
        if let Some((prop_key, value)) =
            alchemy_shared_sim::legacy_compat::legacy_half_extent_prop(entry.half_extent)
        {
            if !self
                .apply_set_field(entry.entity_id, prop_key, value)
                .is_success()
            {
                if !was_live {
                    let _ = self.store.remove_node_sparse(entry.entity_id);
                }
                return false;
            }
        }
        true
    }

    /// Restore persisted sparse node attributes (`NODE_NAME`, `NODE_ACTIVE`,
    /// `EDIT_SCOPE_OWNER_SUB`) on a seeded canonical entry (s-1104).
    pub fn seed_entry_meta(&mut self, entity_id: u32, meta: &crate::room_token::SceneEntryMeta) {
        if !meta.name.is_empty() {
            let _ = self.apply_set_field(
                entity_id,
                edit_field_id::NODE_NAME,
                PropValue::Bytes(meta.name.as_bytes().to_vec()),
            );
        }
        if !meta.active {
            let _ = self.apply_set_field(
                entity_id,
                edit_field_id::NODE_ACTIVE,
                PropValue::Bool(false),
            );
        }
        if !meta.edit_scope_owner_sub.is_empty() {
            let _ = self.apply_set_field(
                entity_id,
                edit_field_id::EDIT_SCOPE_OWNER_SUB,
                PropValue::Bytes(meta.edit_scope_owner_sub.as_bytes().to_vec()),
            );
        }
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

    /// Re-mark an overlay spawn **only if** a resync forgot its mark between CAS and physics
    /// apply (world-reused id, P2-6). Unlike an unconditional [`Self::note_overlay_spawn`] this
    /// never revives a mark that Save legitimately cleared (the row became canonical).
    pub fn reassert_overlay_if_forgotten(&mut self, entity_id: u32) {
        if self.resync_forgot_overlay.remove(&entity_id) {
            self.note_overlay_spawn(entity_id);
        }
    }

    /// Record a standalone asset SpawnTicket (`blake3` lowercase 64-hex -> JWT) for Room Save `asset_tickets` (s-1102).
    /// Returns the previous ticket (if any) for barrier-failure rollback.
    pub fn note_pending_asset_ticket(
        &mut self,
        blake3_hex: &str,
        spawn_ticket: String,
    ) -> Option<String> {
        self.pending_asset_tickets
            .insert(blake3_hex.to_ascii_lowercase(), spawn_ticket)
    }

    /// Clear only the Save-folded pending ids actually sent in `patches` (and the overlay ids
    /// snapshotted at Save start) so concurrent spawns/duplicates/despawns added during the HTTP
    /// round-trip are never lost (S12 / s-1102).
    pub fn clear_save_pending_matching(
        &mut self,
        patches: &crate::room_token::SceneSavePatches,
        saved_overlays: &[u32],
    ) {
        for s in &patches.spawns {
            self.pending_spawns.remove(&s.entry.entity_id);
        }
        for t in &patches.asset_tickets {
            let key = t.blake3.to_ascii_lowercase();
            if self
                .pending_asset_tickets
                .get(&key)
                .is_some_and(|cur| cur == &t.spawn_ticket)
            {
                self.pending_asset_tickets.remove(&key);
            }
        }
        for d in &patches.duplicates {
            self.session_duplicates.remove(&d.entry.entity_id);
            self.duplicate_committed_poses.remove(&d.entry.entity_id);
        }
        for c in &patches.created_nodes {
            self.session_created_nodes.remove(&c.entry.entity_id);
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
        // Prune unreferenced standalone asset tickets (e.g. despawned or URI-edited before Save)
        // so long-lived sessions cannot exhaust `MAX_PENDING_ASSET_TICKETS` (s-1102).
        let store = &self.store;
        self.pending_asset_tickets
            .retain(|b3, _| alchemy_shared_sim::scene_contains_blob_blake3(store, b3));
    }

    /// Clear all Save-folded pending state (used in tests / full room reset).
    #[cfg(test)]
    pub fn clear_save_pending(&mut self) {
        self.pending_spawns.clear();
        self.pending_asset_tickets.clear();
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
}
