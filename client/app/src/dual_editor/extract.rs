//! Unpacked `FormulaRoot` / `FormulaNode` extraction, warning detection, and wire synthesis (s-913).
//!
//! Guarantees:
//! - Read-only over [`SceneStore`] (Zero-SubSlot: never mutates or creates Entities/Components).
//! - Packed roots (`FORMULA_ROOT_UNPACKED == false`) emit zero nodes and zero wires.
//! - Respects [`MAX_LOGIC_NODES_PER_TICK`] budget strictly.
//!
//! Non-guarantees:
//! - 3D pose math and Bezier control-point computation (see [`super::pose`]).
//! - Live 60Hz `ElapsedTime`/`DeltaTime` evaluation on `FormulaOp::Display` cards (local display
//!   observation evaluates a static snapshot at `now_sec = 0.0, dt = 0.0`).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::dual_ast::{
    eval_formula_display_values, FormulaGraph, FormulaGraphNode, FormulaInputPort, FormulaOp,
    FormulaValue, FormulaValueType, MAX_LOGIC_NODES_PER_TICK,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};
use glam::Vec3;

use super::colors::{op_port_layout, NodeWarningFlags, WireLane};
use super::pose::{
    compute_bezier_controls, data_input_port_local, data_output_port_local,
    impulse_input_port_local, impulse_output_port_local, impulse_output_port_local_slot,
    port_world_pos, resolve_node_pose, NodeWorldPose, PoseSource,
};

/// Extracted Unpacked node ready for instance packing.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedNode {
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub root_entity_id: EntityId,
    pub name: String,
    pub op: FormulaOp,
    pub value_type: FormulaValueType,
    pub pose: NodeWorldPose,
    pub warnings: NodeWarningFlags,
    /// Read-only observed value for `FormulaOp::Display` nodes (`None` for all other ops; s-1057).
    pub display_value: Option<FormulaValue>,
}

/// Extracted non-coplanar 3D cubic Bezier wire between two Unpacked node ports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtractedWire {
    pub src_component_id: ComponentId,
    pub dst_component_id: ComponentId,
    pub dst_port: FormulaInputPort,
    pub lane: WireLane,
    pub value_type: FormulaValueType,
    pub p0: Vec3,
    pub p1: Vec3,
    pub p2: Vec3,
    pub p3: Vec3,
    pub warning: bool,
}

/// Extracted Unpacked spatial graph snapshot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtractedDualGraph {
    pub nodes: Vec<ExtractedNode>,
    pub wires: Vec<ExtractedWire>,
}

/// Extract all Unpacked `FormulaNode` cards and non-coplanar 3D wires from `store`.
pub fn extract_unpacked_graph(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
) -> ExtractedDualGraph {
    extract_unpacked_graph_with_override(store, pose_source, None).1
}

/// Extract the [`FormulaGraph`] and Unpacked spatial graph with an optional volatile world-position
/// override applied **before** wire control points are synthesized (s-914).
pub fn extract_unpacked_graph_with_override(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    preview_override: Option<(EntityId, Vec3)>,
) -> (FormulaGraph, ExtractedDualGraph) {
    extract_unpacked_graph_with_display_cache(store, pose_source, preview_override, None)
}

/// Reusable cache of read-only `FormulaOp::Display` values keyed by `(mutation_rev, store_len)`.
pub type DisplayValueCache = (Option<(u64, usize)>, BTreeMap<ComponentId, FormulaValue>);

/// Same as [`extract_unpacked_graph_with_override`], optionally reusing a caller-owned `Display`
/// evaluation cache keyed by `(store.mutation_rev(), store.len())` so steady frames with
/// Unpacked `Display` nodes avoid recompiling the Dataflow program every frame while still
/// refreshing on external component mutations (`ReadComponentField -> Display`; s-1057).
pub fn extract_unpacked_graph_with_display_cache(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    preview_override: Option<(EntityId, Vec3)>,
    display_cache: Option<&mut DisplayValueCache>,
) -> (FormulaGraph, ExtractedDualGraph) {
    let graph = FormulaGraph::from_scene_store(store);

    let mut unpacked_roots: BTreeSet<EntityId> = BTreeSet::new();
    let mut quarantined_root_entities: BTreeSet<EntityId> = BTreeSet::new();
    for root in &graph.roots {
        if root.unpacked {
            unpacked_roots.insert(root.root_entity_id);
        }
    }
    for &q_cid in &graph.quarantined_roots {
        if let Some(comp) = store.component(q_cid) {
            if store.is_live(comp.owner)
                && matches!(
                    comp.property(edit_field_id::FORMULA_ROOT_UNPACKED),
                    Some(PropValue::Bool(true))
                )
            {
                unpacked_roots.insert(comp.owner);
                quarantined_root_entities.insert(comp.owner);
            }
        }
    }
    if unpacked_roots.is_empty() {
        return (graph, ExtractedDualGraph::default());
    }

    let cycle_set: BTreeSet<ComponentId> = graph.cycle_nodes.iter().copied().collect();
    let quarantined_node_set: BTreeSet<ComponentId> =
        graph.quarantined_nodes.iter().copied().collect();

    let has_display = graph
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::Display && unpacked_roots.contains(&n.root_entity_id));
    let mut local_display_values: BTreeMap<ComponentId, FormulaValue> = BTreeMap::new();
    let display_values: &BTreeMap<ComponentId, FormulaValue> = if !has_display {
        if let Some((key, cache)) = display_cache {
            *key = None;
            cache.clear();
        }
        &local_display_values
    } else if let Some((key, cache)) = display_cache {
        let rev_key = (store.mutation_rev(), store.len());
        if *key != Some(rev_key) {
            *cache = eval_formula_display_values(store, &graph, 0.0, 0.0);
            *key = Some(rev_key);
        }
        cache
    } else {
        local_display_values = eval_formula_display_values(store, &graph, 0.0, 0.0);
        &local_display_values
    };

    let mut nodes: Vec<ExtractedNode> = Vec::new();
    let mut root_slot_counters: BTreeMap<EntityId, usize> = BTreeMap::new();

    for gnode in &graph.nodes {
        if !unpacked_roots.contains(&gnode.root_entity_id)
            || nodes.len() >= MAX_LOGIC_NODES_PER_TICK
        {
            continue;
        }
        let slot_idx = next_slot(&mut root_slot_counters, gnode.root_entity_id);
        let Some(pose) = resolve_node_pose(
            store,
            pose_source,
            gnode.owner_entity_id,
            gnode.root_entity_id,
            slot_idx,
        ) else {
            continue;
        };

        let mut warnings = NodeWarningFlags::NONE;
        if cycle_set.contains(&gnode.component_id) {
            warnings = warnings.union(NodeWarningFlags::CYCLE);
        }
        if quarantined_root_entities.contains(&gnode.root_entity_id) {
            warnings = warnings.union(NodeWarningFlags::QUARANTINED);
        }
        if has_missing_reference(store, gnode) {
            warnings = warnings.union(NodeWarningFlags::MISSING_REF);
        }

        nodes.push(ExtractedNode {
            component_id: gnode.component_id,
            owner_entity_id: gnode.owner_entity_id,
            root_entity_id: gnode.root_entity_id,
            name: gnode.name.clone(),
            op: gnode.op,
            value_type: gnode.value_type,
            pose,
            warnings,
            display_value: display_values.get(&gnode.component_id).copied(),
        });
    }

    // Quarantined FormulaNode components under Unpacked roots (fail-closed visual warning).
    for &root_eid in &unpacked_roots {
        let root_is_quarantined = quarantined_root_entities.contains(&root_eid);
        for &child_eid in store.children_of(Some(root_eid)) {
            if !store.is_live(child_eid) || nodes.len() >= MAX_LOGIC_NODES_PER_TICK {
                continue;
            }
            for comp in store.entity_components(child_eid) {
                if comp.kind != ComponentKind::FormulaNode
                    || (!root_is_quarantined && !quarantined_node_set.contains(&comp.id))
                    || nodes.iter().any(|n| n.component_id == comp.id)
                {
                    continue;
                }
                if nodes.len() >= MAX_LOGIC_NODES_PER_TICK {
                    break;
                }
                let slot_idx = next_slot(&mut root_slot_counters, root_eid);
                let Some(pose) =
                    resolve_node_pose(store, pose_source, child_eid, root_eid, slot_idx)
                else {
                    continue;
                };
                let name = match store.property(child_eid, edit_field_id::NODE_NAME) {
                    Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("").to_owned(),
                    _ => String::new(),
                };
                nodes.push(ExtractedNode {
                    component_id: comp.id,
                    owner_entity_id: child_eid,
                    root_entity_id: root_eid,
                    name,
                    op: FormulaOp::Const,
                    value_type: FormulaValueType::F32,
                    pose,
                    warnings: NodeWarningFlags::QUARANTINED,
                    display_value: None,
                });
            }
        }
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
    let wires = extract_wires(&graph, &nodes);
    (graph, ExtractedDualGraph { nodes, wires })
}

fn next_slot(counters: &mut BTreeMap<EntityId, usize>, root_eid: EntityId) -> usize {
    let entry = counters.entry(root_eid).or_insert(0);
    let idx = *entry;
    *entry += 1;
    idx
}

fn extract_wires(graph: &FormulaGraph, nodes: &[ExtractedNode]) -> Vec<ExtractedWire> {
    let node_by_cid: BTreeMap<ComponentId, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.component_id, i))
        .collect();
    let mut wires: Vec<ExtractedWire> = Vec::new();

    for gnode in &graph.nodes {
        let Some(&dst_idx) = node_by_cid.get(&gnode.component_id) else {
            continue;
        };
        let dst = &nodes[dst_idx];
        let dst_layout = op_port_layout(dst.op);
        let df_inputs: &[ComponentId] = match gnode.op {
            FormulaOp::ReadComponentField | FormulaOp::OnButtonPress => &[],
            _ => &[gnode.in_a, gnode.in_b, gnode.in_c],
        };
        let valid_inputs = usize::from(dst_layout.data_inputs).min(df_inputs.len());
        for (slot, &src_cid) in df_inputs[..valid_inputs].iter().enumerate() {
            if src_cid == 0 {
                continue;
            }
            let Some(&src_idx) = node_by_cid.get(&src_cid) else {
                continue;
            };
            let src = &nodes[src_idx];
            let p0 = port_world_pos(src.pose, data_output_port_local(src.pose.scale));
            let p3 = port_world_pos(
                dst.pose,
                data_input_port_local(slot as u8, dst_layout.data_inputs, dst.pose.scale),
            );
            push_wire(
                &mut wires,
                src,
                dst,
                FormulaInputPort::DataIn(slot as u8),
                WireLane::Dataflow,
                src.value_type,
                p0,
                p3,
            );
        }

        if gnode.impulse_in != 0 {
            if let Some(&src_idx) = node_by_cid.get(&gnode.impulse_in) {
                let src = &nodes[src_idx];
                let src_layout = op_port_layout(src.op);
                let p0 = port_world_pos(
                    src.pose,
                    impulse_output_port_local_slot(
                        gnode.impulse_in_slot,
                        src_layout.impulse_outputs,
                        src.pose.scale,
                    ),
                );
                let p3 = port_world_pos(dst.pose, impulse_input_port_local(dst.pose.scale));
                push_wire(
                    &mut wires,
                    src,
                    dst,
                    FormulaInputPort::ImpulseIn,
                    WireLane::Impulse,
                    src.value_type,
                    p0,
                    p3,
                );
            }
        }
    }

    for edge in &graph.feedback_edges {
        let (Some(writer), Some(state_var)) = (
            graph.nodes.get(edge.writer_idx),
            graph.nodes.get(edge.state_var_idx),
        ) else {
            continue;
        };
        let (Some(&src_idx), Some(&dst_idx)) = (
            node_by_cid.get(&writer.component_id),
            node_by_cid.get(&state_var.component_id),
        ) else {
            continue;
        };
        let (src, dst) = (&nodes[src_idx], &nodes[dst_idx]);
        let p0 = port_world_pos(src.pose, impulse_output_port_local(src.pose.scale));
        let p3 = port_world_pos(dst.pose, impulse_input_port_local(dst.pose.scale));
        push_wire(
            &mut wires,
            src,
            dst,
            FormulaInputPort::ImpulseIn,
            WireLane::Feedback,
            state_var.value_type,
            p0,
            p3,
        );
    }

    wires
}

#[allow(clippy::too_many_arguments)]
fn push_wire(
    wires: &mut Vec<ExtractedWire>,
    src: &ExtractedNode,
    dst: &ExtractedNode,
    dst_port: FormulaInputPort,
    lane: WireLane,
    value_type: FormulaValueType,
    p0: Vec3,
    p3: Vec3,
) {
    if let Some((p0, p1, p2, p3)) = compute_bezier_controls(p0, src.pose.rot, p3, dst.pose.rot) {
        wires.push(ExtractedWire {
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

fn has_missing_reference(store: &SceneStore, gnode: &FormulaGraphNode) -> bool {
    let comp_refs = [
        gnode.in_a,
        gnode.in_b,
        gnode.in_c,
        gnode.impulse_in,
        gnode.target_component,
    ];
    for cid in comp_refs {
        if cid != 0 && !store.component(cid).is_some_and(|c| store.is_live(c.owner)) {
            return true;
        }
    }
    let entity_refs = [gnode.source_entity, gnode.target_entity];
    entity_refs
        .into_iter()
        .any(|eid| eid != 0 && !store.is_live(eid))
}
