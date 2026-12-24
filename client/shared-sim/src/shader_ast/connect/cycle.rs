//! Pure DAG cycle pre-detection for `ShaderGraph` port wiring (s-1052).

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use super::super::graph::ShaderGraph;
use crate::scene_store::ComponentId;

/// True when adding edge `src_cid -> dst_cid` would form a dependency cycle in `graph`.
pub fn would_create_shader_cycle(
    graph: &ShaderGraph,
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
        let arity = node.op.input_arity();
        for &up_cid in node.inputs.iter().take(arity) {
            if up_cid != 0 && !visited.contains(&up_cid) {
                stack.push(up_cid);
            }
        }
    }
    false
}
