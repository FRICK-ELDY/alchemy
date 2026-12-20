//! Single-node / component optimistic CRDT mutations, ID allocation, node creation, and trash restore
//! (x00e0 / S5 / S6 / S13 / s-715).
//!
//! Guarantees: liveness and trash guards run before `SceneStore` mutation; component ops route
//! through `SceneStore::apply` so `SimPatch` entries are enqueued.
//! Non-guarantees: `tip` advancement (barrier-confirmed by `HostLoop`).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{is_trash_entity_id, ApplyOutcome, CrdtOp, PropValue};

use super::super::{edit_reject_for_apply, wire_parent, LiveEditLedger};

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
        if let Some((prop_key, value)) =
            alchemy_shared_sim::legacy_compat::legacy_half_extent_prop(half_extent)
        {
            ok &= self.apply_set_field(new_eid, prop_key, value).is_success();
        }
        if primitive_kind != alchemy_protocol::primitive_kind::EMPTY {
            let (prop_key, value) =
                alchemy_shared_sim::legacy_compat::legacy_primitive_kind_prop(primitive_kind);
            ok &= self.apply_set_field(new_eid, prop_key, value).is_success();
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
}
