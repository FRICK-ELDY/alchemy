//! Pure Dataflow and Impulse cycle detection for `FormulaGraph` pre-validation (s-914).

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use super::super::formula_graph::FormulaGraph;
use super::super::formula_types::FormulaOp;
use crate::scene_store::ComponentId;

/// True when adding pure Dataflow edge `src_cid -> dst_cid` would form a cycle in `graph`.
pub fn would_create_dataflow_cycle(
    graph: &FormulaGraph,
    src_cid: ComponentId,
    dst_cid: ComponentId,
) -> bool {
    if src_cid == dst_cid {
        return true;
    }
    let mut visited: BTreeSet<ComponentId> = BTreeSet::new();
    let mut stack: Vec<ComponentId> = vec![src_cid];
    while let Some(cur_cid) = stack.pop() {
        if cur_cid == dst_cid {
            return true;
        }
        if !visited.insert(cur_cid) {
            continue;
        }
        let Some(node) = graph.find_node(cur_cid) else {
            continue;
        };
        let inputs: &[ComponentId] = match node.op {
            FormulaOp::ReadComponentField | FormulaOp::OnButtonPress => &[],
            _ => &[node.in_a, node.in_b, node.in_c],
        };
        for &up_cid in inputs {
            if up_cid != 0 && !visited.contains(&up_cid) {
                stack.push(up_cid);
            }
        }
    }
    false
}

/// True when adding Impulse edge `src_cid -> dst_cid` would form an Impulse cycle in `graph`.
pub fn would_create_impulse_cycle(
    graph: &FormulaGraph,
    src_cid: ComponentId,
    dst_cid: ComponentId,
) -> bool {
    if src_cid == dst_cid {
        return true;
    }
    let mut visited: BTreeSet<ComponentId> = BTreeSet::new();
    let mut cur = src_cid;
    while cur != 0 && visited.insert(cur) {
        if cur == dst_cid {
            return true;
        }
        let Some(node) = graph.find_node(cur) else {
            break;
        };
        cur = node.impulse_in;
    }
    false
}
