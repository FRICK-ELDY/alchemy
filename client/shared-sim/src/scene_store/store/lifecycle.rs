//! Node lifecycle, trash evacuation/restore, tombstone GC, and patch queue operations on [`SceneStore`].

use std::collections::HashMap;

use super::super::trash::TRASH_ENTITY_ID;
use super::super::{EntityId, OpTimestamp, SimPatch};
use super::state::{
    entity_as_slot, valid_parent_id, valid_spawn_id, ApplyOutcome, NodeRecord, SceneStore,
};

impl SceneStore {
    /// Remove a node property entry directly (compensating rollback of an
    /// optimistic first-write; not a CRDT op).
    pub fn remove_property(&mut self, entity_id: EntityId, prop_key: u32) -> bool {
        if !self
            .nodes
            .get(entity_id)
            .is_some_and(|n| n.props.contains_key(&prop_key))
        {
            return false;
        }
        let removed = self
            .nodes
            .get_mut(entity_id)
            .is_some_and(|n| n.props.remove(&prop_key).is_some());
        if removed {
            self.mutation_rev = self.mutation_rev.wrapping_add(1);
            if prop_key == alchemy_protocol::edit_field_id::NODE_NAME
                && self.entity_has_shader_component(entity_id)
            {
                self.shader_mutation_rev = self.shader_mutation_rev.wrapping_add(1);
            }
        }
        removed
    }

    /// Physically reclaim detached (`attached == false`) component tombstones.
    ///
    /// **Contract**: call only at a quiescence boundary (e.g. after Save / snapshot
    /// compaction) when delayed `AttachComponent` ops for those reclaimed IDs can no
    /// longer arrive; once removed, the tombstone no longer blocks ID reuse.
    ///
    /// Returns the number of reclaimed component records.
    pub fn gc_detached_components(&mut self) -> usize {
        let mut affected_owners: Vec<EntityId> = Vec::new();
        let mut count = 0usize;
        for c in self.components.values() {
            if !c.attached {
                count += 1;
                affected_owners.push(c.owner);
            }
        }
        if count == 0 {
            return 0;
        }
        self.components.retain(|_, c| c.attached);
        affected_owners.sort_unstable();
        affected_owners.dedup();
        for owner in affected_owners {
            if let Some(node) = self.nodes.get_mut(owner) {
                node.component_ids
                    .retain(|id| self.components.contains_key(id));
            }
        }
        count
    }

    /// Host / boot insert: create or replace a live node **without** LWW or
    /// [`SimPatch`] enqueue. Parent may be absent (forward-ref seed order).
    ///
    /// When `parent` is already live, runs the same cycle / depth gate as
    /// [`super::super::CrdtOp::MoveNode`] (fresh or re-seed). Fresh insert can still cycle if
    /// an ancestor already forward-refs `node` as its parent. Missing parent
    /// skips the gate — caller must not leave a permanent cycle after the
    /// full seed pass. Rejects invalid ids (`u32::MAX`, [`TRASH_ENTITY_ID`],
    /// self-parent, parent = trash / trashed node, **already-trashed `node`**).
    ///
    /// Trashed rows must be hard-removed (or revived via host
    /// `trash.forget` + remove + re-seed) — silent un-trash is forbidden.
    pub fn seed_node(&mut self, node: EntityId, parent: Option<EntityId>) -> bool {
        if !valid_spawn_id(node) {
            return false;
        }
        if self.is_trashed(node) {
            return false;
        }
        if let Some(p) = parent {
            if !valid_parent_id(p) || p == node {
                return false;
            }
            if self.is_trashed(p) {
                return false;
            }
            if self.nodes.contains(p) && self.cycle_check(node, p).is_err() {
                return false;
            }
        }
        let ts = OpTimestamp::new(self.max_lamport.saturating_add(1), 0);
        let old_parent = self.nodes.get(node).map(|n| n.parent);
        if let Some(existing) = self.nodes.get_mut(node) {
            existing.parent_ts = ts;
            existing.parent = parent;
            // Props kept on re-seed (same as live re-Spawn contract).
            if let Some(old) = old_parent {
                self.index_move_child(old, parent, node);
            }
        } else {
            self.nodes.insert(
                node,
                NodeRecord {
                    parent_ts: ts,
                    parent,
                    props: HashMap::new(),
                    component_ids: Vec::new(),
                },
            );
            self.index_insert_child(parent, node);
        }
        self.note_lamport(ts);
        self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
        if parent.is_some_and(|p| self.entity_has_shader_root(p))
            || old_parent
                .flatten()
                .is_some_and(|p| self.entity_has_shader_root(p))
            || self.entity_has_shader_component(node)
        {
            self.shader_mutation_rev = self.shader_mutation_rev.wrapping_add(1);
        }
        true
    }

    /// Remove a live node and enqueue [`SimPatch::FreeSlot`] (**Arena drain path**).
    ///
    /// Children that pointed at it become world-rooted (`parent = None`;
    /// `parent_ts` unchanged).
    ///
    /// # Who should call this
    ///
    /// Only callers that **drain** [`Self::drain_patches`] into Sim Arena (and do
    /// **not** also free via FrameBridge/physics). Host live despawn must use
    /// [`Self::remove_node_sparse`] — calling this from the facade while
    /// FrameBridge still owns dense free → **double FreeSlot**.
    ///
    /// Cost: O(direct children) via `children_by_parent` reverse index (S16).
    pub fn remove_node(&mut self, entity_id: EntityId) -> bool {
        self.remove_node_inner(entity_id, true)
    }

    /// Remove a live node **without** [`SimPatch::FreeSlot`].
    ///
    /// Trash GC / host hard-delete path: dense free stays with
    /// FrameBridge/physics until Arena drain is the sole free owner.
    pub fn remove_node_sparse(&mut self, entity_id: EntityId) -> bool {
        self.remove_node_inner(entity_id, false)
    }

    /// Logical delete: reparent direct children under a **live** restore parent
    /// (this node's live parent, else world root), then MoveNode under
    /// [`TRASH_ENTITY_ID`].
    ///
    /// Read-only gate for [`Self::move_to_trash_sparse`] (x0110).
    ///
    /// Same reject set as the mutating path's preflight (id / drift / missing /
    /// already-trashed / stale parent_ts / child evacuate cycle·depth). Does
    /// **not** mutate. On `Ok`, returns the Undo restore parent (`None` = root).
    pub fn preflight_move_to_trash_sparse(
        &self,
        entity_id: EntityId,
        ts: OpTimestamp,
    ) -> Result<Option<EntityId>, ApplyOutcome> {
        if !valid_spawn_id(entity_id) {
            return Err(ApplyOutcome::RejectedInvalidId);
        }
        if !ts.within_drift(self.max_lamport) {
            return Err(ApplyOutcome::RejectedClockDrift);
        }
        if !self.nodes.contains(entity_id) {
            return Err(ApplyOutcome::RejectedMissing);
        }
        if self.is_trashed(entity_id) {
            return Err(ApplyOutcome::RejectedStale);
        }

        let restore_parent = match self.parent(entity_id) {
            Some(p) if self.is_live(p) => Some(p),
            _ => None,
        };

        let Some(rec) = self.nodes.get(entity_id) else {
            return Err(ApplyOutcome::RejectedMissing);
        };
        if ts <= rec.parent_ts {
            return Err(ApplyOutcome::RejectedStale);
        }

        for &child in self.children_of(Some(entity_id)) {
            let Some(n) = self.nodes.get(child) else {
                continue;
            };
            if ts <= n.parent_ts {
                return Err(ApplyOutcome::RejectedStale);
            }
            if let Some(p) = restore_parent {
                self.cycle_check(child, p)?;
            }
        }
        Ok(restore_parent)
    }

    /// Child 退避 is **all-or-nothing**: preflight then apply; any failure rolls
    /// children back to `entity_id` (direct parent_ts restore — not a CRDT op).
    /// Already-trashed → [`ApplyOutcome::RejectedStale`] (no `Ok(TRASH)` misuse).
    ///
    /// Does **not** enqueue [`SimPatch`] (facade / FrameBridge dense free).
    ///
    /// Returns the parent to restore on Undo (`None` = world root). Dangling /
    /// trashed recorded parents collapse to `None` so Undo never targets a hole.
    pub fn move_to_trash_sparse(
        &mut self,
        entity_id: EntityId,
        ts: OpTimestamp,
    ) -> Result<Option<EntityId>, ApplyOutcome> {
        let restore_parent = self.preflight_move_to_trash_sparse(entity_id, ts)?;

        let snapshots: Vec<(EntityId, Option<EntityId>, OpTimestamp)> = self
            .children_of(Some(entity_id))
            .iter()
            .filter_map(|&id| self.nodes.get(id).map(|n| (id, n.parent, n.parent_ts)))
            .collect();

        let lamport_before = self.max_lamport;
        for &(child, _, _) in &snapshots {
            match self.apply_move(ts, child, restore_parent, false) {
                ApplyOutcome::Applied => {}
                other => {
                    self.restore_child_parents(&snapshots, lamport_before);
                    return Err(other);
                }
            }
        }

        let affects_shader = self.entity_has_shader_component(entity_id)
            || self
                .parent(entity_id)
                .is_some_and(|p| self.entity_has_shader_root(p));
        match self.apply_move(ts, entity_id, Some(TRASH_ENTITY_ID), false) {
            ApplyOutcome::Applied => {
                self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
                self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
                if affects_shader {
                    self.shader_mutation_rev = self.shader_mutation_rev.wrapping_add(1);
                }
                Ok(restore_parent)
            }
            other => {
                self.restore_child_parents(&snapshots, lamport_before);
                Err(other)
            }
        }
    }

    /// Restore a logically deleted (trashed) node back to `restore_parent` (`None` = root) (S13).
    ///
    /// Fail-closed:
    /// - Missing node (e.g. GC'd) → `RejectedMissing`
    /// - Already live (e.g. restored by another peer) → `RejectedStale`
    /// - Missing / trashed / cyclic `restore_parent` → `RejectedMissing` / `RejectedCycle` / `RejectedInvalidId`
    pub fn restore_from_trash_sparse(
        &mut self,
        entity_id: EntityId,
        restore_parent: Option<EntityId>,
        ts: OpTimestamp,
    ) -> ApplyOutcome {
        if !valid_spawn_id(entity_id) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !ts.within_drift(self.max_lamport) {
            return ApplyOutcome::RejectedClockDrift;
        }
        let Some(rec) = self.nodes.get(entity_id) else {
            return ApplyOutcome::RejectedMissing;
        };
        if !self.is_trashed(entity_id) {
            return ApplyOutcome::RejectedStale;
        }
        if ts <= rec.parent_ts {
            return ApplyOutcome::RejectedStale;
        }
        if let Some(p) = restore_parent {
            if !valid_parent_id(p) || p == entity_id {
                return ApplyOutcome::RejectedInvalidId;
            }
            if !self.is_live(p) {
                return ApplyOutcome::RejectedMissing;
            }
            if let Err(outcome) = self.cycle_check(entity_id, p) {
                return outcome;
            }
        }
        let affects_shader = self.entity_has_shader_component(entity_id)
            || restore_parent.is_some_and(|p| self.entity_has_shader_root(p));
        let old_parent = self.nodes.get(entity_id).map(|r| r.parent);
        if let Some(rec) = self.nodes.get_mut(entity_id) {
            rec.parent = restore_parent;
            rec.parent_ts = ts;
            if let Some(old) = old_parent {
                self.index_move_child(old, restore_parent, entity_id);
            }
            self.note_lamport(ts);
            self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
            self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
            if affects_shader {
                self.shader_mutation_rev = self.shader_mutation_rev.wrapping_add(1);
            }
            ApplyOutcome::Applied
        } else {
            ApplyOutcome::RejectedMissing
        }
    }

    /// Compensate a failed multi-child evacuate (parent / parent_ts / max_lamport).
    fn restore_child_parents(
        &mut self,
        snapshots: &[(EntityId, Option<EntityId>, OpTimestamp)],
        lamport_before: u64,
    ) {
        for &(child, old_parent, old_ts) in snapshots {
            let current_parent = self.nodes.get(child).map(|r| r.parent);
            if let Some(rec) = self.nodes.get_mut(child) {
                rec.parent = old_parent;
                rec.parent_ts = old_ts;
                if let Some(cur) = current_parent {
                    self.index_move_child(cur, old_parent, child);
                }
            }
        }
        self.max_lamport = lamport_before;
    }

    fn remove_node_inner(&mut self, entity_id: EntityId, enqueue_patches: bool) -> bool {
        if !self.nodes.contains(entity_id) {
            return false;
        }
        let affects_shader = self.entity_has_shader_component(entity_id)
            || self
                .parent(entity_id)
                .is_some_and(|p| self.entity_has_shader_root(p));
        let orphans: Vec<EntityId> = self.children_by_parent.take_children(Some(entity_id));
        let removed = self.nodes.remove(entity_id);
        if let Some(rec) = removed {
            self.index_remove_child(rec.parent, entity_id);
            for &cid in &rec.component_ids {
                if let Some(comp) = self.components.remove(&cid) {
                    if comp.attached {
                        self.kind_index_remove(comp.kind, cid);
                    }
                }
            }
        }
        for id in orphans {
            if let Some(rec) = self.nodes.get_mut(id) {
                rec.parent = None;
                self.index_insert_child(None, id);
            }
        }
        if enqueue_patches {
            self.patches.push(SimPatch::FreeSlot {
                slot: entity_as_slot(entity_id),
            });
        }
        self.mutation_rev = self.mutation_rev.wrapping_add(1);
        self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
        self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
        if affects_shader {
            self.shader_mutation_rev = self.shader_mutation_rev.wrapping_add(1);
        }
        true
    }

    /// Enqueue a dense patch (transform / bits / box / free). Does not touch
    /// sparse LWW state. Spawn/Move auto-enqueue; callers push the rest here.
    #[inline]
    pub fn enqueue_patch(&mut self, patch: SimPatch) {
        self.patches.push(patch);
    }

    /// Take the patch queue for Arena Drain (leaves the store queue empty).
    #[inline]
    pub fn drain_patches(&mut self) -> Vec<SimPatch> {
        std::mem::take(&mut self.patches)
    }
}
