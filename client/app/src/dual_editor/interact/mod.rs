//! Client-local spatial interaction state machine for Unpacked `FormulaNode` editing (s-914 / s-1060):
//! node move drag (volatile preview -> 3-axis POS batch commit), port-to-port wire drag
//! (`shared-sim` pre-validation + local feedback), 3D Bezier wire cutting, empty-space
//! Input (`Const`) / `Display` auto-pull spawn, `s-905` `HeldRefGrab` binding & spatial node
//! spawn (`ReadComponentField` / `DriveField` / `SetField`), and Pack/Unpack command builders.
//!
//! Guarantees:
//! - Never replicates 60Hz drag/wire preview over the network; only emits signed `EditProposal`
//!   commands on release/confirm (`POS_X/Y/Z` max-3-op batch, `EditSetField`, or `EditSpawnPrefab`).
//! - Pre-validates every port connection via [`alchemy_shared_sim::dual_ast::can_connect_port`],
//!   every pull-spawn via [`alchemy_shared_sim::dual_ast::plan_pull_input_const`] /
//!   [`alchemy_shared_sim::dual_ast::plan_pull_output_display`], and every `HeldRefGrab` via
//!   [`alchemy_shared_sim::dual_ast::can_bind_external_ref`] /
//!   [`alchemy_shared_sim::dual_ast::plan_ref_node_spawn`].
//! - Rejects `read_only` and `SCENE_FLAG_LOCKED` targets fail-closed with local visual feedback.
//!
//! Non-guarantees:
//! - Multi-node box selection, macro subgraphs, or host-side ACL enforcement (dual-enforced on host).

#![forbid(unsafe_code)]

mod commands;
mod node_move;
mod prefab;
mod ref_spawn;
mod shader_prefab;
mod wire;
mod wire_cut;

#[cfg(test)]
mod s1060_spawn_tests;
#[cfg(test)]
mod s1060_tests;
#[cfg(test)]
mod s1063_shader_tests;
#[cfg(test)]
mod shader_edge_tests;
#[cfg(test)]
mod shader_tests;
#[cfg(test)]
mod tests;

pub use commands::{
    build_component_field_pair_batch_ops, build_node_move_pos_batch_ops,
    build_toggle_pack_unpack_command,
};

use alchemy_protocol::EditSpawnPrefab;
use alchemy_shared_sim::dual_ast::{
    FormulaConnectPlan, FormulaConnectReject, FormulaExternalRefReject, FormulaInputPort,
    FormulaOutputPort, FormulaPullSpawnReject, FormulaRefSpawnReject,
};
use alchemy_shared_sim::shader_ast::{
    ShaderConnectPlan, ShaderConnectReject, ShaderExternalRefReject, ShaderPullSpawnReject,
};
use alchemy_shared_sim::{ComponentId, EntityId, PropValue};
use glam::{Quat, Vec3};

use super::colors::{DualNodeDomain, DualValueType, WireLane};
use crate::context_radial::HandSide;

/// Minimum axis delta (meters) to include a `POS_X/Y/Z` op in a node-move commit batch.
pub(super) const NODE_MOVE_POS_EPS: f64 = 1e-4;
/// Default preview wire tip distance when not hovering a target port.
pub(super) const DEFAULT_WIRE_PREVIEW_DIST_M: f32 = 1.25;
/// Maximum in-flight Phase A -> Phase B pull-wire registrations retained locally.
pub(super) const MAX_PENDING_PULL_WIRES: usize = 16;

/// Phase B follow-up wiring required after a Phase A `Const` pull-spawn `EditSpawnPrefab` commits (s-1060).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingPullWireConnect {
    pub local_component_id: u64,
    pub target_entity_id: EntityId,
    pub target_component_id: ComponentId,
    pub field_id: u32,
}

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
    /// Spawn a `FormulaNode` prefab (pull-spawned `Const`/`Display` or `HeldRefGrab` Source/Drive/Write; s-1060).
    ///
    /// When `pending_wire` is `Some`, caller must register `(op_id, pending_wire)` via
    /// [`DualEditorInteraction::register_pending_pull_wire`] so Phase B `EditSetField` fires
    /// once the host `EditCommit` remaps `local_component_id` to the assigned `ComponentId`.
    SpawnFormulaNode {
        prefab: EditSpawnPrefab,
        pending_wire: Option<PendingPullWireConnect>,
    },
}

/// Local-only visual feedback reason when a spatial wiring, cut, pull-spawn, or ref-spawn fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DualEditorRejectReason {
    ReadOnly,
    Locked,
    Connect(FormulaConnectReject),
    ShaderConnect(ShaderConnectReject),
    ExternalRef(FormulaExternalRefReject),
    ShaderExternalRef(ShaderExternalRefReject),
    PullSpawn(FormulaPullSpawnReject),
    ShaderPullSpawn(ShaderPullSpawnReject),
    RefSpawn(FormulaRefSpawnReject),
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

/// Anchor port side where a [`WireDrag`] originated (s-1060).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireDragAnchor {
    /// Started on an output port (`DataOut` / `ImpulseOut` / `ImpulseOutAlt`).
    Output(FormulaOutputPort),
    /// Started on an input port (`DataIn(slot)`) for reverse wiring or `Const` pull-spawn.
    Input(FormulaInputPort),
}

/// Hovered opposite-side port target during an active [`WireDrag`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireDragHover {
    Input(ComponentId, FormulaInputPort),
    Output(ComponentId, FormulaOutputPort),
}

/// Live validation result for an active [`WireDrag`] across Formula and Shader domains (s-1052).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireDragValidation {
    Formula(Result<FormulaConnectPlan, FormulaConnectReject>),
    Shader(Result<ShaderConnectPlan, ShaderConnectReject>),
}

impl WireDragValidation {
    #[inline]
    pub const fn is_err(self) -> bool {
        matches!(self, Self::Formula(Err(_)) | Self::Shader(Err(_)))
    }
}

/// Active local volatile port-to-port or empty-space pull wire drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WireDrag {
    pub domain: DualNodeDomain,
    pub anchor_component_id: ComponentId,
    pub anchor_owner_entity_id: EntityId,
    pub anchor_root_entity_id: EntityId,
    pub anchor: WireDragAnchor,
    pub hand: Option<HandSide>,
    pub anchor_world_pos: Vec3,
    pub anchor_rot: Quat,
    pub value_type: DualValueType,
    pub lane: WireLane,
    pub tip_world_pos: Vec3,
    pub hover_target: Option<WireDragHover>,
    pub validation: Option<WireDragValidation>,
}

/// Synthesized 3D Bezier preview wire consumed by [`super::pack::DualEditorPacker`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewWire {
    pub domain: DualNodeDomain,
    pub lane: WireLane,
    pub value_type: DualValueType,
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
    pub(super) pending_pull_wires: Vec<(u64, PendingPullWireConnect)>,
}

impl Default for DualEditorInteraction {
    fn default() -> Self {
        Self::new()
    }
}
