//! Unpacked `ShaderRoot` / `ShaderNode` extraction, warning classification, and wire synthesis (s-1052).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::dual_ast::FormulaInputPort;
use alchemy_shared_sim::shader_ast::{
    extract_all_shader_graphs, ShaderGraph, ShaderGraphNode, ShaderOp, ShaderValidationError,
    ShaderValueType, MAX_SHADER_NODES,
};
use alchemy_shared_sim::{
    ComponentId, ComponentKind, ComponentRole, EntityId, PropValue, SceneStore,
};

use super::{next_slot, push_wire, ExtractedNode, ExtractedWire};
use crate::dual_editor::colors::{
    shader_op_port_layout, DualNodeDomain, DualValueType, NodeWarningFlags, WireLane,
};
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, port_world_pos, resolve_node_pose, PoseSource,
};

pub(super) fn extract_shader_nodes(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    out_nodes: &mut Vec<ExtractedNode>,
) -> Vec<ShaderGraph> {
    if store
        .component_ids_of_kind(ComponentKind::ShaderRoot)
        .is_empty()
    {
        return Vec::new();
    }

    let graphs = extract_all_shader_graphs(store);
    let mut unpacked_graphs: Vec<ShaderGraph> = Vec::new();
    let mut emitted_shader_nodes = 0usize;
    let mut root_slot_counters: BTreeMap<EntityId, usize> = BTreeMap::new();

    for graph in graphs {
        if !graph.root.unpacked || !graph.root.enabled {
            continue;
        }
        let root_quarantined = graph.errors.iter().any(|e| {
            matches!(
                e,
                ShaderValidationError::InvalidRootSchemaVersion { .. }
                    | ShaderValidationError::MalformedRootProperty { .. }
                    | ShaderValidationError::DuplicateRootOnEntity { .. }
            )
        });

        let cycle_set: BTreeSet<ComponentId> = graph.cycle_nodes.iter().copied().collect();
        let quarantined_set: BTreeSet<ComponentId> =
            graph.quarantined_nodes.iter().copied().collect();
        let mut type_mismatch_set: BTreeSet<ComponentId> = BTreeSet::new();
        let mut missing_ref_set: BTreeSet<ComponentId> = BTreeSet::new();

        for err in &graph.errors {
            match *err {
                ShaderValidationError::TypeMismatch { node_id, .. }
                | ShaderValidationError::InvalidOutputType { node_id, .. }
                | ShaderValidationError::MissingRequiredInput { node_id, .. }
                | ShaderValidationError::MalformedNode {
                    component_id: node_id,
                } => {
                    type_mismatch_set.insert(node_id);
                }
                ShaderValidationError::DanglingInput { node_id, .. } => {
                    missing_ref_set.insert(node_id);
                }
                _ => {}
            }
        }

        for snode in &graph.nodes {
            if emitted_shader_nodes >= MAX_SHADER_NODES {
                break;
            }
            let slot_idx = next_slot(&mut root_slot_counters, snode.root_entity_id);
            let Some(pose) = resolve_node_pose(
                store,
                pose_source,
                snode.owner_entity_id,
                snode.root_entity_id,
                slot_idx,
            ) else {
                continue;
            };

            let mut warnings = NodeWarningFlags::NONE;
            if root_quarantined || quarantined_set.contains(&snode.component_id) {
                warnings = warnings.union(NodeWarningFlags::QUARANTINED);
            }
            if cycle_set.contains(&snode.component_id) {
                warnings = warnings.union(NodeWarningFlags::CYCLE);
            }
            if type_mismatch_set.contains(&snode.component_id) {
                warnings = warnings.union(NodeWarningFlags::TYPE_MISMATCH);
            }
            if missing_ref_set.contains(&snode.component_id) || has_missing_shader_ref(store, snode)
            {
                warnings = warnings.union(NodeWarningFlags::MISSING_REF);
            }

            out_nodes.push(ExtractedNode {
                domain: DualNodeDomain::Shader,
                component_id: snode.component_id,
                owner_entity_id: snode.owner_entity_id,
                root_entity_id: snode.root_entity_id,
                name: snode.name.clone(),
                op_label: snode.op.as_str(),
                value_type: DualValueType::Shader(snode.value_type),
                port_layout: shader_op_port_layout(snode.op),
                pose,
                warnings,
                is_formula_display: false,
                display_value: None,
            });
            emitted_shader_nodes += 1;
        }

        // Quarantined malformed ShaderNode components under Unpacked roots.
        let root_eid = graph.root.root_entity_id;
        for &child_eid in store.children_of(Some(root_eid)) {
            if !store.is_live(child_eid) || emitted_shader_nodes >= MAX_SHADER_NODES {
                continue;
            }
            for comp in store.entity_components(child_eid) {
                if comp.kind != ComponentKind::ShaderNode
                    || !quarantined_set.contains(&comp.id)
                    || out_nodes.iter().any(|n| n.component_id == comp.id)
                {
                    continue;
                }
                if emitted_shader_nodes >= MAX_SHADER_NODES {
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
                out_nodes.push(ExtractedNode {
                    domain: DualNodeDomain::Shader,
                    component_id: comp.id,
                    owner_entity_id: child_eid,
                    root_entity_id: root_eid,
                    name,
                    op_label: ShaderOp::Const.as_str(),
                    value_type: DualValueType::Shader(ShaderValueType::Float),
                    port_layout: shader_op_port_layout(ShaderOp::Const),
                    pose,
                    warnings: NodeWarningFlags::QUARANTINED,
                    is_formula_display: false,
                    display_value: None,
                });
                emitted_shader_nodes += 1;
            }
        }

        unpacked_graphs.push(graph);
    }

    unpacked_graphs
}

pub(super) fn extract_shader_wires(
    graphs: &[ShaderGraph],
    nodes: &[ExtractedNode],
    wires: &mut Vec<ExtractedWire>,
) {
    if graphs.is_empty() {
        return;
    }
    let node_by_cid: BTreeMap<ComponentId, usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.domain == DualNodeDomain::Shader)
        .map(|(i, n)| (n.component_id, i))
        .collect();

    for graph in graphs {
        for snode in &graph.nodes {
            let Some(&dst_idx) = node_by_cid.get(&snode.component_id) else {
                continue;
            };
            let dst = &nodes[dst_idx];
            let valid_inputs = usize::from(dst.port_layout.data_inputs).min(snode.inputs.len());
            for (slot, &src_cid) in snode.inputs[..valid_inputs].iter().enumerate() {
                if src_cid == 0 {
                    continue;
                }
                let Some(&src_idx) = node_by_cid.get(&src_cid) else {
                    continue;
                };
                let src = &nodes[src_idx];
                if src.root_entity_id != dst.root_entity_id {
                    continue;
                }
                let p0 = port_world_pos(src.pose, data_output_port_local(src.pose.scale));
                let p3 = port_world_pos(
                    dst.pose,
                    data_input_port_local(slot as u8, dst.port_layout.data_inputs, dst.pose.scale),
                );
                push_wire(
                    wires,
                    src,
                    dst,
                    FormulaInputPort::DataIn(slot as u8),
                    WireLane::Dataflow,
                    src.value_type,
                    p0,
                    p3,
                );
            }
        }
    }
}

fn has_missing_shader_ref(store: &SceneStore, snode: &ShaderGraphNode) -> bool {
    let arity = snode.op.input_arity();
    for &cid in snode.inputs.iter().take(arity) {
        if cid != 0
            && !store
                .component(cid)
                .is_some_and(|c| c.attached && store.is_live(c.owner))
        {
            return true;
        }
    }
    if snode.op == ShaderOp::ParamTexture && snode.texture_ref != 0 {
        let valid_tex = store.component(snode.texture_ref).is_some_and(|c| {
            c.attached
                && c.enabled
                && c.kind.role() == ComponentRole::Texture
                && store.is_live(c.owner)
        });
        if !valid_tex {
            return true;
        }
    }
    false
}
