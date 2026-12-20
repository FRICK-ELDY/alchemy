//! In-flight Undo/Redo and pending origin CreateNode/Duplicate commit tracking for [`UndoStack`].

use alchemy_protocol::{EditCommit, EditCreateNode};

use super::record::{PendingOriginOp, UndoFlightKind, UndoRecord, UndoStack};

impl UndoStack {
    /// Register a newly published CreateNode `op_id` so host's assigned `new_entity_id` is
    /// automatically recorded on the Undo stack when `EditCommit` arrives (S13).
    pub fn note_pending_create_node(&mut self, op_id: u64, spec: EditCreateNode) {
        if self.pending_origin.len() >= self.max_depth {
            if let Some(&oldest) = self.pending_origin.keys().min() {
                self.pending_origin.remove(&oldest);
            }
        }
        self.pending_origin
            .insert(op_id, PendingOriginOp::CreateNode(spec));
    }

    /// Drop a pending origin op if Zenoh put failed after `note_pending_*` (pre-put registration).
    pub fn discard_pending_origin(&mut self, op_id: u64) -> bool {
        self.pending_origin.remove(&op_id).is_some()
    }

    /// Register a newly published Duplicate `op_id` so host's assigned `entity_remap` is
    /// automatically recorded on the Undo stack when `EditCommit` arrives (S13).
    pub fn note_pending_duplicate(
        &mut self,
        op_id: u64,
        source_entity_id: u32,
        offset_xyz: [f64; 3],
    ) {
        if self.pending_origin.len() >= self.max_depth {
            if let Some(&oldest) = self.pending_origin.keys().min() {
                self.pending_origin.remove(&oldest);
            }
        }
        self.pending_origin.insert(
            op_id,
            PendingOriginOp::Duplicate {
                source_entity_id,
                offset_xyz,
            },
        );
    }

    /// Observe an `EditCommit` for pending origin CreateNode / Duplicate ops (non-Undo/Redo).
    pub fn resolve_pending_origin(&mut self, commit: &EditCommit) {
        let Some(origin) = self.pending_origin.remove(&commit.op_id) else {
            return;
        };
        if !commit.accepted {
            return;
        }
        use alchemy_protocol::edit_op::Op;
        match origin {
            PendingOriginOp::CreateNode(spec) => {
                if let Some(Op::CreateNode(c)) = commit.ops.first().and_then(|o| o.op.as_ref()) {
                    if c.new_entity_id != 0 {
                        self.record_create_node(c.new_entity_id, spec);
                    }
                }
            }
            PendingOriginOp::Duplicate {
                source_entity_id,
                offset_xyz,
            } => {
                if let Some(Op::Duplicate(d)) = commit.ops.first().and_then(|o| o.op.as_ref()) {
                    // entity_remap is parent-before-child; reverse to despawn leaves before root.
                    let ids: Vec<u32> = d
                        .entity_remap
                        .iter()
                        .rev()
                        .map(|m| m.new_entity_id)
                        .filter(|&id| id != 0)
                        .collect();
                    if !ids.is_empty() {
                        self.record_duplicate(source_entity_id, offset_xyz, ids);
                    }
                }
            }
        }
    }

    /// Track an in-flight Undo/Redo `op_id` + record until host `EditCommit` confirms or rejects.
    pub fn note_in_flight(&mut self, op_id: u64, kind: UndoFlightKind, rec: UndoRecord) {
        if self.in_flight.len() >= self.max_depth {
            if let Some(&oldest_id) = self.in_flight.keys().min() {
                self.in_flight.remove(&oldest_id);
            }
        }
        self.in_flight.insert(op_id, (kind, rec));
    }

    /// Roll back an in-flight entry if Zenoh send itself failed before leaving the client.
    pub fn rollback_in_flight(&mut self, op_id: u64) {
        if let Some((kind, rec)) = self.in_flight.remove(&op_id) {
            match kind {
                UndoFlightKind::Undo => self.push_undo(rec),
                UndoFlightKind::Redo => self.push_redo(rec),
            }
        }
    }

    /// Resolve an in-flight Undo/Redo `op_id` on `EditCommit` (S9 / S13).
    ///
    /// - `accepted == true`: updates host-assigned IDs (e.g. `Duplicate` Redo remap) and moves
    ///   record to the opposite stack (`Undo` → `redo`, `Redo` → `undo`).
    /// - `accepted == false`: restores record to the original stack on retryable errors
    ///   (e.g. `SOFT_LEASE` / `APPLY`), or drops it on conflict / permanently gone errors
    ///   (`STALE_PRECONDITION` / `NOT_FOUND`).
    pub fn resolve_in_flight_commit(
        &mut self,
        commit: &EditCommit,
        accepted: bool,
    ) -> Option<UndoFlightKind> {
        let (kind, mut rec) = self.in_flight.remove(&commit.op_id)?;
        if accepted {
            if let (
                UndoFlightKind::Redo,
                UndoRecord::Duplicate {
                    created_entity_ids, ..
                },
            ) = (kind, &mut rec)
            {
                use alchemy_protocol::edit_op::Op;
                if let Some(Op::Duplicate(d)) = commit.ops.first().and_then(|o| o.op.as_ref()) {
                    let ids: Vec<u32> = d
                        .entity_remap
                        .iter()
                        .rev()
                        .map(|m| m.new_entity_id)
                        .filter(|&id| id != 0)
                        .collect();
                    if !ids.is_empty() {
                        *created_entity_ids = ids;
                    }
                }
            }
            match kind {
                UndoFlightKind::Undo => self.push_redo(rec),
                UndoFlightKind::Redo => self.push_undo(rec),
            }
        } else if !matches!(
            commit.reject_reason,
            alchemy_protocol::edit_reject::STALE_PRECONDITION
                | alchemy_protocol::edit_reject::NOT_FOUND
                | alchemy_protocol::edit_reject::OPS_COUNT
                | alchemy_protocol::edit_reject::PAYLOAD
                | alchemy_protocol::edit_reject::OP_UNSUPPORTED
        ) {
            match kind {
                UndoFlightKind::Undo => self.push_undo(rec),
                UndoFlightKind::Redo => self.push_redo(rec),
            }
        }
        Some(kind)
    }
}
