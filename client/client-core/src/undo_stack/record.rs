//! Core Undo/Redo record representations and bounded [`UndoStack`] state.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use alchemy_protocol::EditCreateNode;
use alchemy_shared_sim::{make_peer_component_id, ComponentKind, PropValue};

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
pub(super) enum PendingOriginOp {
    CreateNode(EditCreateNode),
    Duplicate {
        source_entity_id: u32,
        offset_xyz: [f64; 3],
    },
}

/// Bounded local Undo / Redo stack shared by Desktop and XR Context Radial (S9 / S13).
#[derive(Clone, Debug)]
pub struct UndoStack {
    pub(super) undo: Vec<UndoRecord>,
    pub(super) redo: Vec<UndoRecord>,
    pub(super) in_flight: HashMap<u64, (UndoFlightKind, UndoRecord)>,
    pub(super) pending_origin: HashMap<u64, PendingOriginOp>,
    pub(super) max_depth: usize,
    pub(super) local_actor_id: u64,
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

    pub(super) fn push_undo_new(&mut self, rec: UndoRecord) {
        self.redo.clear();
        if self.undo.len() >= self.max_depth {
            self.undo.remove(0);
        }
        self.undo.push(rec);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Push a record onto the Redo stack after Undo dispatch.
    pub fn push_redo(&mut self, rec: UndoRecord) {
        if self.redo.len() >= self.max_depth {
            self.redo.remove(0);
        }
        self.redo.push(rec);
    }

    /// Push a record back onto the Undo stack after Redo dispatch (or failed send rollback).
    pub fn push_undo(&mut self, rec: UndoRecord) {
        if self.undo.len() >= self.max_depth {
            self.undo.remove(0);
        }
        self.undo.push(rec);
    }

    /// Clear all history (e.g. on room switch / leave).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.in_flight.clear();
        self.pending_origin.clear();
    }
}
