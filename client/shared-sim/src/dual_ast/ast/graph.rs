//! Deterministic `LogicGraph` extraction from `SceneStore` and Kahn topological ordering.

use std::collections::{BTreeMap, VecDeque};

use alchemy_protocol::edit_field_id;

use super::nodes::{
    LogicCompareOp, LogicGraphNode, LogicNodeKind, LogicTargetOp, MAX_LOGIC_NODES_PER_TICK,
};
use crate::scene_store::{
    ComponentId, ComponentKind, PropValue, SceneStore, LOGIC_SCALAR_MAX, LOGIC_SCALAR_MIN,
    LOGIC_VALUE_B_MAX,
};

/// Deterministic directed acyclic evaluation graph (with explicit cycle quarantine).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogicGraph {
    /// Nodes sorted by `component_id` ascending.
    pub nodes: Vec<LogicGraphNode>,
    /// Topological evaluation indices into [`Self::nodes`] (excludes cyclic nodes).
    pub topo_order: Vec<usize>,
    /// Component IDs quarantined due to a dependency cycle (never looped infinitely).
    pub cycle_nodes: Vec<ComponentId>,
    /// True when the scene contained more than [`MAX_LOGIC_NODES_PER_TICK`] Logic nodes.
    pub truncated: bool,
}

impl LogicGraph {
    /// Extract a deterministic bounded [`LogicGraph`] from all live `ComponentKind::Logic` records.
    pub fn from_scene_store(store: &SceneStore) -> Self {
        let mut nodes: Vec<LogicGraphNode> = Vec::new();
        for comp in store.live_components() {
            if comp.kind != ComponentKind::Logic {
                continue;
            }
            let kind = match comp.property(edit_field_id::LOGIC_KIND) {
                Some(PropValue::U32(k)) => LogicNodeKind::from_u32(*k).unwrap_or_default(),
                _ => LogicNodeKind::Switch,
            };
            let source_entity = match comp.property(edit_field_id::LOGIC_SOURCE_ENTITY) {
                Some(PropValue::EntityRef(id)) => *id,
                _ => 0,
            };
            let source_component = match comp.property(edit_field_id::LOGIC_SOURCE_COMPONENT) {
                Some(PropValue::ComponentRef(id)) => *id,
                _ => 0,
            };
            let target_entity = match comp.property(edit_field_id::LOGIC_TARGET_ENTITY) {
                Some(PropValue::EntityRef(id)) => *id,
                _ => 0,
            };
            let target_component = match comp.property(edit_field_id::LOGIC_TARGET_COMPONENT) {
                Some(PropValue::ComponentRef(id)) => *id,
                _ => 0,
            };
            let target_op = match comp.property(edit_field_id::LOGIC_TARGET_OP) {
                Some(PropValue::U32(k)) => LogicTargetOp::from_u32(*k).unwrap_or_default(),
                _ => LogicTargetOp::ToggleLight,
            };
            let compare_op = match comp.property(edit_field_id::LOGIC_COMPARE_OP) {
                Some(PropValue::U32(k)) => LogicCompareOp::from_u32(*k).unwrap_or_default(),
                _ => LogicCompareOp::Truthy,
            };
            let value_a = match comp.property(edit_field_id::LOGIC_VALUE_A) {
                Some(PropValue::F32(v)) if v.is_finite() => {
                    v.clamp(LOGIC_SCALAR_MIN, LOGIC_SCALAR_MAX)
                }
                _ => 0.0,
            };
            let value_b = match comp.property(edit_field_id::LOGIC_VALUE_B) {
                Some(PropValue::F32(v)) if v.is_finite() => {
                    v.clamp(LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX)
                }
                _ => 1.0,
            };
            let pulse = match comp.property(edit_field_id::LOGIC_PULSE) {
                Some(PropValue::U32(p)) => *p,
                _ => 0,
            };
            // Allow a live attached `Button`, `Checkbox`, or `Slider` referenced via
            // `LOGIC_SOURCE_COMPONENT` to feed this Logic node (s-866 / s-868).
            let live_source = if source_component != 0 {
                store.component(source_component).filter(|src_comp| {
                    src_comp.attached && src_comp.enabled && store.is_live(src_comp.owner)
                })
            } else {
                None
            };
            let source_button_pulse = live_source
                .filter(|src_comp| src_comp.kind == ComponentKind::Button)
                .map(
                    |src_comp| match src_comp.property(edit_field_id::UI_BUTTON_PULSE) {
                        Some(PropValue::U32(p)) => *p,
                        _ => 0,
                    },
                );
            let source_ui_value = live_source.and_then(|src_comp| match src_comp.kind {
                ComponentKind::Checkbox => {
                    let checked = matches!(
                        src_comp.property(edit_field_id::CHECKBOX_CHECKED),
                        Some(PropValue::Bool(true))
                    );
                    Some(if checked { 1.0 } else { 0.0 })
                }
                ComponentKind::Slider => {
                    let raw = match src_comp.property(edit_field_id::SLIDER_VALUE) {
                        Some(PropValue::F32(v)) if v.is_finite() => *v,
                        _ => 0.0,
                    };
                    let min = match src_comp.property(edit_field_id::SLIDER_MIN) {
                        Some(PropValue::F32(v)) if v.is_finite() => *v,
                        _ => 0.0,
                    };
                    let max = match src_comp.property(edit_field_id::SLIDER_MAX) {
                        Some(PropValue::F32(v)) if v.is_finite() => *v,
                        _ => 1.0,
                    };
                    let whole_numbers = matches!(
                        src_comp.property(edit_field_id::SLIDER_WHOLE_NUMBERS),
                        Some(PropValue::Bool(true))
                    );
                    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
                    let clamped = raw.clamp(lo, hi);
                    let effective = if whole_numbers {
                        clamped.round().clamp(lo, hi)
                    } else {
                        clamped
                    };
                    Some(effective)
                }
                _ => None,
            });
            nodes.push(LogicGraphNode {
                component_id: comp.id,
                owner_entity_id: comp.owner,
                enabled: comp.enabled,
                kind,
                source_entity,
                source_component,
                target_entity,
                target_component,
                target_op,
                compare_op,
                value_a,
                value_b,
                pulse,
                source_button_pulse,
                source_ui_value,
            });
        }
        // Sort deterministically by component_id before truncating to budget.
        nodes.sort_unstable_by_key(|n| n.component_id);
        let truncated = nodes.len() > MAX_LOGIC_NODES_PER_TICK;
        if truncated {
            nodes.truncate(MAX_LOGIC_NODES_PER_TICK);
        }
        Self::from_nodes(nodes, truncated)
    }

    /// Build topological order and cycle quarantine from a sorted/unsorted slice of nodes.
    pub fn from_nodes(mut nodes: Vec<LogicGraphNode>, truncated: bool) -> Self {
        nodes.sort_unstable_by_key(|n| n.component_id);
        nodes.dedup_by_key(|n| n.component_id);
        let n = nodes.len();
        let mut id_to_idx: BTreeMap<ComponentId, usize> = BTreeMap::new();
        for (idx, node) in nodes.iter().enumerate() {
            id_to_idx.insert(node.component_id, idx);
        }

        let mut indegree = vec![0usize; n];
        let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (idx, node) in nodes.iter().enumerate() {
            // Read dependency: source_component -> idx
            if node.source_component != 0 {
                if let Some(&src_idx) = id_to_idx.get(&node.source_component) {
                    if !outgoing[src_idx].contains(&idx) {
                        outgoing[src_idx].push(idx);
                        indegree[idx] += 1;
                    }
                }
            }
            // Write dependency: ToggleVariable writer -> target Variable node (same owner entity only · s-940).
            if node.target_op == LogicTargetOp::ToggleVariable && node.target_component != 0 {
                if let Some(&dst_idx) = id_to_idx.get(&node.target_component) {
                    if nodes[dst_idx].owner_entity_id == node.owner_entity_id
                        && !outgoing[idx].contains(&dst_idx)
                    {
                        outgoing[idx].push(dst_idx);
                        indegree[dst_idx] += 1;
                    }
                }
            }
        }

        let mut queue: VecDeque<usize> = VecDeque::new();
        for (idx, &deg) in indegree.iter().enumerate() {
            if deg == 0 {
                queue.push_back(idx);
            }
        }

        let mut topo_order = Vec::with_capacity(n);
        while let Some(u) = queue.pop_front() {
            topo_order.push(u);
            for &v in &outgoing[u] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    queue.push_back(v);
                }
            }
        }

        let mut cycle_nodes = Vec::new();
        if topo_order.len() < n {
            for (idx, &deg) in indegree.iter().enumerate() {
                if deg > 0 {
                    cycle_nodes.push(nodes[idx].component_id);
                }
            }
        }

        Self {
            nodes,
            topo_order,
            cycle_nodes,
            truncated,
        }
    }

    /// Look up the topological-sorted index of a node by `component_id`.
    #[inline]
    pub fn find_node(&self, component_id: ComponentId) -> Option<&LogicGraphNode> {
        self.nodes
            .binary_search_by_key(&component_id, |n| n.component_id)
            .ok()
            .map(|idx| &self.nodes[idx])
    }
}
