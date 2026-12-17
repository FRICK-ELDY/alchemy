//! Optimistic CRDT edit operations, node/prefab/duplicate preparation, and batch rollback snapshots
//! (x00e0 / S11 / S12 / S13 / S26).
//!
//! Guarantees: structural mutations validate liveness/trash guards before mutating `SceneStore`;
//! component ops enqueue `SimPatch` via `SceneStore::apply`; batch rollback restores ledger state.
//! Non-guarantees: `tip` advancement (only bumped after physics barrier confirmation).

use std::collections::{HashMap, HashSet};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, export_subtree_prefab, is_trash_entity_id, remap_subtree_prefab,
    remap_subtree_with_fixed_map, ApplyOutcome, CrdtOp, DuplicatePlan, ExternalRefPolicy,
    PropValue, SubtreePrefabDocument,
};

use super::{edit_reject_for_apply, wire_parent, BatchRollbackSnapshot, LiveEditLedger};

impl LiveEditLedger {
    /// Apply quarantined Reparent into scene_store (optimistic; tip unchanged).
    ///
    /// Uses [`SceneStore::apply_sparse`] so Move does not enqueue `SimPatch`
    /// (FrameBridge dense path). Cycle / depth / stale / missing come from the store.
    /// `new_parent == TRASH_ENTITY_ID` / non-live ids are rejected — use
    /// [`Self::note_live_despawn`] for logical delete.
    pub fn apply_reparent(&mut self, child: u32, new_parent: u32) -> ApplyOutcome {
        if is_trash_entity_id(new_parent) || is_trash_entity_id(child) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !self.store.is_live(child) {
            return ApplyOutcome::RejectedMissing;
        }
        if new_parent != 0 && !self.store.is_live(new_parent) {
            return ApplyOutcome::RejectedMissing;
        }
        self.store.apply_sparse(CrdtOp::MoveNode {
            ts: self.next_ts(),
            node: child,
            new_parent: wire_parent(new_parent),
        })
    }

    /// Apply quarantined SetField into scene_store (optimistic; tip unchanged).
    ///
    /// Non-live / trashed targets → [`ApplyOutcome::RejectedMissing`].
    pub fn apply_set_field(
        &mut self,
        entity_id: u32,
        field_id: u32,
        value: PropValue,
    ) -> ApplyOutcome {
        if is_trash_entity_id(entity_id) || !self.store.is_live(entity_id) {
            return ApplyOutcome::RejectedMissing;
        }
        self.store.apply_sparse(CrdtOp::SetProperty {
            ts: self.next_ts(),
            node: entity_id,
            prop_key: field_id,
            value,
        })
    }

    /// Look up the owning live `EntityId` of an attached `component_id` (S5).
    pub fn component_owner(&self, component_id: u64) -> Option<u32> {
        self.component_owner_and_kind(component_id)
            .map(|(owner, _)| owner)
    }

    /// Look up the owning live `EntityId` and [`ComponentKind`] of an attached `component_id` (S6).
    pub fn component_owner_and_kind(
        &self,
        component_id: u64,
    ) -> Option<(u32, alchemy_shared_sim::ComponentKind)> {
        let rec = self.store.component(component_id)?;
        (rec.attached && self.store.is_live(rec.owner)).then_some((rec.owner, rec.kind))
    }

    /// Apply quarantined AttachComponent into scene_store (S5 / s-715).
    ///
    /// Uses [`SceneStore::apply`] so summary-bit kinds enqueue `SimPatch::SetAttachedBits`
    /// / `SetEnabledBits` / `SetProceduralBounds` for Arena + host cuboid sync.
    pub fn apply_attach_component(
        &mut self,
        entity_id: u32,
        component_id: u64,
        kind: alchemy_shared_sim::ComponentKind,
    ) -> ApplyOutcome {
        if component_id == 0 || is_trash_entity_id(entity_id) || !self.store.is_live(entity_id) {
            return ApplyOutcome::RejectedMissing;
        }
        let out = self.store.apply(CrdtOp::AttachComponent {
            ts: self.next_ts(),
            component_id,
            owner: entity_id,
            kind,
        });
        if out.is_success() && (component_id >> 32) == 0 {
            self.next_component_id = self.next_component_id.max(component_id.saturating_add(1));
        }
        out
    }

    /// Allocate the next deterministic session `EntityId` strictly below `USER_ROOT_ENTITY_FIRST` (S13).
    pub fn alloc_next_entity_id(&self, max_scene_entity_id: u32) -> Option<u32> {
        let mut next_eid = max_scene_entity_id.saturating_add(1).max(1);
        for &eid in self.store.entity_ids() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.reserved {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.pending_despawns {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.session_created_nodes {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        while next_eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
            let cand = next_eid;
            next_eid = next_eid.saturating_add(1);
            if cand == 0
                || is_trash_entity_id(cand)
                || self.store.contains(cand)
                || self.reserved.contains(&cand)
                || self.pending_despawns.contains(&cand)
            {
                continue;
            }
            return Some(cand);
        }
        None
    }

    /// True if `entity_id` is currently logically deleted in Trash (S13).
    #[cfg(test)]
    #[inline]
    pub fn is_trashed(&self, entity_id: u32) -> bool {
        self.store.is_trashed(entity_id)
    }

    /// Optimistically create a new Empty / Box / Sphere node in sparse `SceneStore` (S13).
    pub fn prepare_create_node(
        &mut self,
        parent_entity_id: u32,
        name: &str,
        flags: u32,
        half_extent: f32,
        primitive_kind: u32,
        max_scene_entity_id: u32,
    ) -> Option<u32> {
        if parent_entity_id != 0 && !self.store.is_live(parent_entity_id) {
            return None;
        }
        let new_eid = self.alloc_next_entity_id(max_scene_entity_id)?;
        let ts = self.next_ts();
        let outcome = self.store.apply_sparse(CrdtOp::SpawnNode {
            ts,
            node: new_eid,
            parent: wire_parent(parent_entity_id),
        });
        if !outcome.is_success() {
            return None;
        }
        let mut ok = true;
        if !name.is_empty() {
            ok &= self
                .apply_set_field(
                    new_eid,
                    edit_field_id::NODE_NAME,
                    PropValue::Bytes(name.as_bytes().to_vec()),
                )
                .is_success();
        }
        ok &= self
            .apply_set_field(new_eid, edit_field_id::NODE_ACTIVE, PropValue::Bool(true))
            .is_success();
        if flags != 0 {
            ok &= self
                .apply_set_field(new_eid, edit_field_id::FLAGS, PropValue::U32(flags))
                .is_success();
        }
        if half_extent > 0.0 && half_extent.is_finite() {
            ok &= self
                .apply_set_field(
                    new_eid,
                    edit_field_id::HALF_EXTENT,
                    PropValue::F32(half_extent),
                )
                .is_success();
        }
        if primitive_kind != alchemy_protocol::primitive_kind::EMPTY {
            ok &= self
                .apply_set_field(
                    new_eid,
                    edit_field_id::PRIMITIVE_KIND,
                    PropValue::U32(primitive_kind),
                )
                .is_success();
        }
        if !ok {
            let _ = self.store.remove_node_sparse(new_eid);
            return None;
        }
        self.session_created_nodes.insert(new_eid);
        Some(new_eid)
    }

    /// Optimistically restore a logically deleted (trashed) node back to `restore_parent` (S13).
    pub fn prepare_restore_from_trash(
        &mut self,
        entity_id: u32,
        restore_parent: u32,
    ) -> Result<(), u32> {
        use alchemy_protocol::edit_reject;
        if !self.store.contains(entity_id) {
            return Err(edit_reject::NOT_FOUND);
        }
        if !self.store.is_trashed(entity_id) {
            return Err(edit_reject::STALE_PRECONDITION);
        }
        if restore_parent != 0 && !self.store.is_live(restore_parent) {
            return Err(edit_reject::STALE_PRECONDITION);
        }
        let ts = self.next_ts();
        let outcome =
            self.store
                .restore_from_trash_sparse(entity_id, wire_parent(restore_parent), ts);
        if !outcome.is_success() {
            return Err(edit_reject_for_apply(outcome));
        }
        self.trash.forget(entity_id);
        self.pending_despawns.remove(&entity_id);
        Ok(())
    }

    /// Deterministically remap (`ExternalRefPolicy::Clear`) and optimistically materialize a
    /// [`SubtreePrefabDocument`] into sparse `SceneStore` (S13).
    ///
    /// `fixed_mesh_ids` maps `local_entity_id -> world-assigned entity_id` for nodes carrying a
    /// mesh `blake3` (already validated via `SpawnTicket` against `world-server`).
    pub fn prepare_spawn_prefab(
        &mut self,
        doc: &SubtreePrefabDocument,
        parent_entity_id: u32,
        fixed_mesh_ids: &HashMap<u32, u32>,
        max_scene_entity_id: u32,
    ) -> Option<DuplicatePlan> {
        if parent_entity_id != 0 && !self.store.is_live(parent_entity_id) {
            return None;
        }
        let mut next_eid = max_scene_entity_id.saturating_add(1).max(1);
        for &eid in self.store.entity_ids() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.reserved {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.pending_despawns {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.session_created_nodes {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in fixed_mesh_ids.values() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        let mut next_cid = self.next_component_id.max(1);
        let ts = self.next_ts();
        let mut entity_map: Vec<(u32, u32)> = Vec::with_capacity(doc.prefab.nodes.len());
        let mut used_new_eids: HashSet<u32> = HashSet::with_capacity(doc.prefab.nodes.len());
        for node in &doc.prefab.nodes {
            let new_eid = if let Some(&fixed) = fixed_mesh_ids.get(&node.entity_id) {
                if fixed == 0
                    || is_trash_entity_id(fixed)
                    || self.store.contains(fixed)
                    || used_new_eids.contains(&fixed)
                {
                    return None;
                }
                fixed
            } else {
                let mut found = None;
                while next_eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                    let cand = next_eid;
                    next_eid = next_eid.saturating_add(1);
                    if cand == 0
                        || is_trash_entity_id(cand)
                        || self.store.contains(cand)
                        || self.reserved.contains(&cand)
                        || self.pending_despawns.contains(&cand)
                        || used_new_eids.contains(&cand)
                    {
                        continue;
                    }
                    found = Some(cand);
                    break;
                }
                found?
            };
            if !used_new_eids.insert(new_eid) {
                return None;
            }
            entity_map.push((node.entity_id, new_eid));
        }
        let mut component_map: Vec<(u64, u64)> = Vec::with_capacity(doc.prefab.components.len());
        for comp in &doc.prefab.components {
            let mut found = None;
            while next_cid < u64::MAX {
                let cand = next_cid;
                next_cid = next_cid.saturating_add(1);
                if cand == 0 || self.store.component(cand).is_some() {
                    continue;
                }
                found = Some(cand);
                break;
            }
            component_map.push((comp.component_id, found?));
        }

        let plan = remap_subtree_with_fixed_map(
            &doc.prefab,
            Some(wire_parent(parent_entity_id)),
            &entity_map,
            &component_map,
            ExternalRefPolicy::Clear,
            ts,
        )?;
        if !apply_duplicate_plan_sparse(&mut self.store, &plan) {
            for &(_, new_cid) in &plan.remap.component_map {
                let _ = self.apply_detach_component(new_cid);
            }
            for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                let _ = self.store.remove_node_sparse(new_eid);
            }
            return None;
        }
        self.next_component_id = self.next_component_id.max(next_cid);
        for &(old_id, new_eid) in &plan.remap.entity_map {
            if fixed_mesh_ids.contains_key(&old_id) {
                self.overlay_entity_ids.insert(new_eid);
            } else {
                self.session_created_nodes.insert(new_eid);
            }
        }
        Some(plan)
    }

    /// Capture sparse ledger state before an atomic multi-op batch (S13).
    pub fn capture_batch_snapshot(&self) -> BatchRollbackSnapshot {
        BatchRollbackSnapshot {
            store: Box::new(self.store.clone()),
            pending_despawns: self.pending_despawns.clone(),
            session_created_nodes: self.session_created_nodes.clone(),
            session_duplicates: self.session_duplicates.clone(),
            trash: self.trash.clone(),
            next_component_id: self.next_component_id,
            grab_leases: self.grab_leases.clone(),
        }
    }

    /// Restore sparse ledger state after a failed multi-op batch (tip unchanged; S13).
    pub fn restore_batch_snapshot(&mut self, snap: &BatchRollbackSnapshot) {
        self.store = (*snap.store).clone();
        self.pending_despawns = snap.pending_despawns.clone();
        self.session_created_nodes = snap.session_created_nodes.clone();
        self.session_duplicates = snap.session_duplicates.clone();
        self.trash = snap.trash.clone();
        self.next_component_id = snap.next_component_id;
        self.grab_leases = snap.grab_leases.clone();
    }

    /// Export, deterministically remap, and optimistically apply a subtree duplicate
    /// into the host sparse `SceneStore` (S11; tip unchanged until barrier Ok).
    pub fn prepare_duplicate_subtree(
        &mut self,
        source_entity_id: u32,
        max_scene_entity_id: u32,
    ) -> Option<DuplicatePlan> {
        let prefab = export_subtree_prefab(&self.store, source_entity_id)?;
        let mut next_eid = max_scene_entity_id.saturating_add(1).max(1);
        for &eid in self.store.entity_ids() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.reserved {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.pending_despawns {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        let mut next_cid = self.next_component_id.max(1);
        let ts = self.next_ts();
        let store_ref = &self.store;
        let reserved_ref = &self.reserved;
        let despawns_ref = &self.pending_despawns;

        let plan = remap_subtree_prefab(
            &prefab,
            None,
            || {
                while next_eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                    let cand = next_eid;
                    next_eid = next_eid.saturating_add(1);
                    if cand == 0
                        || is_trash_entity_id(cand)
                        || store_ref.contains(cand)
                        || reserved_ref.contains(&cand)
                        || despawns_ref.contains(&cand)
                    {
                        continue;
                    }
                    return Some(cand);
                }
                None
            },
            || {
                while next_cid < u64::MAX {
                    let cand = next_cid;
                    next_cid = next_cid.saturating_add(1);
                    if cand == 0 || store_ref.component(cand).is_some() {
                        continue;
                    }
                    return Some(cand);
                }
                None
            },
            ExternalRefPolicy::Keep,
            ts,
        )?;

        if !apply_duplicate_plan_sparse(&mut self.store, &plan) {
            for &(_, new_cid) in &plan.remap.component_map {
                let _ = self.apply_detach_component(new_cid);
            }
            for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                let _ = self.store.remove_node_sparse(new_eid);
            }
            return None;
        }
        self.next_component_id = self.next_component_id.max(next_cid);
        for &(old_id, new_eid) in &plan.remap.entity_map {
            let root_source = self
                .session_duplicates
                .get(&old_id)
                .copied()
                .unwrap_or(old_id);
            self.session_duplicates.insert(new_eid, root_source);
            self.in_flight_duplicate_ids.insert(new_eid);
        }
        Some(plan)
    }

    /// Apply quarantined DetachComponent into scene_store (S5 / s-715).
    pub fn apply_detach_component(&mut self, component_id: u64) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        self.store.apply(CrdtOp::DetachComponent {
            ts: self.next_ts(),
            component_id,
        })
    }

    /// Apply quarantined SetComponentEnabled into scene_store (S5 / s-715).
    pub fn apply_set_component_enabled(
        &mut self,
        component_id: u64,
        enabled: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        self.store.apply(CrdtOp::SetComponentEnabled {
            ts: self.next_ts(),
            component_id,
            enabled,
        })
    }

    /// Apply quarantined component-level SetField into scene_store (S6 / s-715).
    pub fn apply_set_component_field(
        &mut self,
        component_id: u64,
        field_id: u32,
        value: PropValue,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        self.store.apply(CrdtOp::SetComponentProperty {
            ts: self.next_ts(),
            component_id,
            prop_key: field_id,
            value,
        })
    }
}
