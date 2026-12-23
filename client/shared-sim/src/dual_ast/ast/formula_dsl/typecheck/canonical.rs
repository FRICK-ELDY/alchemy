//! Canonical section ordering, deterministic ID assignment, and final `FormulaGraph` construction (s-911).
//!
//! Guarantees:
//! - Emits nodes in canonical section order (`ReadComponentField` -> `StateVar` -> Kahn-sorted
//!   pure Dataflow -> `Drive*` -> Impulse) with 1-based sequential `ComponentId`s (`1..=N`).
//! - Guarantees collision-free auto-generated names (`n_<cid>`) and double-checks Kahn acyclicity.
//!
//! Non-guarantees:
//! - Preservation of arbitrary external `SceneStore` component IDs (handled by s-912 Diff Apply).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use super::super::super::formula_graph::{FormulaGraph, FormulaGraphNode, FormulaGraphRoot};
use super::super::super::formula_types::{FormulaOp, FORMULA_ROOT_SCHEMA_VERSION_V1};
use super::super::super::nodes::MAX_LOGIC_NODES_PER_TICK;
use super::super::error::{FormulaDslError, FormulaDslErrorKind, FormulaDslSpan};
use super::lower::LowerCtx;
use crate::scene_store::{ComponentId, EntityId};

impl LowerCtx {
    pub(super) fn finalize_canonical_graph(self) -> Result<FormulaGraph, FormulaDslError> {
        let total = self.nodes.len();
        if total > MAX_LOGIC_NODES_PER_TICK {
            return Err(FormulaDslError::new(
                FormulaDslSpan::START,
                FormulaDslErrorKind::TooManyNodes {
                    count: total,
                    max: MAX_LOGIC_NODES_PER_TICK,
                },
            ));
        }

        // Canonical section order matching `formatter.rs` 1:1.
        let mut order: Vec<usize> = Vec::with_capacity(total);
        for (i, n) in self.nodes.iter().enumerate() {
            if n.op == FormulaOp::ReadComponentField {
                order.push(i);
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            if n.op == FormulaOp::StateVar {
                order.push(i);
            }
        }

        let mut pure_set: BTreeSet<usize> = BTreeSet::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if !matches!(
                n.op,
                FormulaOp::ReadComponentField
                    | FormulaOp::StateVar
                    | FormulaOp::DriveField
                    | FormulaOp::DriveTransformDelta
                    | FormulaOp::Display
            ) && !n.op.is_impulse_trigger()
                && !n.op.is_impulse_sink()
                && !n.op.is_impulse_flow_control()
            {
                pure_set.insert(i);
            }
        }

        let mut indeg: BTreeMap<usize, usize> = BTreeMap::new();
        let mut out_edges: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &idx in &pure_set {
            indeg.insert(idx, 0);
        }
        for &idx in &pure_set {
            let n = &self.nodes[idx];
            for src in [n.in_a_node, n.in_b_node, n.in_c_node]
                .into_iter()
                .flatten()
            {
                if pure_set.contains(&src) {
                    let list = out_edges.entry(src).or_default();
                    if !list.contains(&idx) {
                        list.push(idx);
                        *indeg.entry(idx).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut ready: BTreeSet<usize> = indeg
            .iter()
            .filter_map(|(&idx, &d)| (d == 0).then_some(idx))
            .collect();
        while let Some(u) = ready.pop_first() {
            order.push(u);
            if let Some(children) = out_edges.get(&u) {
                for &v in children {
                    if let Some(d) = indeg.get_mut(&v) {
                        *d -= 1;
                        if *d == 0 {
                            ready.insert(v);
                        }
                    }
                }
            }
        }

        for (i, n) in self.nodes.iter().enumerate() {
            if matches!(n.op, FormulaOp::DriveField | FormulaOp::DriveTransformDelta) {
                order.push(i);
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            if n.op == FormulaOp::Display {
                order.push(i);
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            if n.op.is_impulse_trigger() || n.op.is_impulse_sink() || n.op.is_impulse_flow_control()
            {
                order.push(i);
            }
        }

        let mut draft_to_cid: Vec<ComponentId> = vec![0; total];
        for (pos, &draft_idx) in order.iter().enumerate() {
            draft_to_cid[draft_idx] = (pos + 1) as ComponentId;
        }

        let mut used_names: BTreeSet<String> =
            self.nodes.iter().filter_map(|n| n.name.clone()).collect();
        let mut final_nodes = Vec::with_capacity(total);
        for &draft_idx in &order {
            let d = &self.nodes[draft_idx];
            let cid = draft_to_cid[draft_idx];
            let name = match &d.name {
                Some(explicit) => explicit.clone(),
                None => {
                    let generated = alloc_auto_name(cid, &used_names);
                    used_names.insert(generated.clone());
                    generated
                }
            };
            let in_a = d
                .in_a_node
                .map(|i| draft_to_cid[i])
                .unwrap_or(d.in_a_ext_comp);
            let in_b = d.in_b_node.map(|i| draft_to_cid[i]).unwrap_or(0);
            let in_c = d.in_c_node.map(|i| draft_to_cid[i]).unwrap_or(0);
            let impulse_in = d.impulse_in_node.map(|i| draft_to_cid[i]).unwrap_or(0);
            let target_component = d
                .target_var_node
                .map(|i| draft_to_cid[i])
                .unwrap_or(d.target_ext_comp);
            final_nodes.push(FormulaGraphNode {
                component_id: cid,
                owner_entity_id: cid as EntityId,
                root_entity_id: 1,
                enabled: true,
                name,
                op: d.op,
                value_type: d.value_type,
                in_a,
                in_b,
                in_c,
                impulse_in,
                impulse_in_slot: d.impulse_in_slot,
                source_entity: d.source_entity,
                source_field_id: d.source_field_id,
                target_entity: d.target_entity,
                target_component,
                target_field_id: d.target_field_id,
                field_channel: d.field_channel,
                const_value: d.const_value,
            });
        }

        let roots = vec![FormulaGraphRoot {
            root_component_id: 1,
            root_entity_id: 1,
            unpacked: false,
            enabled: true,
            schema_version: FORMULA_ROOT_SCHEMA_VERSION_V1,
        }];
        let graph = FormulaGraph::from_parts(roots, final_nodes, Vec::new(), Vec::new(), false);
        if !graph.cycle_nodes.is_empty() {
            return Err(FormulaDslError::new(
                FormulaDslSpan::START,
                FormulaDslErrorKind::DataflowCycle {
                    symbols: graph
                        .cycle_nodes
                        .iter()
                        .map(|cid| format!("n_{cid}"))
                        .collect(),
                },
            ));
        }
        Ok(graph)
    }
}

fn alloc_auto_name(cid: ComponentId, used: &BTreeSet<String>) -> String {
    let base = format!("n_{cid}");
    if !used.contains(&base) {
        return base;
    }
    let mut suffix = 1u32;
    loop {
        let candidate = format!("n_{cid}_{suffix}");
        if !used.contains(&candidate) {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}
