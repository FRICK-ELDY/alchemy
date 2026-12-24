//! Barrier-failure LIFO mirror rollback for optimistic live edit operations (x00e0 / S11 / S13).
//!
//! Guarantees: reverts optimistic sparse `SceneStore` and ledger mirror mutations when FrameBridge
//! queue or physics barrier fails without advancing `tip`.
//! Non-guarantees: compensating external world-server HTTP overlay rows (handled by caller).

use super::super::{
    prop_from_field_bytes, LiveEditLedger, LogicAuthor, LogicAuthorUndo, ReadyLiveEdit,
};

impl LiveEditLedger {
    /// Atomically update `logic_authors` under the current ledger lock, optionally appending the
    /// previous entry to a per-op `undo` log carried by [`ReadyLiveEdit`] (s-940).
    pub fn apply_logic_author_with_undo(
        &mut self,
        entity_id: u32,
        editor_sub: String,
        is_privileged: bool,
        undo: Option<&mut LogicAuthorUndo>,
    ) {
        if entity_id == 0 {
            return;
        }
        let prev = self.logic_authors.insert(
            entity_id,
            LogicAuthor {
                editor_sub,
                is_privileged,
            },
        );
        if let Some(log) = undo {
            log.push((entity_id, prev));
        }
    }

    /// Restore per-op `logic_authors` entries in LIFO order when a deferred op rolls back (s-940).
    pub(crate) fn restore_logic_author_undo(&mut self, undo: &[(u32, Option<LogicAuthor>)]) {
        for (entity_id, prev) in undo.iter().rev() {
            match prev {
                Some(author) => {
                    self.logic_authors.insert(*entity_id, author.clone());
                }
                None => {
                    self.logic_authors.remove(entity_id);
                }
            }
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
                    false
                } else {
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
                            ok = false;
                            break;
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
            ReadyLiveEdit::SpawnPrefab {
                plan,
                asset_ticket_undo,
                ..
            } => {
                let mut ok = true;
                for (blake3, prev) in asset_ticket_undo.iter().rev() {
                    match prev {
                        Some(old_ticket) => {
                            self.pending_asset_tickets
                                .insert(blake3.clone(), old_ticket.clone());
                        }
                        None => {
                            self.pending_asset_tickets.remove(blake3);
                        }
                    }
                }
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
        self.restore_logic_author_undo(ready.logic_author_undo());
        if !ok {
            log::error!(
                "live edit rollback failed (tip unchanged; SSoT may stay optimistic): {:?}",
                ready.proposal().op_id
            );
        }
        ok
    }
}
