//! Canonical Dual-AST text DSL serialization (`to_dsl_text`) and parsing (`parse_dsl_text`).

use std::fmt::Write as _;

use super::graph::LogicGraph;
use super::nodes::{
    DslParseError, LogicCompareOp, LogicGraphNode, LogicNodeKind, LogicTargetOp,
    MAX_DSL_TEXT_BYTES, MAX_LOGIC_NODES_PER_TICK,
};
use crate::scene_store::{ComponentId, LOGIC_SCALAR_MAX, LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX};

impl LogicGraph {
    /// Serialize this graph into canonical deterministic Dual-AST text DSL.
    pub fn to_dsl_text(&self) -> String {
        let mut out = String::with_capacity(self.nodes.len() * 96);
        for n in &self.nodes {
            let _ = writeln!(
                out,
                "(node {} owner={} enabled={} kind={} src_e={} src_c={} dst_e={} dst_c={} op={} cmp={} a={:.4} b={:.4} pulse={})",
                n.component_id,
                n.owner_entity_id,
                u8::from(n.enabled),
                n.kind.as_str(),
                n.source_entity,
                n.source_component,
                n.target_entity,
                n.target_component,
                n.target_op.as_str(),
                n.compare_op.as_str(),
                n.value_a,
                n.value_b,
                n.pulse,
            );
        }
        out
    }
}

/// Parse canonical Dual-AST text DSL produced by [`LogicGraph::to_dsl_text`] back into nodes.
pub fn parse_dsl_text(text: &str) -> Result<Vec<LogicGraphNode>, DslParseError> {
    if text.len() > MAX_DSL_TEXT_BYTES {
        return Err(DslParseError::InputTooLarge);
    }
    let mut nodes = Vec::new();
    let mut seen_ids = std::collections::BTreeSet::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if nodes.len() >= MAX_LOGIC_NODES_PER_TICK {
            return Err(DslParseError::TooManyNodes);
        }
        let inner = trimmed
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .ok_or(DslParseError::MalformedLine(line_no))?;
        let mut parts = inner.split_whitespace();
        if parts.next() != Some("node") {
            return Err(DslParseError::MalformedLine(line_no));
        }
        let component_id: ComponentId = parts
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|&id| id != 0)
            .ok_or(DslParseError::InvalidField(line_no, "component_id"))?;
        if !seen_ids.insert(component_id) {
            return Err(DslParseError::DuplicateComponentId(line_no, component_id));
        }

        let mut node = LogicGraphNode {
            component_id,
            owner_entity_id: 0,
            enabled: true,
            kind: LogicNodeKind::Switch,
            source_entity: 0,
            source_component: 0,
            target_entity: 0,
            target_component: 0,
            target_op: LogicTargetOp::ToggleLight,
            compare_op: LogicCompareOp::Truthy,
            value_a: 0.0,
            value_b: 1.0,
            pulse: 0,
            source_button_pulse: None,
            source_ui_value: None,
        };
        for tok in parts {
            let (k, v) = tok
                .split_once('=')
                .ok_or(DslParseError::MalformedLine(line_no))?;
            match k {
                "owner" => {
                    node.owner_entity_id = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "owner"))?;
                }
                "enabled" => {
                    node.enabled = match v {
                        "1" | "true" => true,
                        "0" | "false" => false,
                        _ => return Err(DslParseError::InvalidField(line_no, "enabled")),
                    };
                }
                "kind" => {
                    node.kind = LogicNodeKind::parse_str(v)
                        .ok_or(DslParseError::InvalidField(line_no, "kind"))?;
                }
                "src_e" => {
                    node.source_entity = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "src_e"))?;
                }
                "src_c" => {
                    node.source_component = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "src_c"))?;
                }
                "dst_e" => {
                    node.target_entity = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "dst_e"))?;
                }
                "dst_c" => {
                    node.target_component = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "dst_c"))?;
                }
                "op" => {
                    node.target_op = LogicTargetOp::parse_str(v)
                        .ok_or(DslParseError::InvalidField(line_no, "op"))?;
                }
                "cmp" => {
                    node.compare_op = LogicCompareOp::parse_str(v)
                        .ok_or(DslParseError::InvalidField(line_no, "cmp"))?;
                }
                "a" => {
                    let f: f32 = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "a"))?;
                    if !f.is_finite() || !(LOGIC_SCALAR_MIN..=LOGIC_SCALAR_MAX).contains(&f) {
                        return Err(DslParseError::InvalidField(line_no, "a"));
                    }
                    node.value_a = f;
                }
                "b" => {
                    let f: f32 = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "b"))?;
                    if !f.is_finite() || !(LOGIC_SCALAR_MIN..=LOGIC_VALUE_B_MAX).contains(&f) {
                        return Err(DslParseError::InvalidField(line_no, "b"));
                    }
                    node.value_b = f;
                }
                "pulse" => {
                    node.pulse = v
                        .parse()
                        .map_err(|_| DslParseError::InvalidField(line_no, "pulse"))?;
                }
                _ => return Err(DslParseError::InvalidField(line_no, "unknown_key")),
            }
        }
        nodes.push(node);
    }
    Ok(nodes)
}
