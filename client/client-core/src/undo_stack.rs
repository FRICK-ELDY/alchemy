//! Collaborative Undo / Redo stack with selective 32-byte CAS preconditions & structural ops (S9 / S13).
//!
//! Guarantees:
//! - Normal Inspector edits record [`UndoRecord::Field`] with precomputed 32-byte Blake3 hashes
//!   (`before_hash`, `after_hash`).
//! - Grab-release POS commits record [`UndoRecord::PosAxes`] (1..=3 dirty `POS_{X,Y,Z}` `f64`
//!   axes) as one atomic step with 32-byte `hash_f64` CAS preconditions.
//! - S13 structural / transform extensions:
//!   - [`UndoRecord::Rot`] (`ROT_QUAT` 32-byte `hash_quat_f64` CAS)
//!   - [`UndoRecord::ScaleAxes`] (`SCALE_{X,Y,Z}` 32-byte `hash_f64` CAS)
//!   - [`UndoRecord::Reparent`] (`expected_parent_entity_id` CAS)
//!   - [`UndoRecord::AttachComponent`] / [`UndoRecord::DetachComponent`] (re-attach with full
//!     enabled + property snapshot via 1-`scene_rev` atomic Batch)
//!   - [`UndoRecord::Despawn`] (Undo = `EditRestoreFromTrash`, Redo = `EditDespawn`)
//!   - [`UndoRecord::Duplicate`] (Undo = atomic Batch `EditDespawn` of duplicated subtree,
//!     Redo = `EditDuplicate` with ID remap refresh on commit)
//!   - [`UndoRecord::CreateNode`] (Undo = `EditDespawn` → Trash, Redo = `EditRestoreFromTrash`)
//! - Bounded stack depth (`DEFAULT_MAX_DEPTH = 64`); no unbounded growth.
//!
//! Non-guarantees:
//! - Cross-session persistent Undo history.
//! - Restoring a Despawned node after Trash TTL GC has expired on the host (host safely rejects
//!   with `NOT_FOUND`).

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use alchemy_protocol::{
    edit_field_id, field_value_hash, hash_f64, hash_quat_f64, EditCommit, EditCreateNode,
    UNSET_FIELD_HASH,
};
use alchemy_shared_sim::{lookup_field_spec, make_peer_component_id, ComponentKind, PropValue};

pub const DEFAULT_MAX_DEPTH: usize = 64;

/// Monotonic per-peer sequence for Undo/Redo component re-attach (S19 / S24).
/// Starts at `0x4000_0001` so it never collides with regular Inspector attach sequences.
static UNDO_COMP_ID_SEQ: AtomicU32 = AtomicU32::new(0x4000_0001);

pub fn allocate_undo_component_id(actor_id: u64) -> u64 {
    let seq = UNDO_COMP_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    make_peer_component_id(actor_id, seq)
}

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

/// One reversible `POS_{X,Y,Z}` or `SCALE_{X,Y,Z}` `f64` axis change (S9 / S13).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UndoPosAxis {
    pub field_id: u32,
    pub before: f64,
    pub after: f64,
    pub before_hash: [u8; 32],
    pub after_hash: [u8; 32],
}

/// One atomic Undo / Redo step (Inspector field, Transform, or structural edit; S9 / S13).
#[derive(Clone, Debug, PartialEq)]
pub enum UndoRecord {
    Field(UndoFieldChange),
    PosAxes {
        entity_id: u32,
        axes: Vec<UndoPosAxis>,
    },
    Rot {
        entity_id: u32,
        before: [f64; 4],
        after: [f64; 4],
        before_hash: [u8; 32],
        after_hash: [u8; 32],
    },
    ScaleAxes {
        entity_id: u32,
        axes: Vec<UndoPosAxis>,
    },
    Reparent {
        child_entity_id: u32,
        prev_parent_entity_id: u32,
        new_parent_entity_id: u32,
    },
    AttachComponent {
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
    },
    DetachComponent {
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
        enabled: bool,
        properties: Vec<(u32, PropValue)>,
    },
    Despawn {
        entity_id: u32,
        prev_parent_entity_id: u32,
    },
    Duplicate {
        source_entity_id: u32,
        offset_xyz: [f64; 3],
        /// Duplicated entity ids in bottom-up (children before parent) despawn order.
        created_entity_ids: Vec<u32>,
    },
    CreateNode {
        entity_id: u32,
        parent_entity_id: u32,
        spec: EditCreateNode,
    },
    /// Atomic multi-entity / multi-field transform batch (3D Gizmo / VR two-hand · S14).
    TransformBatch(Vec<UndoTransformPair>),
    /// Atomic multi-entity despawn (Trash move · S14). Each pair is `(entity_id, prev_parent_id)`.
    MultiDespawn(Vec<(u32, u32)>),
}

/// One reversible Transform field change inside [`UndoRecord::TransformBatch`] (S14).
#[derive(Clone, Debug, PartialEq)]
pub struct UndoTransformPair {
    pub entity_id: u32,
    pub field_id: u32,
    pub before: UndoStepValue,
    pub after: UndoStepValue,
    pub before_hash: [u8; 32],
    pub after_hash: [u8; 32],
}

/// Typed payload for one wire `EditSetField` operation ready for Undo / Redo dispatch.
#[derive(Clone, Debug, PartialEq)]
pub enum UndoStepValue {
    Prop(PropValue),
    PosF64(f64),
    RotQuatF64([f64; 4]),
    ScaleF64(f64),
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

/// Wire dispatch plan computed from an [`UndoRecord`] for Undo or Redo (S13).
#[derive(Clone, Debug, PartialEq)]
pub enum UndoDispatchPlan {
    SetFields(Vec<UndoStepOp>),
    Reparent {
        child_entity_id: u32,
        expected_parent_entity_id: u32,
        new_parent_entity_id: u32,
    },
    DespawnMany(Vec<u32>),
    RestoreFromTrash {
        entity_id: u32,
        restore_parent_entity_id: u32,
    },
    /// Restore multiple trashed entities in a single Undo step (S14).
    RestoreManyFromTrash(Vec<(u32, u32)>),
    AttachComponentWithState {
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
        enabled: bool,
        properties: Vec<(u32, PropValue)>,
    },
    DetachComponent {
        component_id: u64,
    },
    Duplicate {
        source_entity_id: u32,
        offset_xyz: [f64; 3],
    },
}

/// Whether an in-flight `op_id` was an Undo or Redo request (for `STALE_PRECONDITION` feedback).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoFlightKind {
    Undo,
    Redo,
}

#[derive(Clone, Debug)]
enum PendingOriginOp {
    CreateNode(EditCreateNode),
    Duplicate {
        source_entity_id: u32,
        offset_xyz: [f64; 3],
    },
}

/// Bounded local Undo / Redo stack shared by Desktop and XR Context Radial (S9 / S13).
#[derive(Clone, Debug)]
pub struct UndoStack {
    undo: Vec<UndoRecord>,
    redo: Vec<UndoRecord>,
    in_flight: HashMap<u64, (UndoFlightKind, UndoRecord)>,
    pending_origin: HashMap<u64, PendingOriginOp>,
    max_depth: usize,
    local_actor_id: u64,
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
            pending_origin: HashMap::new(),
            max_depth: max_depth.max(1),
            local_actor_id: 0,
        }
    }

    #[inline]
    pub fn set_local_actor_id(&mut self, actor_id: u64) {
        self.local_actor_id = actor_id;
    }

    fn push_undo_new(&mut self, rec: UndoRecord) {
        self.redo.clear();
        if self.undo.len() >= self.max_depth {
            self.undo.remove(0);
        }
        self.undo.push(rec);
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
        self.push_undo_new(UndoRecord::Field(UndoFieldChange {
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
        self.push_undo_new(UndoRecord::PosAxes { entity_id, axes });
        true
    }

    /// Record a rotation (`ROT_QUAT`) commit with 32-byte CAS hashes (S13).
    ///
    /// Values are quantized through `f32 -> f64` to match `PhysicsWorld`'s `f32` rotation storage.
    pub fn record_rot(&mut self, entity_id: u32, before: [f64; 4], after: [f64; 4]) -> bool {
        if entity_id == 0
            || !before.iter().all(|v| v.is_finite())
            || !after.iter().all(|v| v.is_finite())
        {
            return false;
        }
        let before = before.map(|v| f64::from(v as f32));
        let after = after.map(|v| f64::from(v as f32));
        if before == after {
            return false;
        }
        self.push_undo_new(UndoRecord::Rot {
            entity_id,
            before,
            after,
            before_hash: hash_quat_f64(before),
            after_hash: hash_quat_f64(after),
        });
        true
    }

    /// Record `SCALE_{X,Y,Z}` axis changes with 32-byte CAS hashes (S13).
    ///
    /// Values are quantized through `f32 -> f64` to match `PhysicsWorld`'s `f32` scale storage.
    pub fn record_scale_axes(&mut self, entity_id: u32, entries: &[(u32, f64, f64)]) -> bool {
        if entity_id == 0 {
            return false;
        }
        let mut axes = Vec::with_capacity(entries.len());
        for &(field_id, before, after) in entries {
            if !alchemy_protocol::is_scale_field_id(field_id) {
                return false;
            }
            if !before.is_finite() || !after.is_finite() || before <= 0.0 || after <= 0.0 {
                continue;
            }
            let before = f64::from(before as f32);
            let after = f64::from(after as f32);
            if before <= 0.0 || after <= 0.0 || before == after {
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
        self.push_undo_new(UndoRecord::ScaleAxes { entity_id, axes });
        true
    }

    /// Record a structural Reparent (S13).
    pub fn record_reparent(
        &mut self,
        child_entity_id: u32,
        prev_parent_entity_id: u32,
        new_parent_entity_id: u32,
    ) -> bool {
        if child_entity_id == 0 || prev_parent_entity_id == new_parent_entity_id {
            return false;
        }
        self.push_undo_new(UndoRecord::Reparent {
            child_entity_id,
            prev_parent_entity_id,
            new_parent_entity_id,
        });
        true
    }

    /// Drop a Reparent that moves `child` under `new_parent` (any depth · s-717).
    pub fn discard_reparent_record(
        &mut self,
        child_entity_id: u32,
        new_parent_entity_id: u32,
    ) -> bool {
        if let Some(idx) = self.undo.iter().rposition(|r| {
            matches!(
                r,
                UndoRecord::Reparent {
                    child_entity_id: c,
                    new_parent_entity_id: p,
                    ..
                } if *c == child_entity_id && *p == new_parent_entity_id
            )
        }) {
            self.undo.remove(idx);
            true
        } else {
            false
        }
    }

    /// Remove a CreateNode record for `entity_id` from the undo stack (any depth · s-717).
    pub fn discard_create_node_record(&mut self, entity_id: u32) -> bool {
        if let Some(idx) = self.undo.iter().rposition(
            |r| matches!(r, UndoRecord::CreateNode { entity_id: e, .. } if *e == entity_id),
        ) {
            self.undo.remove(idx);
            true
        } else {
            false
        }
    }

    /// Record a structural AttachComponent (S13).
    pub fn record_attach_component(
        &mut self,
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
    ) -> bool {
        if entity_id == 0 || component_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::AttachComponent {
            entity_id,
            component_id,
            kind,
        });
        true
    }

    /// Record a structural DetachComponent with its prior enabled state & properties (S13).
    pub fn record_detach_component(
        &mut self,
        entity_id: u32,
        component_id: u64,
        kind: ComponentKind,
        enabled: bool,
        properties: Vec<(u32, PropValue)>,
    ) -> bool {
        if entity_id == 0 || component_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::DetachComponent {
            entity_id,
            component_id,
            kind,
            enabled,
            properties,
        });
        true
    }

    /// Record a Despawn (Trash move) for Undo restore (S13).
    pub fn record_despawn(&mut self, entity_id: u32, prev_parent_entity_id: u32) -> bool {
        if entity_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::Despawn {
            entity_id,
            prev_parent_entity_id,
        });
        true
    }

    /// Record a single-step multi-entity / multi-field transform batch (3D Gizmo / two-hand · S14).
    pub fn record_transform_batch(&mut self, pairs: Vec<UndoTransformPair>) -> bool {
        if pairs.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::TransformBatch(pairs));
        true
    }

    /// Record a single-step multi-entity Despawn batch for Undo restore (S14).
    pub fn record_multi_despawn(&mut self, items: Vec<(u32, u32)>) -> bool {
        let valid: Vec<(u32, u32)> = items.into_iter().filter(|&(id, _)| id != 0).collect();
        if valid.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::MultiDespawn(valid));
        true
    }

    /// Record a confirmed Duplicate (entity_ids should be ordered children-before-parent; S13).
    pub fn record_duplicate(
        &mut self,
        source_entity_id: u32,
        offset_xyz: [f64; 3],
        created_entity_ids: Vec<u32>,
    ) -> bool {
        if source_entity_id == 0 || created_entity_ids.is_empty() {
            return false;
        }
        self.push_undo_new(UndoRecord::Duplicate {
            source_entity_id,
            offset_xyz,
            created_entity_ids,
        });
        true
    }

    /// Record a confirmed CreateNode (S13).
    pub fn record_create_node(&mut self, entity_id: u32, spec: EditCreateNode) -> bool {
        if entity_id == 0 {
            return false;
        }
        self.push_undo_new(UndoRecord::CreateNode {
            entity_id,
            parent_entity_id: spec.parent_entity_id,
            spec,
        });
        true
    }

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

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Pop the latest edit step for Undo and compute `(record, dispatch_plan)` (S9 / S13).
    pub fn pop_undo(&mut self) -> Option<(UndoRecord, UndoDispatchPlan)> {
        let mut rec = self.undo.pop()?;
        let plan = match &mut rec {
            UndoRecord::Field(ch) => {
                let spec = lookup_field_spec(ch.field_id)?;
                let restore_val = ch.before.clone().unwrap_or_else(|| (spec.default_value)());
                UndoDispatchPlan::SetFields(vec![UndoStepOp {
                    entity_id: ch.entity_id,
                    component_id: ch.component_id,
                    field_id: ch.field_id,
                    value: UndoStepValue::Prop(restore_val),
                    expected_hash: ch.after_hash,
                }])
            }
            UndoRecord::PosAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::PosF64(a.before),
                        expected_hash: a.after_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Rot {
                entity_id,
                before,
                after_hash,
                ..
            } => UndoDispatchPlan::SetFields(vec![UndoStepOp {
                entity_id: *entity_id,
                component_id: 0,
                field_id: edit_field_id::ROT_QUAT,
                value: UndoStepValue::RotQuatF64(*before),
                expected_hash: *after_hash,
            }]),
            UndoRecord::ScaleAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::ScaleF64(a.before),
                        expected_hash: a.after_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Reparent {
                child_entity_id,
                prev_parent_entity_id,
                new_parent_entity_id,
            } => UndoDispatchPlan::Reparent {
                child_entity_id: *child_entity_id,
                expected_parent_entity_id: *new_parent_entity_id,
                new_parent_entity_id: *prev_parent_entity_id,
            },
            UndoRecord::AttachComponent { component_id, .. } => UndoDispatchPlan::DetachComponent {
                component_id: *component_id,
            },
            UndoRecord::DetachComponent {
                entity_id,
                component_id,
                kind,
                enabled,
                properties,
            } => {
                // Detached component_id is tombstoned in SceneStore; allocate a fresh id on Undo
                // and update the record so Redo detaches the newly attached component.
                let new_id = allocate_undo_component_id(self.local_actor_id);
                *component_id = new_id;
                UndoDispatchPlan::AttachComponentWithState {
                    entity_id: *entity_id,
                    component_id: new_id,
                    kind: *kind,
                    enabled: *enabled,
                    properties: properties.clone(),
                }
            }
            UndoRecord::Despawn {
                entity_id,
                prev_parent_entity_id,
            } => UndoDispatchPlan::RestoreFromTrash {
                entity_id: *entity_id,
                restore_parent_entity_id: *prev_parent_entity_id,
            },
            UndoRecord::Duplicate {
                created_entity_ids, ..
            } => UndoDispatchPlan::DespawnMany(created_entity_ids.clone()),
            UndoRecord::CreateNode { entity_id, .. } => {
                UndoDispatchPlan::DespawnMany(vec![*entity_id])
            }
            UndoRecord::TransformBatch(pairs) => UndoDispatchPlan::SetFields(
                pairs
                    .iter()
                    .map(|p| UndoStepOp {
                        entity_id: p.entity_id,
                        component_id: 0,
                        field_id: p.field_id,
                        value: p.before.clone(),
                        expected_hash: p.after_hash,
                    })
                    .collect(),
            ),
            UndoRecord::MultiDespawn(items) => {
                UndoDispatchPlan::RestoreManyFromTrash(items.clone())
            }
        };
        Some((rec, plan))
    }

    /// Push a record onto the Redo stack after Undo dispatch.
    pub fn push_redo(&mut self, rec: UndoRecord) {
        if self.redo.len() >= self.max_depth {
            self.redo.remove(0);
        }
        self.redo.push(rec);
    }

    /// Pop the latest undone edit step for Redo and compute `(record, dispatch_plan)` (S9 / S13).
    pub fn pop_redo(&mut self) -> Option<(UndoRecord, UndoDispatchPlan)> {
        let mut rec = self.redo.pop()?;
        let plan = match &mut rec {
            UndoRecord::Field(ch) => {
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
                UndoDispatchPlan::SetFields(vec![UndoStepOp {
                    entity_id: ch.entity_id,
                    component_id: ch.component_id,
                    field_id: ch.field_id,
                    value: UndoStepValue::Prop(ch.after.clone()),
                    expected_hash,
                }])
            }
            UndoRecord::PosAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::PosF64(a.after),
                        expected_hash: a.before_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Rot {
                entity_id,
                after,
                before_hash,
                ..
            } => UndoDispatchPlan::SetFields(vec![UndoStepOp {
                entity_id: *entity_id,
                component_id: 0,
                field_id: edit_field_id::ROT_QUAT,
                value: UndoStepValue::RotQuatF64(*after),
                expected_hash: *before_hash,
            }]),
            UndoRecord::ScaleAxes { entity_id, axes } => UndoDispatchPlan::SetFields(
                axes.iter()
                    .map(|a| UndoStepOp {
                        entity_id: *entity_id,
                        component_id: 0,
                        field_id: a.field_id,
                        value: UndoStepValue::ScaleF64(a.after),
                        expected_hash: a.before_hash,
                    })
                    .collect(),
            ),
            UndoRecord::Reparent {
                child_entity_id,
                prev_parent_entity_id,
                new_parent_entity_id,
            } => UndoDispatchPlan::Reparent {
                child_entity_id: *child_entity_id,
                expected_parent_entity_id: *prev_parent_entity_id,
                new_parent_entity_id: *new_parent_entity_id,
            },
            UndoRecord::AttachComponent {
                entity_id,
                component_id,
                kind,
            } => {
                // Previous component_id was tombstoned by Undo's Detach; allocate a fresh id.
                let new_id = allocate_undo_component_id(self.local_actor_id);
                *component_id = new_id;
                UndoDispatchPlan::AttachComponentWithState {
                    entity_id: *entity_id,
                    component_id: new_id,
                    kind: *kind,
                    enabled: true,
                    properties: Vec::new(),
                }
            }
            UndoRecord::DetachComponent { component_id, .. } => UndoDispatchPlan::DetachComponent {
                component_id: *component_id,
            },
            UndoRecord::Despawn { entity_id, .. } => {
                UndoDispatchPlan::DespawnMany(vec![*entity_id])
            }
            UndoRecord::Duplicate {
                source_entity_id,
                offset_xyz,
                ..
            } => UndoDispatchPlan::Duplicate {
                source_entity_id: *source_entity_id,
                offset_xyz: *offset_xyz,
            },
            UndoRecord::CreateNode {
                entity_id,
                parent_entity_id,
                ..
            } => UndoDispatchPlan::RestoreFromTrash {
                entity_id: *entity_id,
                restore_parent_entity_id: *parent_entity_id,
            },
            UndoRecord::TransformBatch(pairs) => UndoDispatchPlan::SetFields(
                pairs
                    .iter()
                    .map(|p| UndoStepOp {
                        entity_id: p.entity_id,
                        component_id: 0,
                        field_id: p.field_id,
                        value: p.after.clone(),
                        expected_hash: p.before_hash,
                    })
                    .collect(),
            ),
            UndoRecord::MultiDespawn(items) => {
                UndoDispatchPlan::DespawnMany(items.iter().map(|&(id, _)| id).collect())
            }
        };
        Some((rec, plan))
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

    /// Clear all history (e.g. on room switch / leave).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.in_flight.clear();
        self.pending_origin.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::{edit_field_id, hash_f32, hash_f64, hash_quat_f64};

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
        let (rec, UndoDispatchPlan::SetFields(ops)) = stack.pop_undo().expect("undo entry") else {
            panic!("expected SetFields");
        };
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].value, UndoStepValue::Prop(PropValue::F32(10.0)));
        assert_eq!(ops[0].expected_hash, hash_f32(25.0));
        assert_ne!(ops[0].expected_hash, hash_f32(30.0));
        stack.push_redo(rec);

        assert!(!stack.can_undo());
        assert!(stack.can_redo());

        // Redo expects current value to still be 10.0 (32B CAS hash).
        let (rec2, UndoDispatchPlan::SetFields(ops2)) = stack.pop_redo().expect("redo entry")
        else {
            panic!("expected SetFields");
        };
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
        let (_, UndoDispatchPlan::SetFields(ops)) = stack.pop_undo().unwrap() else {
            panic!("expected SetFields");
        };
        assert_eq!(ops[0].value, UndoStepValue::Prop(PropValue::F32(3.0)));
    }

    #[test]
    fn batch_grab_pos_undo_redo_reverts_all_axes_atomically() {
        let mut stack = UndoStack::default();
        assert!(stack.record_pos_axes(
            7,
            &[
                (edit_field_id::POS_X, 0.0, 2.5),
                (edit_field_id::POS_Y, 1.0, 1.0),
                (edit_field_id::POS_Z, -1.0, 3.0),
            ],
        ));
        assert_eq!(stack.undo.len(), 1);

        let (rec, UndoDispatchPlan::SetFields(undo_ops)) = stack.pop_undo().expect("batch undo")
        else {
            panic!("expected SetFields");
        };
        assert_eq!(undo_ops.len(), 2);
        assert_eq!(undo_ops[0].field_id, edit_field_id::POS_X);
        assert_eq!(undo_ops[0].value, UndoStepValue::PosF64(0.0));
        assert_eq!(undo_ops[0].expected_hash, hash_f64(2.5));
        assert_eq!(undo_ops[1].field_id, edit_field_id::POS_Z);
        assert_eq!(undo_ops[1].value, UndoStepValue::PosF64(-1.0));
        assert_eq!(undo_ops[1].expected_hash, hash_f64(3.0));

        stack.push_redo(rec);
        let (_, UndoDispatchPlan::SetFields(redo_ops)) = stack.pop_redo().expect("batch redo")
        else {
            panic!("expected SetFields");
        };
        assert_eq!(redo_ops.len(), 2);
        assert_eq!(redo_ops[0].value, UndoStepValue::PosF64(2.5));
        assert_eq!(redo_ops[0].expected_hash, hash_f64(0.0));
        assert_eq!(redo_ops[1].value, UndoStepValue::PosF64(3.0));
        assert_eq!(redo_ops[1].expected_hash, hash_f64(-1.0));
    }

    #[test]
    fn structural_undo_redo_rot_scale_reparent_despawn_duplicate_components_and_create() {
        let mut stack = UndoStack::default();

        // 1) Rot with 32B CAS hashes (quantized to f32 precision to match PhysicsWorld).
        let q0 = [0.0, 0.0, 0.0, 1.0];
        let q1_raw = [
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
            0.0,
            std::f64::consts::FRAC_1_SQRT_2,
        ];
        let q1 = q1_raw.map(|v| f64::from(v as f32));
        assert!(stack.record_rot(10, q0, q1_raw));
        let (r, plan) = stack.pop_undo().unwrap();
        assert_eq!(
            plan,
            UndoDispatchPlan::SetFields(vec![UndoStepOp {
                entity_id: 10,
                component_id: 0,
                field_id: edit_field_id::ROT_QUAT,
                value: UndoStepValue::RotQuatF64(q0),
                expected_hash: hash_quat_f64(q1),
            }])
        );
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        assert_eq!(
            redo_plan,
            UndoDispatchPlan::SetFields(vec![UndoStepOp {
                entity_id: 10,
                component_id: 0,
                field_id: edit_field_id::ROT_QUAT,
                value: UndoStepValue::RotQuatF64(q1),
                expected_hash: hash_quat_f64(q0),
            }])
        );

        // 2) ScaleAxes with 32B CAS hashes.
        assert!(stack.record_scale_axes(
            10,
            &[
                (edit_field_id::SCALE_X, 1.0, 2.0),
                (edit_field_id::SCALE_Y, 1.0, 1.0),
            ],
        ));
        let (r, plan) = stack.pop_undo().unwrap();
        assert_eq!(
            plan,
            UndoDispatchPlan::SetFields(vec![UndoStepOp {
                entity_id: 10,
                component_id: 0,
                field_id: edit_field_id::SCALE_X,
                value: UndoStepValue::ScaleF64(1.0),
                expected_hash: hash_f64(2.0),
            }])
        );
        stack.push_redo(r);
        let _ = stack.pop_redo().unwrap();

        // 3) Reparent carries expected_parent CAS in both directions.
        assert!(stack.record_reparent(11, 0, 10));
        assert!(stack.discard_reparent_record(11, 10));
        assert!(!stack.can_undo());
        assert!(stack.record_reparent(11, 0, 10));
        let (r, plan) = stack.pop_undo().unwrap();
        assert_eq!(
            plan,
            UndoDispatchPlan::Reparent {
                child_entity_id: 11,
                expected_parent_entity_id: 10,
                new_parent_entity_id: 0,
            }
        );
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        assert_eq!(
            redo_plan,
            UndoDispatchPlan::Reparent {
                child_entity_id: 11,
                expected_parent_entity_id: 0,
                new_parent_entity_id: 10,
            }
        );

        // 4) Despawn Undo = RestoreFromTrash, Redo = DespawnMany.
        assert!(stack.record_despawn(11, 10));
        let (r, plan) = stack.pop_undo().unwrap();
        assert_eq!(
            plan,
            UndoDispatchPlan::RestoreFromTrash {
                entity_id: 11,
                restore_parent_entity_id: 10,
            }
        );
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        assert_eq!(redo_plan, UndoDispatchPlan::DespawnMany(vec![11]));

        // 5) Duplicate Undo = DespawnMany(leaves-first), Redo = Duplicate.
        assert!(stack.record_duplicate(10, [0.6, 0.0, 0.0], vec![21, 20]));
        let (r, plan) = stack.pop_undo().unwrap();
        assert_eq!(plan, UndoDispatchPlan::DespawnMany(vec![21, 20]));
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        assert_eq!(
            redo_plan,
            UndoDispatchPlan::Duplicate {
                source_entity_id: 10,
                offset_xyz: [0.6, 0.0, 0.0],
            }
        );

        // 6) DetachComponent Undo re-attaches with fresh component_id & full state; Redo detaches new id.
        assert!(stack.record_detach_component(
            10,
            500,
            ComponentKind::Light,
            false,
            vec![(edit_field_id::LIGHT_RANGE, PropValue::F32(15.0))],
        ));
        let (r, plan) = stack.pop_undo().unwrap();
        let new_cid = match plan {
            UndoDispatchPlan::AttachComponentWithState {
                entity_id,
                component_id,
                kind,
                enabled,
                properties,
            } => {
                assert_eq!(entity_id, 10);
                assert_ne!(component_id, 500);
                assert_eq!(kind, ComponentKind::Light);
                assert!(!enabled);
                assert_eq!(properties.len(), 1);
                component_id
            }
            other => panic!("unexpected plan: {other:?}"),
        };
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        assert_eq!(
            redo_plan,
            UndoDispatchPlan::DetachComponent {
                component_id: new_cid,
            }
        );

        // 7) CreateNode Undo = Despawn, Redo = RestoreFromTrash.
        assert!(stack.record_create_node(
            30,
            EditCreateNode {
                parent_entity_id: 10,
                name: "Node30".into(),
                ..Default::default()
            }
        ));
        assert!(stack.discard_create_node_record(30));
        assert!(!stack.can_undo());
        assert!(stack.record_create_node(
            30,
            EditCreateNode {
                parent_entity_id: 10,
                name: "Node30".into(),
                ..Default::default()
            }
        ));
        let (r, plan) = stack.pop_undo().unwrap();
        assert_eq!(plan, UndoDispatchPlan::DespawnMany(vec![30]));
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        assert_eq!(
            redo_plan,
            UndoDispatchPlan::RestoreFromTrash {
                entity_id: 30,
                restore_parent_entity_id: 10,
            }
        );

        // 8) TransformBatch (S14): single Undo/Redo step covers multiple entities & fields.
        assert!(stack.record_transform_batch(vec![
            UndoTransformPair {
                entity_id: 10,
                field_id: alchemy_protocol::edit_field_id::POS_X,
                before: UndoStepValue::PosF64(0.0),
                after: UndoStepValue::PosF64(2.5),
                before_hash: alchemy_protocol::hash_f64(0.0),
                after_hash: alchemy_protocol::hash_f64(2.5),
            },
            UndoTransformPair {
                entity_id: 20,
                field_id: alchemy_protocol::edit_field_id::SCALE_Y,
                before: UndoStepValue::ScaleF64(1.0),
                after: UndoStepValue::ScaleF64(3.0),
                before_hash: alchemy_protocol::hash_f64(1.0),
                after_hash: alchemy_protocol::hash_f64(3.0),
            },
        ]));
        let (r, plan) = stack.pop_undo().unwrap();
        match &plan {
            UndoDispatchPlan::SetFields(ops) => {
                assert_eq!(ops.len(), 2);
                assert_eq!(ops[0].entity_id, 10);
                assert_eq!(ops[0].value, UndoStepValue::PosF64(0.0));
                assert_eq!(ops[1].entity_id, 20);
                assert_eq!(ops[1].value, UndoStepValue::ScaleF64(1.0));
            }
            other => panic!("unexpected plan: {other:?}"),
        }
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        match redo_plan {
            UndoDispatchPlan::SetFields(ops) => {
                assert_eq!(ops.len(), 2);
                assert_eq!(ops[0].value, UndoStepValue::PosF64(2.5));
                assert_eq!(ops[1].value, UndoStepValue::ScaleF64(3.0));
            }
            other => panic!("unexpected redo plan: {other:?}"),
        }

        // 9) MultiDespawn (S14): single Undo restores all; Redo despawns all.
        assert!(stack.record_multi_despawn(vec![(10, 0), (40, 5)]));
        let (r, plan) = stack.pop_undo().unwrap();
        assert_eq!(
            plan,
            UndoDispatchPlan::RestoreManyFromTrash(vec![(10, 0), (40, 5)])
        );
        stack.push_redo(r);
        let (_, redo_plan) = stack.pop_redo().unwrap();
        assert_eq!(redo_plan, UndoDispatchPlan::DespawnMany(vec![10, 40]));
    }

    #[test]
    fn s717_parent_create_orphan_cleanup_strips_create_reparent_despawn_records() {
        let mut stack = UndoStack::with_max_depth(16);
        assert!(stack.record_create_node(
            99,
            EditCreateNode {
                parent_entity_id: 0,
                name: "Empty".into(),
                ..Default::default()
            }
        ));
        assert!(stack.record_reparent(42, 0, 99));
        assert!(stack.record_reparent(7, 0, 1));
        // Matching Reparent can be buried; discard by identity, not only top.
        assert!(stack.discard_reparent_record(42, 99));
        assert!(stack.discard_reparent_record(7, 1));
        assert!(stack.discard_create_node_record(99));
        assert!(!stack.can_undo());
    }

    #[test]
    fn s772_sphere_mesh_and_collider_attach_edit_detach_undo_redo() {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, PropValue};

        let mut stack = UndoStack::with_max_depth(16);
        stack.set_local_actor_id(42);

        // 1) Attach SphereMesh -> Undo detaches, Redo re-attaches.
        assert!(stack.record_attach_component(10, 501, ComponentKind::SphereMesh));
        let (rec, plan) = stack.pop_undo().expect("undo attach SphereMesh");
        assert_eq!(
            plan,
            UndoDispatchPlan::DetachComponent { component_id: 501 }
        );
        stack.push_redo(rec);
        let (_, redo_plan) = stack.pop_redo().expect("redo attach SphereMesh");
        assert!(matches!(
            redo_plan,
            UndoDispatchPlan::AttachComponentWithState {
                entity_id: 10,
                kind: ComponentKind::SphereMesh,
                enabled: true,
                ref properties,
                ..
            } if properties.is_empty()
        ));

        // 2) Edit SphereMesh Radius (900), Segments (901), SphereCollider Radius (1000) -> CAS Undo/Redo.
        for (cid, fid, before, after) in [
            (
                501u64,
                edit_field_id::SPHERE_MESH_RADIUS,
                Some(PropValue::F32(0.5)),
                PropValue::F32(1.25),
            ),
            (
                501,
                edit_field_id::SPHERE_MESH_SEGMENTS,
                Some(PropValue::U32(1)),
                PropValue::U32(2),
            ),
            (
                502,
                edit_field_id::SPHERE_COLLIDER_RADIUS,
                Some(PropValue::F32(0.5)),
                PropValue::F32(0.9),
            ),
        ] {
            assert!(stack.record(10, cid, fid, before.clone(), after.clone()));
            let (rec, undo_plan) = stack.pop_undo().expect("undo sphere field");
            match &undo_plan {
                UndoDispatchPlan::SetFields(ops) => {
                    assert_eq!(ops.len(), 1);
                    assert_eq!(ops[0].entity_id, 10);
                    assert_eq!(ops[0].component_id, cid);
                    assert_eq!(ops[0].field_id, fid);
                    assert_eq!(ops[0].value, UndoStepValue::Prop(before.clone().unwrap()));
                }
                other => panic!("unexpected undo plan: {other:?}"),
            }
            stack.push_redo(rec);
            let (_, redo_plan) = stack.pop_redo().expect("redo sphere field");
            match redo_plan {
                UndoDispatchPlan::SetFields(ops) => {
                    assert_eq!(ops.len(), 1);
                    assert_eq!(ops[0].component_id, cid);
                    assert_eq!(ops[0].field_id, fid);
                    assert_eq!(ops[0].value, UndoStepValue::Prop(after));
                }
                other => panic!("unexpected redo plan: {other:?}"),
            }
        }

        // 3) Detach SphereCollider with saved Radius -> Undo restores SphereCollider + Radius, Redo detaches.
        assert!(stack.record_detach_component(
            10,
            502,
            ComponentKind::SphereCollider,
            true,
            vec![(edit_field_id::SPHERE_COLLIDER_RADIUS, PropValue::F32(0.9))],
        ));
        let (rec, undo_plan) = stack.pop_undo().expect("undo detach SphereCollider");
        match &undo_plan {
            UndoDispatchPlan::AttachComponentWithState {
                entity_id: 10,
                kind: ComponentKind::SphereCollider,
                enabled: true,
                properties,
                ..
            } => {
                assert_eq!(
                    properties.as_slice(),
                    &[(edit_field_id::SPHERE_COLLIDER_RADIUS, PropValue::F32(0.9))]
                );
            }
            other => panic!("unexpected detach undo plan: {other:?}"),
        }
        stack.push_redo(rec);
        let (_, redo_plan) = stack.pop_redo().expect("redo detach SphereCollider");
        assert!(matches!(
            redo_plan,
            UndoDispatchPlan::DetachComponent { .. }
        ));
    }
}
