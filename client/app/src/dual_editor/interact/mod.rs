//! Client-local spatial interaction state machine for Unpacked `FormulaNode` editing (s-914):
//! node move drag (volatile preview -> 3-axis POS batch commit), port-to-port wire drag
//! (`shared-sim` pre-validation + local feedback), port disconnect, `s-905` `HeldRefGrab`
//! application, and Pack/Unpack / node add-delete command builders.
//!
//! Guarantees:
//! - Never replicates 60Hz drag/wire preview over the network; only emits signed `EditProposal`
//!   commands on release/confirm (`POS_X/Y/Z` max-3-op batch or `EditSetField`).
//! - Pre-validates every port connection via [`alchemy_shared_sim::dual_ast::can_connect_port`]
//!   and every `HeldRefGrab` via [`alchemy_shared_sim::dual_ast::can_bind_external_ref`].
//! - Rejects `read_only` and `SCENE_FLAG_LOCKED` targets fail-closed with local visual feedback.
//!
//! Non-guarantees:
//! - Multi-node box selection, macro subgraphs, or host-side ACL enforcement (dual-enforced on host).

#![forbid(unsafe_code)]

mod commands;
mod node_move;
mod wire;

#[cfg(test)]
mod tests;

pub use commands::{
    build_component_field_pair_batch_ops, build_node_move_pos_batch_ops,
    build_toggle_pack_unpack_command,
};

use alchemy_shared_sim::dual_ast::{
    FormulaConnectPlan, FormulaConnectReject, FormulaExternalRefReject, FormulaInputPort,
    FormulaOutputPort, FormulaValueType,
};
use alchemy_shared_sim::{ComponentId, EntityId, PropValue};
use glam::{Quat, Vec3};

use super::colors::WireLane;
use crate::context_radial::HandSide;

/// Minimum axis delta (meters) to include a `POS_X/Y/Z` op in a node-move commit batch.
pub(super) const NODE_MOVE_POS_EPS: f64 = 1e-4;
/// Default preview wire tip distance when not hovering a target port.
pub(super) const DEFAULT_WIRE_PREVIEW_DIST_M: f32 = 1.25;

/// Device-agnostic edit command emitted by [`DualEditorInteraction`] on release/confirm.
#[derive(Clone, Debug, PartialEq)]
pub enum DualEditorCommand {
    /// Commit a node card move via 1 `EditProposal` batch of up to 3 world-space `POS_X/Y/Z` CAS ops.
    CommitNodeMove {
        entity_id: EntityId,
        before_world_pos: [f64; 3],
        after_world_pos: [f64; 3],
    },
    /// Commit a single `EditSetField` on a `FormulaRoot` or `FormulaNode` component.
    SetComponentField {
        entity_id: EntityId,
        component_id: ComponentId,
        field_id: u32,
        value: PropValue,
    },
    /// Commit two ordered `EditSetField` ops on the same component (e.g. Impulse slot + source; s-1057).
    SetComponentFieldPair {
        entity_id: EntityId,
        component_id: ComponentId,
        first: (u32, PropValue),
        second: (u32, PropValue),
    },
}

/// Local-only visual feedback reason when a spatial wiring or ref-bind attempt is rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DualEditorRejectReason {
    ReadOnly,
    Locked,
    Connect(FormulaConnectReject),
    ExternalRef(FormulaExternalRefReject),
}

/// Local visual feedback record rendered via card warning highlight + port warning marker (never synced).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DualEditorFeedback {
    pub reason: DualEditorRejectReason,
    pub target_component_id: Option<ComponentId>,
    pub world_pos: Vec3,
}

/// Active local volatile node-card move drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeMoveDrag {
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub root_entity_id: EntityId,
    pub hand: Option<HandSide>,
    pub grab_distance: f32,
    pub hit_offset: Vec3,
    pub start_world_pos: [f64; 3],
    pub preview_world_pos: Vec3,
}

/// Active local volatile port-to-port wire drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireDrag {
    pub src_component_id: ComponentId,
    pub src_owner_entity_id: EntityId,
    pub src_root_entity_id: EntityId,
    pub src_port: FormulaOutputPort,
    pub hand: Option<HandSide>,
    pub src_world_pos: Vec3,
    pub src_rot: Quat,
    pub value_type: FormulaValueType,
    pub lane: WireLane,
    pub tip_world_pos: Vec3,
    pub hover_target: Option<(ComponentId, FormulaInputPort)>,
    pub validation: Option<Result<FormulaConnectPlan, FormulaConnectReject>>,
}

/// Synthesized 3D Bezier preview wire consumed by [`super::pack::DualEditorPacker`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewWire {
    pub lane: WireLane,
    pub value_type: FormulaValueType,
    pub p0: Vec3,
    pub p1: Vec3,
    pub p2: Vec3,
    pub p3: Vec3,
    pub warning: bool,
}

/// Client-local volatile spatial node editing controller (Desktop + OpenXR shared).
#[derive(Clone, Debug)]
pub struct DualEditorInteraction {
    visible: bool,
    pub drag_node: Option<NodeMoveDrag>,
    pub drag_wire: Option<WireDrag>,
    pub last_feedback: Option<DualEditorFeedback>,
}

impl Default for DualEditorInteraction {
    fn default() -> Self {
        Self::new()
    }
}
