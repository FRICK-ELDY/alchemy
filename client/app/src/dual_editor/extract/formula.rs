//! Unpacked `FormulaRoot` / `FormulaNode` extraction and wire synthesis (s-913).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::dual_ast::{
    eval_formula_display_values, FormulaGraph, FormulaGraphNode, FormulaInputPort, FormulaOp,
    FormulaValue, FormulaValueType, MAX_LOGIC_NODES_PER_TICK,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};

use super::{next_slot, push_wire, DisplayValueCache, ExtractedNode, ExtractedWire};
use crate::dual_editor::colors::{
    op_port_layout, DualNodeDomain, DualValueType, NodeWarningFlags, WireLane,
};
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, impulse_input_port_local,
    impulse_output_port_local, impulse_output_port_local_slot, port_world_pos, resolve_node_pose,
    PoseSource,
};

pub(super) fn extract_formula_nodes(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    display_cache: Option<&mut DisplayValueCache>,
) -> (FormulaGraph, Vec<ExtractedNode>) {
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
        if let Some((key, cache)) = display_cache {
            *key = None;
            cache.clear();
        }
        return (graph, Vec::new());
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
            domain: DualNodeDomain::Formula,
            component_id: gnode.component_id,
            owner_entity_id: gnode.owner_entity_id,
            root_entity_id: gnode.root_entity_id,
            name: gnode.name.clone(),
            op_label: gnode.op.as_str(),
            value_type: DualValueType::Formula(gnode.value_type),
            port_layout: op_port_layout(gnode.op),
            pose,
            warnings,
            is_formula_display: gnode.op == FormulaOp::Display,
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
                    domain: DualNodeDomain::Formula,
                    component_id: comp.id,
                    owner_entity_id: child_eid,
                    root_entity_id: root_eid,
                    name,
                    op_label: FormulaOp::Const.as_str(),
                    value_type: DualValueType::Formula(FormulaValueType::F32),
                    port_layout: op_port_layout(FormulaOp::Const),
                    pose,
                    warnings: NodeWarningFlags::QUARANTINED,
                    is_formula_display: false,
                    display_value: None,
                });
            }
        }
    }

    (graph, nodes)
}

pub(super) fn extract_formula_wires(
    graph: &FormulaGraph,
    nodes: &[ExtractedNode],
) -> Vec<ExtractedWire> {
    let node_by_cid: BTreeMap<ComponentId, usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.domain == DualNodeDomain::Formula)
        .map(|(i, n)| (n.component_id, i))
        .collect();
    let mut wires: Vec<ExtractedWire> = Vec::new();

    for gnode in &graph.nodes {
        let Some(&dst_idx) = node_by_cid.get(&gnode.component_id) else {
            continue;
        };
        let dst = &nodes[dst_idx];
        let dst_layout = dst.port_layout;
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
                let p0 = port_world_pos(
                    src.pose,
                    impulse_output_port_local_slot(
                        gnode.impulse_in_slot,
                        src.port_layout.impulse_outputs,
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
            DualValueType::Formula(state_var.value_type),
            p0,
            p3,
        );
    }

    wires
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
