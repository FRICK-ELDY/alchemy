//! Unpacked `FormulaRoot` / `FormulaNode` and `ShaderRoot` / `ShaderNode` extraction,
//! warning detection, and non-coplanar 3D Bezier wire synthesis (s-913, s-1052).
//!
//! Guarantees:
//! - Read-only over [`SceneStore`] (Zero-SubSlot: never mutates or creates Entities/Components).
//! - Packed roots (`FORMULA_ROOT_UNPACKED == false` / `SHADER_ROOT_UNPACKED == false`) emit
//!   zero nodes and zero wires.
//! - Respects [`alchemy_shared_sim::dual_ast::MAX_LOGIC_NODES_PER_TICK`] and
//!   [`alchemy_shared_sim::shader_ast::MAX_SHADER_NODES`] budgets strictly.
//!
//! Non-guarantees:
//! - 3D pose math and Bezier control-point computation (see [`super::pose`]).
//! - Live 60Hz `ElapsedTime`/`DeltaTime` evaluation on `FormulaOp::Display` cards.

#![forbid(unsafe_code)]

mod formula;
mod shader;

use std::collections::BTreeMap;

use alchemy_shared_sim::dual_ast::{FormulaGraph, FormulaInputPort, FormulaValue};
use alchemy_shared_sim::{ComponentId, EntityId, SceneStore};
use glam::Vec3;

use super::colors::{DualNodeDomain, DualValueType, NodeWarningFlags, OpPortLayout, WireLane};
use super::pose::{compute_bezier_controls, NodeWorldPose, PoseSource};

/// Extracted Unpacked node ready for instance packing (`FormulaNode` or `ShaderNode`).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedNode {
    pub domain: DualNodeDomain,
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub root_entity_id: EntityId,
    pub name: String,
    pub op_label: &'static str,
    pub value_type: DualValueType,
    pub port_layout: OpPortLayout,
    pub pose: NodeWorldPose,
    pub warnings: NodeWarningFlags,
    /// True iff this node is a `FormulaOp::Display` observer card (s-1057).
    pub is_formula_display: bool,
    /// Read-only observed value for `FormulaOp::Display` nodes (`None` for all other ops; s-1057).
    pub display_value: Option<FormulaValue>,
}

/// Extracted non-coplanar 3D cubic Bezier wire between two Unpacked node ports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtractedWire {
    pub domain: DualNodeDomain,
    pub src_component_id: ComponentId,
    pub dst_component_id: ComponentId,
    pub dst_port: FormulaInputPort,
    pub lane: WireLane,
    pub value_type: DualValueType,
    pub p0: Vec3,
    pub p1: Vec3,
    pub p2: Vec3,
    pub p3: Vec3,
    pub warning: bool,
}

/// Extracted Unpacked spatial graph snapshot across Formula and Shader domains.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtractedDualGraph {
    pub nodes: Vec<ExtractedNode>,
    pub wires: Vec<ExtractedWire>,
}

/// Reusable cache of read-only `FormulaOp::Display` values keyed by `(mutation_rev, store_len)`.
pub type DisplayValueCache = (Option<(u64, usize)>, BTreeMap<ComponentId, FormulaValue>);

/// Extract all Unpacked `FormulaNode` and `ShaderNode` cards and 3D wires from `store`.
pub fn extract_unpacked_graph(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
) -> ExtractedDualGraph {
    extract_unpacked_graph_with_override(store, pose_source, None).1
}

/// Extract the [`FormulaGraph`] and combined Unpacked spatial graph with an optional volatile
/// world-position override applied **before** wire control points are synthesized (s-914, s-1052).
pub fn extract_unpacked_graph_with_override(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    preview_override: Option<(EntityId, Vec3)>,
) -> (FormulaGraph, ExtractedDualGraph) {
    extract_unpacked_graph_with_display_cache(store, pose_source, preview_override, None)
}

/// Same as [`extract_unpacked_graph_with_override`], optionally reusing a caller-owned `Display`
/// evaluation cache keyed by `(store.mutation_rev(), store.len())` (s-1057, s-1052).
pub fn extract_unpacked_graph_with_display_cache(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    preview_override: Option<(EntityId, Vec3)>,
    display_cache: Option<&mut DisplayValueCache>,
) -> (FormulaGraph, ExtractedDualGraph) {
    let (formula_graph, mut nodes) =
        formula::extract_formula_nodes(store, pose_source, display_cache);
    let shader_graphs = shader::extract_shader_nodes(store, pose_source, &mut nodes);

    if nodes.is_empty() {
        return (formula_graph, ExtractedDualGraph::default());
    }

    nodes.sort_unstable_by_key(|n| n.component_id);
    if let Some((eid, pos)) = preview_override {
        if pos.is_finite() {
            for node in &mut nodes {
                if node.owner_entity_id == eid {
                    node.pose.pos = pos;
                }
            }
        }
    }

    let mut wires = formula::extract_formula_wires(&formula_graph, &nodes);
    shader::extract_shader_wires(&shader_graphs, &nodes, &mut wires);

    (formula_graph, ExtractedDualGraph { nodes, wires })
}

pub(super) fn next_slot(counters: &mut BTreeMap<EntityId, usize>, root_eid: EntityId) -> usize {
    let entry = counters.entry(root_eid).or_insert(0);
    let idx = *entry;
    *entry += 1;
    idx
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_wire(
    wires: &mut Vec<ExtractedWire>,
    src: &ExtractedNode,
    dst: &ExtractedNode,
    dst_port: FormulaInputPort,
    lane: WireLane,
    value_type: DualValueType,
    p0: Vec3,
    p3: Vec3,
) {
    if let Some((p0, p1, p2, p3)) = compute_bezier_controls(p0, src.pose.rot, p3, dst.pose.rot) {
        wires.push(ExtractedWire {
            domain: dst.domain,
            src_component_id: src.component_id,
            dst_component_id: dst.component_id,
            dst_port,
            lane,
            value_type,
            p0,
            p1,
            p2,
            p3,
            warning: !src.warnings.is_empty() || !dst.warnings.is_empty(),
        });
    }
}
