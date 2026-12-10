//! Collaborative Undo / Redo stack with selective 32-byte CAS preconditions (S9).
//!
//! Guarantees:
//! - Normal Inspector edits record [`UndoRecord::Field`] with precomputed 32-byte Blake3 hashes
//!   (`before_hash`, `after_hash`).
//! - Grab-release POS commits record [`UndoRecord::PosAxes`] (1..=3 dirty `POS_{X,Y,Z}` `f64`
//!   axes) as one atomic step with 32-byte `hash_f64` CAS preconditions.
//! - Undo emits `value = before` (or field default when previously unset) with
//!   `expected_value_hash = after_hash` (32 bytes) so host rejects with `STALE_PRECONDITION`
//!   if another peer modified the field in the meantime (never silently overwrites a peer's edit).
//! - Redo emits `value = after` with `expected_value_hash = before_hash` (32 bytes).
//! - Bounded stack depth (`DEFAULT_MAX_DEPTH = 64`); no unbounded growth.
//!
//! Non-guarantees:
//! - Structural Spawn/Despawn/Attach/Detach Undo (field SetField + Grab POS Undo/Redo first).
//! - Cross-session persistent Undo history.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use alchemy_protocol::{edit_field_id, field_value_hash, hash_f64, UNSET_FIELD_HASH};
use alchemy_shared_sim::{lookup_field_spec, PropValue};

pub const DEFAULT_MAX_DEPTH: usize = 64;

/// One reversible `FieldSpec`-backed field edit with precomputed 32-byte CAS hashes (S9).
#[derive(Clone, Debug, PartialEq)]
pub struct UndoFieldChange {
    pub entity_id: u32,
    /// `0` = node-level field, `> 0` = component-level field.
    pub component_id: u64,
    pub field_id: u32,
    /// Value before this edit (`None` = previously unset).
    pub before: Option<PropValue>,
    /// Value written by this edit.
    pub after: PropValue,
    /// 32-byte CAS hash expected when re-applying (`Redo`).
    pub before_hash: [u8; 32],
    /// 32-byte CAS hash expected when reverting (`Undo`).
    pub after_hash: [u8; 32],
}

/// One reversible `POS_{X,Y,Z}` `f64` axis change from Grab release (S9).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UndoPosAxis {
    pub field_id: u32,
    pub before: f64,
    pub after: f64,
    pub before_hash: [u8; 32],
    pub after_hash: [u8; 32],
}

/// One atomic Undo / Redo step (Inspector field or multi-axis Grab POS commit).
#[derive(Clone, Debug, PartialEq)]
pub enum UndoRecord {
    Field(UndoFieldChange),
    PosAxes {
        entity_id: u32,
        axes: Vec<UndoPosAxis>,
    },
}

/// Typed payload for one wire `EditSetField` operation ready for Undo / Redo dispatch.
#[derive(Clone, Debug, PartialEq)]
pub enum UndoStepValue {
    Prop(PropValue),
    PosF64(f64),
}

/// One wire `EditSetField` operation ready for Undo / Redo dispatch.
#[derive(Clone, Debug, PartialEq)]
pub struct UndoStepOp {
    pub entity_id: u32,
    pub component_id: u64,
    pub field_id: u32,
    pub value: UndoStepValue,
    pub expected_hash: [u8; 32],
}

/// Whether an in-flight `op_id` was an Undo or Redo request (for `STALE_PRECONDITION` feedback).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoFlightKind {
    Undo,
    Redo,
}

/// Bounded local Undo / Redo stack shared by Desktop and XR Context Radial (S9).
#[derive(Clone, Debug)]
pub struct UndoStack {
    undo: Vec<UndoRecord>,
    redo: Vec<UndoRecord>,
    in_flight: HashMap<u64, (UndoFlightKind, UndoRecord)>,
    max_depth: usize,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::with_max_depth(DEFAULT_MAX_DEPTH)
    }
}

impl UndoStack {
    pub fn with_max_depth(max_depth: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            in_flight: HashMap::new(),
            max_depth: max_depth.max(1),
        }
    }

    /// Record a completed single-field Inspector edit. Clears the Redo stack.
    ///
    /// Returns `false` if `field_id` has no `FieldSpec`, encoding fails, or `before == Some(after)`.
    pub fn record(
        &mut self,
        entity_id: u32,
        component_id: u64,
        field_id: u32,
        before: Option<PropValue>,
        after: PropValue,
    ) -> bool {
        if before.as_ref() == Some(&after) {
            return false;
        }
        let Some(spec) = lookup_field_spec(field_id) else {
            return false;
        };
        let Some(after_bytes) = spec.encode(&after) else {
            return false;
        };
        let after_hash = field_value_hash(&after_bytes);
        let before_hash = match &before {
            Some(v) => {
                let Some(bytes) = spec.encode(v) else {
                    return false;
                };
                field_value_hash(&bytes)
            }
            None => UNSET_FIELD_HASH,
        };
        self.redo.clear();
        if self.undo.len() >= self.max_depth {
            self.undo.remove(0);
        }
        self.undo.push(UndoRecord::Field(UndoFieldChange {
            entity_id,
            component_id,
            field_id,
            before,
            after,
            before_hash,
            after_hash,
        }));
        true
    }

    /// Record a completed Grab-release `POS_{X,Y,Z}` move as one atomic Undo step.
    ///
    /// Expects `(field_id, before_f64, after_f64)` entries. Skips non-finite or unchanged axes.
    pub fn record_pos_axes(&mut self, entity_id: u32, entries: &[(u32, f64, f64)]) -> bool {
        if entity_id == 0 {
            return false;
        }
        let mut axes = Vec::with_capacity(entries.len());
        for &(field_id, before, after) in entries {
            if !matches!(
                field_id,
                edit_field_id::POS_X | edit_field_id::POS_Y | edit_field_id::POS_Z
            ) {
                return false;
            }
            if !before.is_finite() || !after.is_finite() || before == after {
                continue;
            }
            axes.push(UndoPosAxis {
                field_id,
                before,
                after,
                before_hash: hash_f64(before),
                after_hash: hash_f64(after),
            });
        }
        if axes.is_empty() {
            return false;
        }
        self.redo.clear();
        if self.undo.len() >= self.max_depth {
            self.undo.remove(0);
        }
        self.undo.push(UndoRecord::PosAxes { entity_id, axes });
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Pop the latest edit step for Undo and compute `(record, ops)` with 32-byte CAS hashes.
    pub fn pop_undo(&mut self) -> Option<(UndoRecord, Vec<UndoStepOp>)> {
        let rec = self.undo.pop()?;
        let ops = match &rec {
            UndoRecord::Field(ch) => {
                let spec = lookup_field_spec(ch.field_id)?;
                let restore_val = ch.before.clone().unwrap_or_else(|| (spec.default_value)());
                vec![UndoStepOp {
                    entity_id: ch.entity_id,
                    component_id: ch.component_id,
                    field_id: ch.field_id,
                    value: UndoStepValue::Prop(restore_val),
                    expected_hash: ch.after_hash,
                }]
            }
            UndoRecord::PosAxes { entity_id, axes } => axes
                .iter()
                .map(|a| UndoStepOp {
                    entity_id: *entity_id,
                    component_id: 0,
                    field_id: a.field_id,
                    value: UndoStepValue::PosF64(a.before),
                    expected_hash: a.after_hash,
                })
                .collect(),
        };
        Some((rec, ops))
    }

    /// Push a record onto the Redo stack after Undo dispatch.
    pub fn push_redo(&mut self, rec: UndoRecord) {
        if self.redo.len() >= self.max_depth {
            self.redo.remove(0);
        }
        self.redo.push(rec);
    }

    /// Pop the latest undone edit step for Redo and compute `(record, ops)` with 32-byte CAS hashes.
    pub fn pop_redo(&mut self) -> Option<(UndoRecord, Vec<UndoStepOp>)> {
        let rec = self.redo.pop()?;
        let ops = match &rec {
            UndoRecord::Field(ch) => {
                // When `before` was None, Undo wrote `default_value()`, so Redo CAS expects the
                // hash of what Undo actually wrote rather than UNSET_FIELD_HASH.
                let expected_hash = if ch.before.is_some() {
                    ch.before_hash
                } else if let Some(spec) = lookup_field_spec(ch.field_id) {
                    let def = (spec.default_value)();
                    spec.encode(&def)
                        .map(|b| field_value_hash(&b))
                        .unwrap_or(ch.before_hash)
                } else {
                    ch.before_hash
                };
                vec![UndoStepOp {
                    entity_id: ch.entity_id,
                    component_id: ch.component_id,
                    field_id: ch.field_id,
                    value: UndoStepValue::Prop(ch.after.clone()),
                    expected_hash,
                }]
            }
            UndoRecord::PosAxes { entity_id, axes } => axes
                .iter()
                .map(|a| UndoStepOp {
                    entity_id: *entity_id,
                    component_id: 0,
                    field_id: a.field_id,
                    value: UndoStepValue::PosF64(a.after),
                    expected_hash: a.before_hash,
                })
                .collect(),
        };
        Some((rec, ops))
    }

    /// Push a record back onto the Undo stack after Redo dispatch (or failed send rollback).
    pub fn push_undo(&mut self, rec: UndoRecord) {
        if self.undo.len() >= self.max_depth {
            self.undo.remove(0);
        }
        self.undo.push(rec);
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

    /// Resolve an in-flight Undo/Redo `op_id` on `EditCommit`.
    ///
    /// - `accepted == true`: moves record to the opposite stack (`Undo` → `redo`, `Redo` → `undo`).
    /// - `accepted == false`: restores record to the original stack on retryable errors
    ///   (e.g. `SOFT_LEASE` / `APPLY`), or drops it on `STALE_PRECONDITION` (peer overwrote).
    pub fn resolve_in_flight(
        &mut self,
        op_id: u64,
        accepted: bool,
        reject_reason: u32,
    ) -> Option<UndoFlightKind> {
        let (kind, rec) = self.in_flight.remove(&op_id)?;
        if accepted {
            match kind {
                UndoFlightKind::Undo => self.push_redo(rec),
                UndoFlightKind::Redo => self.push_undo(rec),
            }
        } else if reject_reason != alchemy_protocol::edit_reject::STALE_PRECONDITION {
            match kind {
                UndoFlightKind::Undo => self.push_undo(rec),
                UndoFlightKind::Redo => self.push_redo(rec),
            }
        }
        Some(kind)
    }

    /// Clear all history (e.g. on room switch / leave).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.in_flight.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::{edit_field_id, hash_f32, hash_f64};

    #[test]
    fn record_undo_redo_carries_exact_32b_cas_hashes() {
        let mut stack = UndoStack::default();
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());

        // Edit LIGHT_RANGE from 10.0 -> 25.0 on component 1001.
        assert!(stack.record(
            42,
            1001,
            edit_field_id::LIGHT_RANGE,
            Some(PropValue::F32(10.0)),
            PropValue::F32(25.0),
        ));
        assert!(stack.can_undo());
        assert!(!stack.can_redo());

        // Undo expects current value to still be 25.0 (32B CAS hash).
        let (rec, ops) = stack.pop_undo().expect("undo entry");
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].value, UndoStepValue::Prop(PropValue::F32(10.0)));
        assert_eq!(ops[0].expected_hash, hash_f32(25.0));
        // If another peer overwrote 25.0 -> 30.0, host CAS rejects STALE_PRECONDITION.
        assert_ne!(ops[0].expected_hash, hash_f32(30.0));
        stack.push_redo(rec);

        assert!(!stack.can_undo());
        assert!(stack.can_redo());

        // Redo expects current value to still be 10.0 (32B CAS hash).
        let (rec2, ops2) = stack.pop_redo().expect("redo entry");
        assert_eq!(ops2.len(), 1);
        assert_eq!(ops2[0].value, UndoStepValue::Prop(PropValue::F32(25.0)));
        assert_eq!(ops2[0].expected_hash, hash_f32(10.0));
        stack.push_undo(rec2);
        assert!(stack.can_undo());
    }

    #[test]
    fn no_op_edit_is_skipped_and_max_depth_is_bounded() {
        let mut stack = UndoStack::with_max_depth(2);
        assert!(!stack.record(
            1,
            100,
            edit_field_id::LIGHT_RANGE,
            Some(PropValue::F32(5.0)),
            PropValue::F32(5.0),
        ));
        assert!(!stack.can_undo());

        for v in [1.0_f32, 2.0, 3.0] {
            assert!(stack.record(
                1,
                100,
                edit_field_id::LIGHT_RANGE,
                Some(PropValue::F32(v)),
                PropValue::F32(v + 1.0),
            ));
        }
        assert_eq!(stack.undo.len(), 2);
        let (_, ops) = stack.pop_undo().unwrap();
        assert_eq!(ops[0].value, UndoStepValue::Prop(PropValue::F32(3.0)));
    }

    #[test]
    fn batch_grab_pos_undo_redo_reverts_all_axes_atomically() {
        let mut stack = UndoStack::default();
        assert!(stack.record_pos_axes(
            7,
            &[
                (edit_field_id::POS_X, 0.0, 2.5),
                (edit_field_id::POS_Y, 1.0, 1.0), // unchanged -> skipped
                (edit_field_id::POS_Z, -1.0, 3.0),
            ],
        ));
        assert_eq!(stack.undo.len(), 1);

        let (rec, undo_ops) = stack.pop_undo().expect("batch undo");
        assert_eq!(undo_ops.len(), 2);
        assert_eq!(undo_ops[0].field_id, edit_field_id::POS_X);
        assert_eq!(undo_ops[0].value, UndoStepValue::PosF64(0.0));
        assert_eq!(undo_ops[0].expected_hash, hash_f64(2.5));
        assert_eq!(undo_ops[1].field_id, edit_field_id::POS_Z);
        assert_eq!(undo_ops[1].value, UndoStepValue::PosF64(-1.0));
        assert_eq!(undo_ops[1].expected_hash, hash_f64(3.0));

        stack.push_redo(rec);
        let (_, redo_ops) = stack.pop_redo().expect("batch redo");
        assert_eq!(redo_ops.len(), 2);
        assert_eq!(redo_ops[0].value, UndoStepValue::PosF64(2.5));
        assert_eq!(redo_ops[0].expected_hash, hash_f64(0.0));
        assert_eq!(redo_ops[1].value, UndoStepValue::PosF64(3.0));
        assert_eq!(redo_ops[1].expected_hash, hash_f64(-1.0));
    }
}
