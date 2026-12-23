//! Deterministic canonical Formula text DSL formatter (s-911).
//!
//! Guarantees:
//! - Always produces byte-identical canonical Formula DSL text for a given [`FormulaGraph`].
//! - Normalizes empty, non-identifier, reserved, or duplicate child-Slot `NODE_NAME`s into
//!   deterministic `n_<component_id>` identifiers (with collision-free suffix if needed).
//! - Section order (`bind` -> `var` -> `let` -> `drive` -> `on`) mirrors [`super::typecheck`]
//!   so `parse_formula_dsl(&format_formula_dsl(&ast)) == Ok(ast)` for canonical ASTs.
//!
//! Non-guarantees:
//! - Preserving user comments, custom whitespace, or original inline expression grouping.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use super::super::formula_graph::{FormulaGraph, FormulaGraphNode};
use super::super::formula_types::{FormulaFieldChannel, FormulaOp, FormulaValue, FormulaValueType};
use super::fields::{field_name_from_id, format_channel_suffix, infer_read_field_type};
use super::parser::is_reserved_identifier;
use crate::scene_store::ComponentId;

/// Format a [`FormulaGraph`] into deterministic canonical Formula text DSL.
#[must_use]
pub fn format_formula_dsl(graph: &FormulaGraph) -> String {
    let names = build_normalized_names(graph);
    let mut out = String::with_capacity(graph.nodes.len().saturating_mul(64));

    // Section 1: `bind` (ReadComponentField) in ascending component_id order.
    for node in &graph.nodes {
        if node.op != FormulaOp::ReadComponentField {
            continue;
        }
        let name = name_of(&names, node.component_id);
        let field_str = format_field_ref(node.source_field_id, node.field_channel);
        let needs_ty = infer_read_field_type(node.source_field_id, node.field_channel)
            != Some(node.value_type);
        if needs_ty {
            let _ = writeln!(
                out,
                "bind {name}: {} = comp({}).{field_str};",
                format_type(node.value_type),
                node.in_a
            );
        } else {
            let _ = writeln!(out, "bind {name} = comp({}).{field_str};", node.in_a);
        }
    }

    // Section 2: `var` (StateVar) in ascending component_id order.
    for node in &graph.nodes {
        if node.op != FormulaOp::StateVar {
            continue;
        }
        let name = name_of(&names, node.component_id);
        let _ = writeln!(
            out,
            "var {name}: {} = {};",
            format_type(node.value_type),
            format_value(node.const_value)
        );
    }

    // Section 3: `let` (pure Dataflow nodes) in deterministic Kahn topological order.
    for &idx in &graph.dataflow_topo_order {
        let Some(node) = graph.nodes.get(idx) else {
            continue;
        };
        if matches!(
            node.op,
            FormulaOp::ReadComponentField
                | FormulaOp::StateVar
                | FormulaOp::DriveField
                | FormulaOp::DriveTransformDelta
                | FormulaOp::Display
        ) || node.op.is_impulse_trigger()
            || node.op.is_impulse_sink()
            || node.op.is_impulse_flow_control()
        {
            continue;
        }
        let name = name_of(&names, node.component_id);
        let expr = format_dataflow_expr(node, &names);
        let _ = writeln!(
            out,
            "let {name}: {} = {expr};",
            format_type(node.value_type)
        );
    }

    // Section 4: `drive` (DriveField / DriveTransformDelta) in ascending component_id order.
    for node in &graph.nodes {
        match node.op {
            FormulaOp::DriveField => {
                let field_str = format_field_ref(node.target_field_id, node.field_channel);
                let src = name_of(&names, node.in_a);
                let _ = writeln!(
                    out,
                    "drive comp({}).{field_str} = {src};",
                    node.target_component
                );
            }
            FormulaOp::DriveTransformDelta => {
                let mut parts = Vec::new();
                if node.in_a != 0 {
                    parts.push(format!("y: {}", name_of(&names, node.in_a)));
                }
                if node.in_b != 0 {
                    parts.push(format!("yaw: {}", name_of(&names, node.in_b)));
                }
                if !parts.is_empty() {
                    let _ = writeln!(
                        out,
                        "drive entity({}).transform_delta({});",
                        node.target_entity,
                        parts.join(", ")
                    );
                }
            }
            _ => {}
        }
    }

    // Section 5: `on` (Impulse triggers + chained sinks) in ascending trigger component_id order.
    let mut children_by_impulse: BTreeMap<ComponentId, Vec<usize>> = BTreeMap::new();
    for (idx, node) in graph.nodes.iter().enumerate() {
        if node.op.is_impulse_sink() && node.impulse_in != 0 {
            children_by_impulse
                .entry(node.impulse_in)
                .or_default()
                .push(idx);
        }
    }
    for node in &graph.nodes {
        if !node.op.is_impulse_trigger() {
            continue;
        }
        let header = format_trigger_header(node, &names);
        let _ = writeln!(out, "on {header} {{");

        // Bounded deterministic traversal from this trigger along `impulse_in` edges.
        let mut queue: VecDeque<ComponentId> = VecDeque::new();
        let mut visited: BTreeSet<ComponentId> = BTreeSet::new();
        queue.push_back(node.component_id);
        visited.insert(node.component_id);
        while let Some(parent_cid) = queue.pop_front() {
            let Some(child_indices) = children_by_impulse.get(&parent_cid) else {
                continue;
            };
            for &child_idx in child_indices {
                let sink = &graph.nodes[child_idx];
                if !visited.insert(sink.component_id) {
                    continue;
                }
                write_impulse_stmt(&mut out, sink, &names);
                queue.push_back(sink.component_id);
            }
        }
        let _ = writeln!(out, "}}");
    }

    out
}

fn is_named_dataflow_node(op: FormulaOp) -> bool {
    !matches!(
        op,
        FormulaOp::DriveField | FormulaOp::DriveTransformDelta | FormulaOp::Display
    ) && !op.is_impulse_trigger()
        && !op.is_impulse_sink()
        && !op.is_impulse_flow_control()
}

fn build_normalized_names(graph: &FormulaGraph) -> BTreeMap<ComponentId, String> {
    // Count valid non-reserved identifier names across all named Dataflow nodes only
    // (`bind` / `var` / `let`), ignoring unnamed sink/trigger slots so they cannot shadow symbols.
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for node in &graph.nodes {
        if is_named_dataflow_node(node.op) && is_valid_dsl_ident(&node.name) {
            *counts.entry(node.name.as_str()).or_insert(0) += 1;
        }
    }

    let mut assigned: BTreeMap<ComponentId, String> = BTreeMap::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();

    // First pass: keep unique valid identifiers on named Dataflow nodes.
    for node in &graph.nodes {
        if is_named_dataflow_node(node.op)
            && is_valid_dsl_ident(&node.name)
            && counts.get(node.name.as_str()) == Some(&1)
        {
            assigned.insert(node.component_id, node.name.clone());
            taken.insert(node.name.clone());
        }
    }

    // Second pass: normalize empty, invalid, reserved, or duplicate names to `n_<component_id>`.
    for node in &graph.nodes {
        if !is_named_dataflow_node(node.op) || assigned.contains_key(&node.component_id) {
            continue;
        }
        let mut candidate = format!("n_{}", node.component_id);
        if taken.contains(&candidate) {
            let mut suffix = 1u32;
            loop {
                let alt = format!("n_{}_{suffix}", node.component_id);
                if !taken.contains(&alt) {
                    candidate = alt;
                    break;
                }
                suffix = suffix.saturating_add(1);
            }
        }
        taken.insert(candidate.clone());
        assigned.insert(node.component_id, candidate);
    }

    assigned
}

fn is_valid_dsl_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !is_reserved_identifier(s)
}

fn name_of(names: &BTreeMap<ComponentId, String>, cid: ComponentId) -> String {
    names
        .get(&cid)
        .cloned()
        .unwrap_or_else(|| format!("n_{cid}"))
}

fn format_type(ty: FormulaValueType) -> &'static str {
    match ty {
        FormulaValueType::Bool => "bool",
        FormulaValueType::I32 => "i32",
        FormulaValueType::F32 => "f32",
        FormulaValueType::Vec3 => "vec3",
        FormulaValueType::Quat => "quat",
        FormulaValueType::EntityRef => "entity",
        FormulaValueType::ComponentRef => "comp",
    }
}

fn format_f32(v: f32) -> String {
    let norm = if v == 0.0 { 0.0 } else { v };
    let s = norm.to_string();
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

fn format_value(val: FormulaValue) -> String {
    match val {
        FormulaValue::Bool(b) => if b { "true" } else { "false" }.to_owned(),
        FormulaValue::I32(i) => i.to_string(),
        FormulaValue::F32(f) => format_f32(f),
        FormulaValue::Vec3(a) => format!(
            "vec3({}, {}, {})",
            format_f32(a[0]),
            format_f32(a[1]),
            format_f32(a[2])
        ),
        FormulaValue::Quat(q) => format!(
            "quat({}, {}, {}, {})",
            format_f32(q[0]),
            format_f32(q[1]),
            format_f32(q[2]),
            format_f32(q[3])
        ),
        FormulaValue::EntityRef(eid) => format!("entity({eid})"),
        FormulaValue::ComponentRef(cid) => format!("comp({cid})"),
    }
}

fn format_field_ref(field_id: u32, channel: FormulaFieldChannel) -> String {
    let base = match field_name_from_id(field_id) {
        Some(name) => name.to_owned(),
        None => format!("field({field_id})"),
    };
    match format_channel_suffix(channel) {
        Some(ch) => format!("{base}.{ch}"),
        None => base,
    }
}

fn format_dataflow_expr(node: &FormulaGraphNode, names: &BTreeMap<ComponentId, String>) -> String {
    let a = || name_of(names, node.in_a);
    let b = || name_of(names, node.in_b);
    let c = || name_of(names, node.in_c);
    match node.op {
        FormulaOp::Const => format_value(node.const_value),
        FormulaOp::Add => format!("{} + {}", a(), b()),
        FormulaOp::Sub => format!("{} - {}", a(), b()),
        FormulaOp::Mul => format!("{} * {}", a(), b()),
        FormulaOp::Div => format!("{} / {}", a(), b()),
        FormulaOp::Neg => format!("-{}", a()),
        FormulaOp::Lerp => format!("lerp({}, {}, {})", a(), b(), c()),
        FormulaOp::Clamp => format!("clamp({}, {}, {})", a(), b(), c()),
        FormulaOp::Select => format!("select({}, {}, {})", a(), b(), c()),
        FormulaOp::Eq => format!("{} == {}", a(), b()),
        FormulaOp::Ne => format!("{} != {}", a(), b()),
        FormulaOp::Lt => format!("{} < {}", a(), b()),
        FormulaOp::Le => format!("{} <= {}", a(), b()),
        FormulaOp::Gt => format!("{} > {}", a(), b()),
        FormulaOp::Ge => format!("{} >= {}", a(), b()),
        FormulaOp::And => format!("{} && {}", a(), b()),
        FormulaOp::Or => format!("{} || {}", a(), b()),
        FormulaOp::Not => format!("!{}", a()),
        FormulaOp::MakeVec3 => format!("vec3({}, {}, {})", a(), b(), c()),
        FormulaOp::MakeQuat => {
            if node.in_c == 0 {
                format!("quat({}, {})", a(), b())
            } else {
                format!("quat({}, {}, {})", a(), b(), c())
            }
        }
        FormulaOp::ExtractChannel => {
            let ch = format_channel_suffix(node.field_channel).unwrap_or("x");
            format!("{}.{ch}", a())
        }
        FormulaOp::Sin => format!("sin({})", a()),
        FormulaOp::Cos => format!("cos({})", a()),
        FormulaOp::Abs => format!("abs({})", a()),
        FormulaOp::Min => format!("min({}, {})", a(), b()),
        FormulaOp::Max => format!("max({}, {})", a(), b()),
        FormulaOp::Pow => format!("pow({}, {})", a(), b()),
        FormulaOp::Sqrt => format!("sqrt({})", a()),
        FormulaOp::Mod => format!("mod({}, {})", a(), b()),
        FormulaOp::Floor => format!("floor({})", a()),
        FormulaOp::Ceil => format!("ceil({})", a()),
        FormulaOp::Smoothstep => format!("smoothstep({}, {}, {})", a(), b(), c()),
        FormulaOp::Dot => format!("dot({}, {})", a(), b()),
        FormulaOp::Cross => format!("cross({}, {})", a(), b()),
        FormulaOp::Length => format!("length({})", a()),
        FormulaOp::Normalize => format!("normalize({})", a()),
        FormulaOp::Distance => format!("distance({}, {})", a(), b()),
        FormulaOp::ElapsedTime => "elapsed_time()".to_owned(),
        FormulaOp::DeltaTime => "delta_time()".to_owned(),
        _ => format_value(node.const_value),
    }
}

fn format_trigger_header(node: &FormulaGraphNode, names: &BTreeMap<ComponentId, String>) -> String {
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
        FormulaOp::OnPulse => match node.const_value {
            FormulaValue::I32(v) if v != 0 => format!("pulse({})", v as u32),
            _ => "pulse()".to_owned(),
        },
        _ => "pulse()".to_owned(),
    }
}

fn write_impulse_stmt(
    out: &mut String,
    sink: &FormulaGraphNode,
    names: &BTreeMap<ComponentId, String>,
) {
    match sink.op {
        FormulaOp::SetVar => {
            let var_name = name_of(names, sink.target_component);
            let val_name = name_of(names, sink.in_a);
            let _ = writeln!(out, "    {var_name} = {val_name};");
        }
        FormulaOp::SetField => {
            let field_str = format_field_ref(sink.target_field_id, sink.field_channel);
            let val_name = name_of(names, sink.in_a);
            let _ = writeln!(
                out,
                "    set comp({}).{field_str} = {val_name};",
                sink.target_component
            );
        }
        FormulaOp::SetNodeActive => {
            let val_name = name_of(names, sink.in_a);
            let _ = writeln!(
                out,
                "    set entity({}).NODE_ACTIVE = {val_name};",
                sink.target_entity
            );
        }
        _ => {}
    }
}
