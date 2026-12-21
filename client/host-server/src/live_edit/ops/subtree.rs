//! Subtree prefab spawn, subtree duplicate, and atomic multi-op batch rollback snapshots
//! (S11 / S12 / S13).
//!
//! Guarantees: deterministic ID/component remapping before `SceneStore` apply; failed sparse
//! apply cleans up partially created nodes/components; batch snapshots restore full sparse state.
//! Non-guarantees: physics barrier confirmation or `tip` advancement.

use std::collections::{HashMap, HashSet};

use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, export_subtree_prefab, is_trash_entity_id, remap_subtree_prefab,
    remap_subtree_with_fixed_map, DuplicatePlan, ExternalRefPolicy, SubtreePrefabDocument,
};

use super::super::{wire_parent, BatchRollbackSnapshot, LiveEditLedger};

impl LiveEditLedger {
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
            logic_authors: self.logic_authors.clone(),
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
        self.logic_authors = snap.logic_authors.clone();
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
}
