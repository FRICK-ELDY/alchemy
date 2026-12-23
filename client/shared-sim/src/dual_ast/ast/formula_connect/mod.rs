//! Single-source-of-truth port connection & external reference pre-validation for `FormulaGraph` (s-914).
//!
//! Guarantees:
//! - Deterministic pure-logic pre-validation shared by client spatial wiring UI and host checks:
//!   rejects self-connections, cross-root wiring, quarantined nodes, lane mismatches,
//!   value-type mismatches, and pure Dataflow / Impulse cycles fail-closed.
//! - Accepts `SetVar (ImpulseOut) -> StateVar (ImpulseIn)` feedback edges without triggering
//!   false Dataflow cycle rejection (matching [`super::FormulaGraph::from_parts`]).
//! - Validates `s-905` external `Entity` / `Component` reference binds against `FormulaNode` ops
//!   while forbidding self-rewrites into `ComponentRole::Logic` (except `SetVar -> StateVar`).
//!
//! Non-guarantees:
//! - Network ACL / SoftLease / CAS checks (enforced by `host-server/src/edit/`).
//! - 3D spatial ray picking or preview wire rendering (see `client/app/src/dual_editor/`).

#![forbid(unsafe_code)]

mod cycle;
mod external_ref;
mod port;
mod spawn_plan;

#[cfg(test)]
mod spawn_plan_tests;
#[cfg(test)]
mod tests;

pub use cycle::{would_create_dataflow_cycle, would_create_impulse_cycle};
pub use external_ref::can_bind_external_ref;
pub use port::{
    can_connect_port, can_disconnect_port, data_input_field_id, op_data_input_count,
    op_has_data_out, op_has_impulse_in, op_has_impulse_out, op_impulse_output_count,
};
pub use spawn_plan::{
    default_const_value_for_type, infer_data_input_value_type, plan_pull_input_const,
    plan_pull_output_display, plan_ref_node_spawn, FormulaPullSpawnKind, FormulaPullSpawnPlan,
    FormulaPullSpawnReject, FormulaPullWireTarget, FormulaRefNodeSpawnSpec, FormulaRefSpawnMode,
    FormulaRefSpawnReject,
};

use super::formula_types::FormulaValueType;
use crate::scene_store::{ComponentId, ComponentKind, EntityId, PropValue};

/// Output port kind on a `FormulaNode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormulaOutputPort {
    /// Continuous Dataflow value output (right side of card).
    DataOut,
    /// Discrete Impulse primary output slot `0` (True / First / Next; top-right of card).
    ImpulseOut,
    /// Discrete Impulse alternate output slot `1` (False / Second; `If` / `Sequence` only · s-1057).
    ImpulseOutAlt,
}

impl FormulaOutputPort {
    /// Return the Impulse output slot index (`0` or `1`) if this is an Impulse output port.
    #[inline]
    pub const fn impulse_slot(self) -> Option<u8> {
        match self {
            Self::ImpulseOut => Some(0),
            Self::ImpulseOutAlt => Some(1),
            Self::DataOut => None,
        }
    }
}

/// Input port kind on a `FormulaNode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormulaInputPort {
    /// Continuous Dataflow value input slot (`0 => IN_A`, `1 => IN_B`, `2 => IN_C`).
    DataIn(u8),
    /// Discrete Impulse flow input (top-left of card; also feedback target on `StateVar`).
    ImpulseIn,
}

/// Validated edit plan produced by [`can_connect_port`] or [`can_disconnect_port`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormulaConnectPlan {
    pub target_entity_id: EntityId,
    pub target_component_id: ComponentId,
    pub field_id: u32,
    pub value_component_id: ComponentId,
    pub is_feedback_edge: bool,
    /// When updating `FORMULA_NODE_IMPULSE_IN`, also sets `FORMULA_NODE_IMPULSE_IN_SLOT` (`0` or `1` · s-1057).
    pub impulse_in_slot: Option<u8>,
}

/// Fail-closed rejection reason from [`can_connect_port`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaConnectReject {
    SourceNotFound,
    TargetNotFound,
    SourceQuarantined,
    TargetQuarantined,
    DifferentRoot,
    SelfConnection,
    UnsupportedSourcePort,
    UnsupportedTargetPort,
    LaneMismatch,
    TypeMismatch {
        expected: FormulaValueType,
        actual: FormulaValueType,
    },
    CycleDetected,
    FeedbackSourceNotSetVar,
}

/// External scene reference payload (aligned with `s-905` `HeldRefGrab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaExternalRef {
    Entity(EntityId),
    Component {
        owner_entity_id: EntityId,
        component_id: ComponentId,
        kind: ComponentKind,
    },
}

/// Validated edit plan produced by [`can_bind_external_ref`].
#[derive(Clone, Debug, PartialEq)]
pub struct FormulaExternalRefPlan {
    pub target_entity_id: EntityId,
    pub target_component_id: ComponentId,
    pub field_id: u32,
    pub value: PropValue,
}

/// Fail-closed rejection reason from [`can_bind_external_ref`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaExternalRefReject {
    NodeNotFound,
    NodeQuarantined,
    ReferenceNotLive,
    ComponentNotAttached,
    UnsupportedNodeOp,
    SelfRewriteForbidden,
    TypeMismatch,
}
