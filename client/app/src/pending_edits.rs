//! Client-side uncommitted edit overlay (`PendingEditOverlay`; S2).
//!
//! Guarantees:
//! - Holds in-flight client edits keyed by `op_id` awaiting host `EditCommit`.
//! - Published [`alchemy_shared_sim::SceneStoreSnapshot`] is never mutated optimistically
//!   before `EditCommit { accepted: true }` arrives.
//! - On `EditCommit { accepted: false }`, removing the `op_id` automatically rolls back
//!   UI / rendering to the host-confirmed generation on the next frame.
//!
//! Non-guarantees:
//! - Active drag / text-input draft state (lives in `SpatialLensState::draft`, S3).
//! - Persistent offline queue across disconnects.

#![forbid(unsafe_code)]

use alchemy_shared_sim::{ComponentId, EntityId, PropValue};

/// One in-flight client edit waiting for host `EditCommit`.
#[derive(Clone, Debug, PartialEq)]
pub enum PendingEditOp {
    SetNodeField {
        entity_id: EntityId,
        field_id: u32,
        value: PropValue,
    },
    SetComponentField {
        entity_id: EntityId,
        component_id: ComponentId,
        field_id: u32,
        value: PropValue,
    },
    Reparent {
        entity_id: EntityId,
        new_parent: Option<EntityId>,
    },
}

/// Cap on retained in-flight ops (FIFO eviction guards against dropped commits).
pub const MAX_PENDING_EDITS: usize = 64;

/// Lightweight table of in-flight client edits (`op_id` → [`PendingEditOp`]).
#[derive(Clone, Debug, Default)]
pub struct PendingEditOverlay {
    ops: Vec<(u64, PendingEditOp)>,
    revision: u64,
}

impl PendingEditOverlay {
    /// Monotonic revision bumped on every mutation (`push` / `remove` / `clear` · S18).
    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Record an in-flight edit for `op_id`.
    #[allow(dead_code)] // Wired from Inspector Commit senders in S3.
    pub fn push(&mut self, op_id: u64, op: PendingEditOp) {
        if self.ops.len() >= MAX_PENDING_EDITS {
            let overflow = self.ops.len() + 1 - MAX_PENDING_EDITS;
            self.ops.drain(..overflow);
        }
        self.ops.push((op_id, op));
        self.revision = self.revision.wrapping_add(1);
    }

    /// Remove all entries matching `op_id`. Returns `true` if any entry was removed.
    pub fn remove(&mut self, op_id: u64) -> bool {
        let before = self.ops.len();
        self.ops.retain(|(id, _)| *id != op_id);
        let changed = self.ops.len() != before;
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }

    /// Clear all pending entries (e.g. on room leave or full snapshot resync).
    #[allow(dead_code)] // Called on room reset / resync paths in S3+.
    pub fn clear(&mut self) {
        if !self.ops.is_empty() {
            self.ops.clear();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Latest uncommitted value for `(entity_id, field_id)`, if any.
    #[allow(dead_code)] // Read by 3-layer overlay resolution in S3.
    pub fn node_field(&self, entity_id: EntityId, field_id: u32) -> Option<&PropValue> {
        self.ops.iter().rev().find_map(|(_, op)| match op {
            PendingEditOp::SetNodeField {
                entity_id: e,
                field_id: f,
                value,
            } if *e == entity_id && *f == field_id => Some(value),
            _ => None,
        })
    }

    /// Latest uncommitted value for `(entity_id, component_id, field_id)`, if any.
    #[allow(dead_code)]
    pub fn component_field(
        &self,
        entity_id: EntityId,
        component_id: ComponentId,
        field_id: u32,
    ) -> Option<&PropValue> {
        self.ops.iter().rev().find_map(|(_, op)| match op {
            PendingEditOp::SetComponentField {
                entity_id: e,
                component_id: c,
                field_id: f,
                value,
            } if *e == entity_id && *c == component_id && *f == field_id => Some(value),
            _ => None,
        })
    }

    /// Latest uncommitted parent override for `entity_id`, if any.
    #[allow(dead_code)] // Read by Hierarchy overlay in S3.
    pub fn parent_override(&self, entity_id: EntityId) -> Option<Option<EntityId>> {
        self.ops.iter().rev().find_map(|(_, op)| match op {
            PendingEditOp::Reparent {
                entity_id: e,
                new_parent,
            } if *e == entity_id => Some(*new_parent),
            _ => None,
        })
    }

    #[allow(dead_code)]
    #[inline]
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_pending_op_wins_and_remove_rolls_back() {
        let mut overlay = PendingEditOverlay::default();
        assert!(overlay.is_empty());

        overlay.push(
            1,
            PendingEditOp::SetNodeField {
                entity_id: 10,
                field_id: 11,
                value: PropValue::F32(0.2),
            },
        );
        overlay.push(
            2,
            PendingEditOp::SetNodeField {
                entity_id: 10,
                field_id: 11,
                value: PropValue::F32(0.8),
            },
        );
        assert_eq!(overlay.node_field(10, 11), Some(&PropValue::F32(0.8)));

        // Reject op 2 -> falls back to op 1.
        assert!(overlay.remove(2));
        assert_eq!(overlay.node_field(10, 11), Some(&PropValue::F32(0.2)));

        // Reject op 1 -> back to None (confirmed SceneStore layer).
        assert!(overlay.remove(1));
        assert_eq!(overlay.node_field(10, 11), None);
        assert!(overlay.is_empty());
    }
}
