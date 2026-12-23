//! Deterministic typed multi-port `FormulaGraph` extraction, Kahn Dataflow topo sort,
//! cycle quarantine, and Impulse feedback-edge separation (s-909).
//!
//! Guarantees:
//! - Extracts `FormulaRoot` graphs (`1 node = 1 direct child Slot` carrying `FormulaNode`,
//!   identifying/naming each node via existing `NODE_NAME`).
//! - Fail-closed quarantine for unknown `FORMULA_ROOT_SCHEMA_VERSION`, unknown enum discriminants
//!   (`op` / `value_type` / `field_channel`), and non-finite constant payloads.
//! - Deterministic Kahn topological ordering over pure Dataflow edges (`in_a` / `in_b` / `in_c`)
//!   with explicit cycle quarantine (`cycle_nodes`) and `MAX_LOGIC_NODES_PER_TICK` budget truncation.
//! - Separates `SetVar -> StateVar` Impulse feedback edges (`feedback_edges`) from pure Dataflow
//!   cycle detection so toggle circuits (`door_open = !door_open`) are not falsely quarantined.
//!
//! Non-guarantees:
//! - 60Hz Dataflow / Impulse execution (see s-910) or text DSL parsing (see s-911).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use alchemy_protocol::edit_field_id;

use super::formula_types::{
    FormulaFieldChannel, FormulaOp, FormulaValue, FormulaValueType, FORMULA_ROOT_SCHEMA_VERSION_V1,
};
use super::nodes::MAX_LOGIC_NODES_PER_TICK;
use crate::scene_store::{
    ComponentId, ComponentKind, EntityId, PropValue, SceneStore, FORMULA_NODE_CONST_MAX,
    FORMULA_NODE_CONST_MIN, FORMULA_NODE_FIELD_ID_MAX, FORMULA_NODE_IMPULSE_IN_SLOT_MAX,
};

/// Extracted `FormulaRoot` metadata for one graph boundary in [`FormulaGraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormulaGraphRoot {
    pub root_component_id: ComponentId,
    pub root_entity_id: EntityId,
    pub unpacked: bool,
    pub enabled: bool,
    pub schema_version: u32,
}

/// One typed multi-port node in [`FormulaGraph`].
#[derive(Clone, Debug, PartialEq)]
pub struct FormulaGraphNode {
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub root_entity_id: EntityId,
    pub enabled: bool,
    /// Display/identifier name read from the child Slot's `NODE_NAME` (empty if unset).
    pub name: String,
    pub op: FormulaOp,
    pub value_type: FormulaValueType,
    pub in_a: ComponentId,
    pub in_b: ComponentId,
    pub in_c: ComponentId,
    pub impulse_in: ComponentId,
    /// Upstream Impulse output slot (`0 = Primary/True`, `1 = Alt/False` · s-1057).
    pub impulse_in_slot: u8,
    pub source_entity: EntityId,
    pub source_field_id: u32,
    pub target_entity: EntityId,
    pub target_component: ComponentId,
    pub target_field_id: u32,
    pub field_channel: FormulaFieldChannel,
    pub const_value: FormulaValue,
}

/// Separated Impulse feedback edge (`SetVar` -> `StateVar`), excluded from Dataflow cycle checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormulaFeedbackEdge {
    pub writer_idx: usize,
    pub state_var_idx: usize,
}

/// Deterministic extracted multi-port Formula DAG with cycle & schema quarantine (s-909).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormulaGraph {
    /// Valid `FormulaRoot` components sorted by `root_component_id` ascending.
    pub roots: Vec<FormulaGraphRoot>,
    /// Extracted `FormulaNode` entries sorted by `component_id` ascending.
    pub nodes: Vec<FormulaGraphNode>,
    /// Deterministic Kahn topological indices into [`Self::nodes`] over pure Dataflow edges
    /// (`in_a` / `in_b` / `in_c`), excluding cyclic nodes.
    pub dataflow_topo_order: Vec<usize>,
    /// Node `ComponentId`s quarantined due to a pure Dataflow dependency cycle.
    pub cycle_nodes: Vec<ComponentId>,
    /// Separated `SetVar -> StateVar` Impulse feedback edges (never fed into Dataflow Kahn).
    pub feedback_edges: Vec<FormulaFeedbackEdge>,
    /// `FormulaRoot` `ComponentId`s quarantined fail-closed (e.g. unknown `schema_version`).
    pub quarantined_roots: Vec<ComponentId>,
    /// `FormulaNode` `ComponentId`s quarantined fail-closed (unknown enum or non-finite const).
    pub quarantined_nodes: Vec<ComponentId>,
    /// True when the scene contained more than [`MAX_LOGIC_NODES_PER_TICK`] live Formula nodes.
    pub truncated: bool,
}

impl FormulaGraph {
    /// Extract a deterministic bounded [`FormulaGraph`] from live `FormulaRoot` / `FormulaNode`
    /// records in `store`.
    pub fn from_scene_store(store: &SceneStore) -> Self {
        let mut roots: Vec<FormulaGraphRoot> = Vec::new();
        let mut quarantined_roots: Vec<ComponentId> = Vec::new();
        let mut seen_root_entities: BTreeSet<EntityId> = BTreeSet::new();

        for comp in store
            .components_of_kind(ComponentKind::FormulaRoot)
            .filter(|c| store.is_live(c.owner))
        {
            // Deterministic deduplication if multiple FormulaRoot components exist on one entity.
            if !seen_root_entities.insert(comp.owner) {
                quarantined_roots.push(comp.id);
                continue;
            }
            let schema_version = match comp.property(edit_field_id::FORMULA_ROOT_SCHEMA_VERSION) {
                None => FORMULA_ROOT_SCHEMA_VERSION_V1,
                Some(PropValue::U32(v)) => *v,
                Some(_) => {
                    quarantined_roots.push(comp.id);
                    continue;
                }
            };
            if schema_version != FORMULA_ROOT_SCHEMA_VERSION_V1 {
                quarantined_roots.push(comp.id);
                continue;
            }
            let unpacked = match comp.property(edit_field_id::FORMULA_ROOT_UNPACKED) {
                Some(PropValue::Bool(b)) => *b,
                None => false,
                Some(_) => {
                    quarantined_roots.push(comp.id);
                    continue;
                }
            };
            let prop_enabled = match comp.property(edit_field_id::FORMULA_ROOT_ENABLED) {
                Some(PropValue::Bool(b)) => *b,
                None => true,
                Some(_) => {
                    quarantined_roots.push(comp.id);
                    continue;
                }
            };
            roots.push(FormulaGraphRoot {
                root_component_id: comp.id,
                root_entity_id: comp.owner,
                unpacked,
                enabled: comp.enabled && prop_enabled,
                schema_version,
            });
        }

        let mut nodes: Vec<FormulaGraphNode> = Vec::new();
        let mut quarantined_nodes: Vec<ComponentId> = Vec::new();

        for root in &roots {
            if !root.enabled {
                continue;
            }
            // 1 node = 1 direct child Slot under the FormulaRoot owner entity.
            for &child_eid in store.children_of(Some(root.root_entity_id)) {
                if !store.is_live(child_eid) {
                    continue;
                }
                let slot_name = match store.property(child_eid, edit_field_id::NODE_NAME) {
                    Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("").to_owned(),
                    _ => String::new(),
                };
                for comp in store.entity_components(child_eid) {
                    if comp.kind != ComponentKind::FormulaNode {
                        continue;
                    }
                    match extract_formula_node(comp, root.root_entity_id, &slot_name) {
                        Some(node) => nodes.push(node),
                        None => quarantined_nodes.push(comp.id),
                    }
                }
            }
        }

        nodes.sort_unstable_by_key(|n| n.component_id);
        quarantined_roots.sort_unstable();
        quarantined_nodes.sort_unstable();
        let truncated = nodes.len() > MAX_LOGIC_NODES_PER_TICK;
        if truncated {
            nodes.truncate(MAX_LOGIC_NODES_PER_TICK);
        }

        Self::from_parts(
            roots,
            nodes,
            quarantined_roots,
            quarantined_nodes,
            truncated,
        )
    }

    /// Build Kahn topological order, cycle quarantine, and separated Impulse feedback edges
    /// from an arbitrary list of [`FormulaGraphNode`]s.
    pub fn from_parts(
        mut roots: Vec<FormulaGraphRoot>,
        mut nodes: Vec<FormulaGraphNode>,
        mut quarantined_roots: Vec<ComponentId>,
        mut quarantined_nodes: Vec<ComponentId>,
        truncated: bool,
    ) -> Self {
        roots.sort_unstable_by_key(|r| r.root_component_id);
        roots.dedup_by_key(|r| r.root_component_id);
        nodes.sort_unstable_by_key(|n| n.component_id);
        nodes.dedup_by_key(|n| n.component_id);
        quarantined_roots.sort_unstable();
        quarantined_roots.dedup();
        quarantined_nodes.sort_unstable();
        quarantined_nodes.dedup();

        let n = nodes.len();
        let mut id_to_idx: BTreeMap<ComponentId, usize> = BTreeMap::new();
        for (idx, node) in nodes.iter().enumerate() {
            id_to_idx.insert(node.component_id, idx);
        }

        let mut indegree = vec![0usize; n];
        let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut feedback_edges: Vec<FormulaFeedbackEdge> = Vec::new();

        for (idx, node) in nodes.iter().enumerate() {
            // Pure Dataflow dependency edges: in_a / in_b / in_c -> idx.
            // `ReadComponentField` and `OnButtonPress` store an external scene `ComponentId`
            // in `in_a` rather than an upstream `FormulaNode` output port.
            let dataflow_inputs: &[ComponentId] = match node.op {
                FormulaOp::ReadComponentField | FormulaOp::OnButtonPress => &[],
                _ => &[node.in_a, node.in_b, node.in_c],
            };
            for &src_cid in dataflow_inputs {
                if src_cid == 0 {
                    continue;
                }
                if let Some(&src_idx) = id_to_idx.get(&src_cid) {
                    if nodes[src_idx].root_entity_id == node.root_entity_id
                        && !outgoing[src_idx].contains(&idx)
                    {
                        outgoing[src_idx].push(idx);
                        indegree[idx] += 1;
                    }
                }
            }

            // Separated Impulse feedback edge: SetVar -> StateVar (same FormulaRoot only · s-940).
            // Intentionally NOT added to Kahn indegree/outgoing so toggle circuits
            // (`StateVar -> Not -> SetVar -> StateVar`) are not falsely quarantined.
            if node.op.is_feedback_writer() && node.target_component != 0 {
                if let Some(&state_var_idx) = id_to_idx.get(&node.target_component) {
                    if nodes[state_var_idx].op == FormulaOp::StateVar
                        && nodes[state_var_idx].root_entity_id == node.root_entity_id
                    {
                        feedback_edges.push(FormulaFeedbackEdge {
                            writer_idx: idx,
                            state_var_idx,
                        });
                    }
                }
            }
        }

        // BTreeSet ensures deterministic lowest-index (lowest component_id) tie-breaking.
        let mut ready: BTreeSet<usize> = BTreeSet::new();
        for (idx, &deg) in indegree.iter().enumerate() {
            if deg == 0 {
                ready.insert(idx);
            }
        }

        let mut dataflow_topo_order = Vec::with_capacity(n);
        while let Some(u) = ready.pop_first() {
            dataflow_topo_order.push(u);
            for &v in &outgoing[u] {
                indegree[v] -= 1;
                if indegree[v] == 0 {
                    ready.insert(v);
                }
            }
        }

        let mut cycle_nodes = Vec::new();
        if dataflow_topo_order.len() < n {
            for (idx, &deg) in indegree.iter().enumerate() {
                if deg > 0 {
                    cycle_nodes.push(nodes[idx].component_id);
                }
            }
            // Drop feedback edges whose endpoints were quarantined by a pure Dataflow cycle.
            feedback_edges
                .retain(|edge| indegree[edge.writer_idx] == 0 && indegree[edge.state_var_idx] == 0);
        }

        Self {
            roots,
            nodes,
            dataflow_topo_order,
            cycle_nodes,
            feedback_edges,
            quarantined_roots,
            quarantined_nodes,
            truncated,
        }
    }

    /// Look up a node by `component_id` via binary search.
    #[inline]
    pub fn find_node(&self, component_id: ComponentId) -> Option<&FormulaGraphNode> {
        self.nodes
            .binary_search_by_key(&component_id, |n| n.component_id)
            .ok()
            .map(|idx| &self.nodes[idx])
    }
}

fn extract_formula_node(
    comp: &crate::scene_store::ComponentRecord,
    root_entity_id: EntityId,
    slot_name: &str,
) -> Option<FormulaGraphNode> {
    let op = match comp.property(edit_field_id::FORMULA_NODE_OP) {
        None => FormulaOp::default(),
        Some(PropValue::U32(raw)) => FormulaOp::from_u32(*raw)?,
        Some(_) => return None,
    };
    let value_type = match comp.property(edit_field_id::FORMULA_NODE_VALUE_TYPE) {
        None => FormulaValueType::default(),
        Some(PropValue::U32(raw)) => FormulaValueType::from_u32(*raw)?,
        Some(_) => return None,
    };
    let field_channel = match comp.property(edit_field_id::FORMULA_NODE_FIELD_CHANNEL) {
        None => FormulaFieldChannel::default(),
        Some(PropValue::U32(raw)) => FormulaFieldChannel::from_u32(*raw)?,
        Some(_) => return None,
    };
    let const_f32x4 = match comp.property(edit_field_id::FORMULA_NODE_CONST_F32X4) {
        None => [0.0; 4],
        Some(PropValue::F32x4(v)) => {
            if !v.iter().all(|x| {
                x.is_finite() && (FORMULA_NODE_CONST_MIN..=FORMULA_NODE_CONST_MAX).contains(x)
            }) {
                return None;
            }
            *v
        }
        Some(_) => return None,
    };
    let const_u32 = match comp.property(edit_field_id::FORMULA_NODE_CONST_U32) {
        None => 0,
        Some(PropValue::U32(v)) => *v,
        Some(_) => return None,
    };
    let in_a = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IN_A)?;
    let in_b = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IN_B)?;
    let in_c = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IN_C)?;
    let impulse_in = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IMPULSE_IN)?;
    let impulse_in_slot_raw = read_u32(comp, edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT)?;
    if impulse_in_slot_raw > FORMULA_NODE_IMPULSE_IN_SLOT_MAX {
        return None;
    }
    let impulse_in_slot = impulse_in_slot_raw as u8;
    let source_entity = read_entity_ref(comp, edit_field_id::FORMULA_NODE_SOURCE_ENTITY)?;
    let source_field_id = read_u32(comp, edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID)?;
    if source_field_id > FORMULA_NODE_FIELD_ID_MAX {
        return None;
    }
    let target_entity = read_entity_ref(comp, edit_field_id::FORMULA_NODE_TARGET_ENTITY)?;
    let target_component = read_comp_ref(comp, edit_field_id::FORMULA_NODE_TARGET_COMPONENT)?;
    let target_field_id = read_u32(comp, edit_field_id::FORMULA_NODE_TARGET_FIELD_ID)?;
    if target_field_id > FORMULA_NODE_FIELD_ID_MAX {
        return None;
    }

    let const_value = FormulaValue::from_const_payload(
        value_type,
        const_f32x4,
        const_u32,
        source_entity,
        target_component,
    )?;

    Some(FormulaGraphNode {
        component_id: comp.id,
        owner_entity_id: comp.owner,
        root_entity_id,
        enabled: comp.enabled,
        name: slot_name.to_owned(),
        op,
        value_type,
        in_a,
        in_b,
        in_c,
        impulse_in,
        impulse_in_slot,
        source_entity,
        source_field_id,
        target_entity,
        target_component,
        target_field_id,
        field_channel,
        const_value,
    })
}

fn read_comp_ref(comp: &crate::scene_store::ComponentRecord, field_id: u32) -> Option<ComponentId> {
    match comp.property(field_id) {
        None => Some(0),
        Some(PropValue::ComponentRef(id)) => Some(*id),
        Some(_) => None,
    }
}

fn read_entity_ref(comp: &crate::scene_store::ComponentRecord, field_id: u32) -> Option<EntityId> {
    match comp.property(field_id) {
        None => Some(0),
        Some(PropValue::EntityRef(id)) => Some(*id),
        Some(_) => None,
    }
}

fn read_u32(comp: &crate::scene_store::ComponentRecord, field_id: u32) -> Option<u32> {
    match comp.property(field_id) {
        None => Some(0),
        Some(PropValue::U32(v)) => Some(*v),
        Some(_) => None,
    }
}
