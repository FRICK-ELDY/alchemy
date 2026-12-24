//! Canonical section ordering, deterministic ID assignment, and final [`ShaderGraph`] build (s-1048).
//!
//! Guarantees:
//! - Emits nodes in canonical section order (`param` -> `tex` -> Kahn-sorted pure Dataflow
//!   -> `surface`) with 1-based sequential `ComponentId`s (`1..=N`).
//! - Guarantees collision-free auto-generated names (`n_<cid>`) for anonymous intermediate nodes.
//! - Double-checks `graph.is_valid()` fail-closed as defense-in-depth.
//!
//! Non-guarantees:
//! - Preservation of arbitrary external `SceneStore` component IDs (see s-1051 Diff Apply).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use crate::scene_store::{ComponentId, EntityId, ShaderMode, SHADER_ROOT_SCHEMA_VERSION_V1};

use super::super::super::budget::MAX_SHADER_NODES;
use super::super::super::graph::{ShaderGraph, ShaderGraphNode, ShaderGraphRoot};
use super::super::super::types::ShaderOp;
use super::super::error::{ShaderDslError, ShaderDslErrorKind, ShaderDslSpan};
use super::lower::LowerCtx;

impl LowerCtx {
    pub(super) fn finalize_canonical_graph(self) -> Result<ShaderGraph, ShaderDslError> {
        let total = self.nodes.len();
        if total > MAX_SHADER_NODES {
            return Err(ShaderDslError::new(
                ShaderDslSpan::START,
                ShaderDslErrorKind::NodeBudgetExceeded {
                    count: total,
                    max: MAX_SHADER_NODES,
                },
            ));
        }

        // Canonical section order matching `formatter.rs` 1:1.
        let mut order: Vec<usize> = Vec::with_capacity(total);
        for (i, n) in self.nodes.iter().enumerate() {
            if n.op.is_value_param() {
                order.push(i);
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            if n.op.is_texture_param() {
                order.push(i);
            }
        }

        let mut pure_set: BTreeSet<usize> = BTreeSet::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if !n.op.is_value_param() && !n.op.is_texture_param() && n.op != ShaderOp::SurfaceOut {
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
            for src in n.inputs.into_iter().flatten() {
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
            if n.op == ShaderOp::SurfaceOut {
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
            let mut inputs = [0 as ComponentId; 4];
            for (slot, src) in inputs.iter_mut().zip(d.inputs.iter()) {
                if let Some(src_idx) = src {
                    *slot = draft_to_cid[*src_idx];
                }
            }
            final_nodes.push(ShaderGraphNode {
                component_id: cid,
                owner_entity_id: cid as EntityId,
                root_entity_id: 1,
                enabled: true,
                name,
                op: d.op,
                value_type: d.value_type,
                inputs,
                const_f32x4: d.const_f32x4,
                param_range: d.param_range,
                param_u32: d.param_u32,
                texture_ref: d.texture_ref,
            });
        }

        let root = ShaderGraphRoot {
            root_component_id: 1,
            root_entity_id: 1,
            mode: ShaderMode::DualAst,
            unpacked: false,
            enabled: true,
            schema_version: SHADER_ROOT_SCHEMA_VERSION_V1,
        };
        let graph = ShaderGraph::from_parts(root, final_nodes, Vec::new(), Vec::new());
        if !graph.cycle_nodes.is_empty() {
            return Err(ShaderDslError::new(
                ShaderDslSpan::START,
                ShaderDslErrorKind::CycleDetected {
                    symbols: graph
                        .cycle_nodes
                        .iter()
                        .map(|cid| format!("n_{cid}"))
                        .collect(),
                },
            ));
        }
        if !graph.is_valid() {
            return Err(ShaderDslError::new(
                ShaderDslSpan::START,
                ShaderDslErrorKind::IrValidationFailed {
                    detail: format!("{:?}", graph.errors),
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
