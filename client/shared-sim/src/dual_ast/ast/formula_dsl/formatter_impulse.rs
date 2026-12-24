//! Recursive canonical formatter for Impulse triggers, sinks, and control-flow blocks (s-1062).
//!
//! Guarantees:
//! - Deterministically formats `If` / `Else`, `Delay`, `Sequence`, and chained sinks following
//!   `(impulse_in, impulse_in_slot)` edges with cycle-safe `visited` tracking.
//! - Preserves exact `Sequence` slot-0 vs slot-1 boundaries (wrapping multi-statement or empty
//!   slot-0 chains in `{ ... }` blocks) so `parse_formula_dsl(&format_formula_dsl(&ast)) == Ok(ast)`.
//!
//! Non-guarantees:
//! - Dataflow declaration formatting (see [`super::formatter`]).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::super::formula_graph::FormulaGraph;
use super::super::formula_types::{FormulaOp, FormulaValue};
use super::formatter::{format_f32, format_field_ref, name_of};
use crate::scene_store::ComponentId;

/// Format all Impulse `on` blocks and nested control-flow statements into `out`.
pub(super) fn write_impulse_sections(
    out: &mut String,
    graph: &FormulaGraph,
    names: &BTreeMap<ComponentId, String>,
) {
    let mut children_by_impulse: BTreeMap<(ComponentId, u8), Vec<usize>> = BTreeMap::new();
    for (idx, node) in graph.nodes.iter().enumerate() {
        if node.op.accepts_impulse_in() && node.impulse_in != 0 {
            children_by_impulse
                .entry((node.impulse_in, node.impulse_in_slot))
                .or_default()
                .push(idx);
        }
    }
    for node in &graph.nodes {
        if !node.op.is_impulse_trigger() {
            continue;
        }
        let header = format_trigger_header(node, names);
        let _ = writeln!(out, "on {header} {{");
        let mut visited: BTreeSet<ComponentId> = BTreeSet::new();
        visited.insert(node.component_id);
        write_impulse_chain(
            out,
            graph,
            &children_by_impulse,
            names,
            node.component_id,
            0,
            1,
            &mut visited,
        );
        let _ = writeln!(out, "}}");
    }
}

fn format_trigger_header(
    node: &super::super::formula_graph::FormulaGraphNode,
    names: &BTreeMap<ComponentId, String>,
) -> String {
    match node.op {
        FormulaOp::OnButtonPress => format!("button(comp({}))", node.in_a),
        FormulaOp::OnTimer => {
            if node.in_a != 0 {
                format!("timer({})", name_of(names, node.in_a))
            } else {
                let sec = match node.const_value {
                    FormulaValue::F32(f) => f,
                    _ => 1.0,
                };
                format!("timer({})", format_f32(sec))
            }
        }
        FormulaOp::OnGrabStart => format!("grab_start(entity({}))", node.source_entity),
        FormulaOp::OnGrabEnd => format!("grab_end(entity({}))", node.source_entity),
        FormulaOp::OnContactEnter => format!("contact_enter(entity({}))", node.source_entity),
        FormulaOp::OnContactExit => format!("contact_exit(entity({}))", node.source_entity),
        FormulaOp::OnGazeEnter => format!("gaze_enter(entity({}))", node.source_entity),
        FormulaOp::OnGazeExit => format!("gaze_exit(entity({}))", node.source_entity),
        FormulaOp::OnPulse => match node.const_value {
            FormulaValue::I32(v) if v != 0 => format!("pulse({})", v as u32),
            _ => "pulse()".to_owned(),
        },
        _ => "pulse()".to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn write_impulse_chain(
    out: &mut String,
    graph: &FormulaGraph,
    children_by_impulse: &BTreeMap<(ComponentId, u8), Vec<usize>>,
    names: &BTreeMap<ComponentId, String>,
    parent_cid: ComponentId,
    slot: u8,
    indent: usize,
    visited: &mut BTreeSet<ComponentId>,
) {
    let Some(child_indices) = children_by_impulse.get(&(parent_cid, slot)) else {
        return;
    };
    let pad = "    ".repeat(indent);
    for &child_idx in child_indices {
        let node = &graph.nodes[child_idx];
        if !visited.insert(node.component_id) {
            continue;
        }
        match node.op {
            FormulaOp::SetVar => {
                let var_name = name_of(names, node.target_component);
                let val_name = name_of(names, node.in_a);
                let _ = writeln!(out, "{pad}{var_name} = {val_name};");
                write_impulse_chain(
                    out,
                    graph,
                    children_by_impulse,
                    names,
                    node.component_id,
                    0,
                    indent,
                    visited,
                );
            }
            FormulaOp::SetField => {
                let field_str = format_field_ref(node.target_field_id, node.field_channel);
                let val_name = name_of(names, node.in_a);
                let _ = writeln!(
                    out,
                    "{pad}set comp({}).{field_str} = {val_name};",
                    node.target_component
                );
                write_impulse_chain(
                    out,
                    graph,
                    children_by_impulse,
                    names,
                    node.component_id,
                    0,
                    indent,
                    visited,
                );
            }
            FormulaOp::SetNodeActive => {
                let val_name = name_of(names, node.in_a);
                let _ = writeln!(
                    out,
                    "{pad}set entity({}).NODE_ACTIVE = {val_name};",
                    node.target_entity
                );
                write_impulse_chain(
                    out,
                    graph,
                    children_by_impulse,
                    names,
                    node.component_id,
                    0,
                    indent,
                    visited,
                );
            }
            FormulaOp::If => {
                let cond = name_of(names, node.in_a);
                let _ = writeln!(out, "{pad}if ({cond}) {{");
                write_impulse_chain(
                    out,
                    graph,
                    children_by_impulse,
                    names,
                    node.component_id,
                    0,
                    indent + 1,
                    visited,
                );
                if has_unvisited_child(graph, children_by_impulse, node.component_id, 1, visited) {
                    let _ = writeln!(out, "{pad}}} else {{");
                    write_impulse_chain(
                        out,
                        graph,
                        children_by_impulse,
                        names,
                        node.component_id,
                        1,
                        indent + 1,
                        visited,
                    );
                }
                let _ = writeln!(out, "{pad}}}");
            }
            FormulaOp::Delay => {
                let dur = if node.in_a != 0 {
                    name_of(names, node.in_a)
                } else {
                    let sec = match node.const_value {
                        FormulaValue::F32(f) => f,
                        _ => 0.0,
                    };
                    format_f32(sec)
                };
                let _ = writeln!(out, "{pad}delay({dur}) {{");
                write_impulse_chain(
                    out,
                    graph,
                    children_by_impulse,
                    names,
                    node.component_id,
                    0,
                    indent + 1,
                    visited,
                );
                let _ = writeln!(out, "{pad}}}");
            }
            FormulaOp::Sequence => {
                let _ = writeln!(out, "{pad}sequence {{");
                let has_slot1 =
                    has_unvisited_child(graph, children_by_impulse, node.component_id, 1, visited);
                let slot0_multi = slot_chain_has_multiple_stmts(
                    graph,
                    children_by_impulse,
                    node.component_id,
                    0,
                    visited,
                );
                let slot0_empty =
                    !has_unvisited_child(graph, children_by_impulse, node.component_id, 0, visited);
                if slot0_multi || (slot0_empty && has_slot1) {
                    let inner_pad = "    ".repeat(indent + 1);
                    let _ = writeln!(out, "{inner_pad}{{");
                    write_impulse_chain(
                        out,
                        graph,
                        children_by_impulse,
                        names,
                        node.component_id,
                        0,
                        indent + 2,
                        visited,
                    );
                    let _ = writeln!(out, "{inner_pad}}}");
                } else {
                    write_impulse_chain(
                        out,
                        graph,
                        children_by_impulse,
                        names,
                        node.component_id,
                        0,
                        indent + 1,
                        visited,
                    );
                }
                if has_slot1 {
                    write_impulse_chain(
                        out,
                        graph,
                        children_by_impulse,
                        names,
                        node.component_id,
                        1,
                        indent + 1,
                        visited,
                    );
                }
                let _ = writeln!(out, "{pad}}}");
            }
            _ => {}
        }
    }
}

fn has_unvisited_child(
    graph: &FormulaGraph,
    children_by_impulse: &BTreeMap<(ComponentId, u8), Vec<usize>>,
    parent_cid: ComponentId,
    slot: u8,
    visited: &BTreeSet<ComponentId>,
) -> bool {
    children_by_impulse
        .get(&(parent_cid, slot))
        .is_some_and(|list| {
            list.iter()
                .any(|&idx| !visited.contains(&graph.nodes[idx].component_id))
        })
}

fn slot_chain_has_multiple_stmts(
    graph: &FormulaGraph,
    children_by_impulse: &BTreeMap<(ComponentId, u8), Vec<usize>>,
    parent_cid: ComponentId,
    slot: u8,
    visited: &BTreeSet<ComponentId>,
) -> bool {
    let Some(list) = children_by_impulse.get(&(parent_cid, slot)) else {
        return false;
    };
    let unvisited: Vec<usize> = list
        .iter()
        .copied()
        .filter(|&idx| !visited.contains(&graph.nodes[idx].component_id))
        .collect();
    if unvisited.len() > 1 {
        return true;
    }
    let Some(&only_idx) = unvisited.first() else {
        return false;
    };
    let node = &graph.nodes[only_idx];
    node.op.is_impulse_sink()
        && has_unvisited_child(graph, children_by_impulse, node.component_id, 0, visited)
}
