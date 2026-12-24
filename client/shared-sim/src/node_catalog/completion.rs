//! Static `NodeCatalog`-driven DSL completion candidates, port signature formatting,
//! and starter templates (s-1062).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`, zero external crates).
//! - Deterministic ASCII case-insensitive prefix/alias ranking over [`NodeCatalogEntry`] slices
//!   for both [`NodeDomain::Formula`] and [`NodeDomain::Shader`].
//! - Formats port signatures directly from [`NodeCatalogEntry::inputs`] / `outputs` SSoT so
//!   3D node cards, Node Browser, and Code Editor completion never drift.
//! - Provides static starter templates whose Formula DSL bodies parse and typecheck cleanly
//!   with zero errors.
//!
//! Non-guarantees:
//! - Cloud / LLM code generation or fuzzy edit-distance completion.

#![forbid(unsafe_code)]

use crate::dual_ast::FormulaOp;
use crate::shader_ast::{builtin_liltoon_dsl, builtin_pbs_dsl, ShaderOp};

use super::entry::{NodeCatalogEntry, NodeDomain, NodePayloadSpec, NodePortLane, NodePortType};
use super::query::catalog_entries;

/// One ranked completion candidate derived from [`NodeCatalogEntry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeCompletionCandidate {
    /// Stable catalog entry key (e.g. `"formula.math.sin"`).
    pub entry_key: &'static str,
    /// Canonical DSL symbol shown as the primary completion label (e.g. `"sin"`).
    pub label: &'static str,
    /// Human-readable catalog display name (e.g. `"Sin"`).
    pub display_name: &'static str,
    /// Formatted signature with port names and types (e.g. `"sin(x: F32) -> F32"`).
    pub signature: String,
    /// Snippet inserted when the candidate is confirmed (e.g. `"sin(x)"`).
    pub insert_text: String,
    /// One-line description from the catalog entry.
    pub summary: &'static str,
}

/// Static starter template offered by the code editor for quick authoring (s-1062).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DslTemplate {
    /// Globally unique stable template key (e.g. `"formula.template.toggle"`).
    pub key: &'static str,
    /// Target graph domain.
    pub domain: NodeDomain,
    /// Concise title displayed on template picker buttons.
    pub title: &'static str,
    /// Short description of what the template demonstrates.
    pub summary: &'static str,
    /// Complete valid DSL source text inserted into the editor.
    pub body: &'static str,
}

/// Built-in Formula DSL starter templates (every body is verified against `parse_formula_dsl`).
pub static FORMULA_DSL_TEMPLATES: &[DslTemplate] = &[
    DslTemplate {
        key: "formula.template.toggle",
        domain: NodeDomain::Formula,
        title: "Toggle Circuit",
        summary: "Toggle a Bool state variable on button press and drive NODE_ACTIVE",
        body: "var active: bool = false;\non button(comp(1)) {\n    active = !active;\n    set entity(1).NODE_ACTIVE = active;\n}\n",
    },
    DslTemplate {
        key: "formula.template.time_anim",
        domain: NodeDomain::Formula,
        title: "Time Animation",
        summary: "Animate vertical motion from elapsed_time() with sin() and observe via display()",
        body: "let t: f32 = elapsed_time();\nlet wave: f32 = sin(t);\nlet offset_y: f32 = wave * 0.25;\ndrive entity(1).transform_delta(y: offset_y);\ndisplay(offset_y);\n",
    },
    DslTemplate {
        key: "formula.template.delayed_action",
        domain: NodeDomain::Formula,
        title: "Delayed Action",
        summary: "Branch on button press with if/else, delay(1.0), and sequence",
        body: "var armed: bool = true;\non button(comp(1)) {\n    if (armed) {\n        delay(1.0) {\n            sequence {\n                armed = false;\n                set entity(1).NODE_ACTIVE = false;\n            }\n        }\n    } else {\n        armed = true;\n    }\n}\n",
    },
];

/// Built-in Shader DSL starter templates (every body is verified against `parse_shader_dsl` · s-1063).
pub static SHADER_DSL_TEMPLATES: &[DslTemplate] = &[
    DslTemplate {
        key: "shader.template.liltoon",
        domain: NodeDomain::Shader,
        title: "lilToon",
        summary: "Standard lilToon core shading (ToonRamp + RimLight + MatCap)",
        body: builtin_liltoon_dsl(),
    },
    DslTemplate {
        key: "shader.template.pbs",
        domain: NodeDomain::Shader,
        title: "PBS",
        summary: "Standard Metallic/Roughness PBR lighting shader",
        body: builtin_pbs_dsl(),
    },
];

/// Return all static starter templates registered for `domain`.
#[inline]
#[must_use]
pub const fn dsl_templates(domain: NodeDomain) -> &'static [DslTemplate] {
    match domain {
        NodeDomain::Formula => FORMULA_DSL_TEMPLATES,
        NodeDomain::Shader => SHADER_DSL_TEMPLATES,
    }
}

/// Look up a starter template across all domains by its unique stable `key`.
#[must_use]
pub fn lookup_dsl_template(key: &str) -> Option<&'static DslTemplate> {
    if key.is_empty() {
        return None;
    }
    FORMULA_DSL_TEMPLATES
        .iter()
        .chain(SHADER_DSL_TEMPLATES.iter())
        .find(|tpl| tpl.key == key)
}

/// Format a human-readable port signature string from a [`NodeCatalogEntry`].
#[must_use]
pub fn format_node_signature(entry: &NodeCatalogEntry) -> String {
    let Some(sym) = entry.dsl_symbol else {
        return format_generic_signature(entry.display_name, entry);
    };
    if let NodePayloadSpec::Formula { op, .. } = entry.payload {
        match op {
            FormulaOp::If => return "if(cond: Bool) { ... } else { ... }".to_owned(),
            FormulaOp::Delay => return "delay(sec: F32) { ... }".to_owned(),
            FormulaOp::Sequence => return "sequence { ... }".to_owned(),
            FormulaOp::Display => return "display(value: Any);".to_owned(),
            FormulaOp::StateVar => return "var name: F32 = 0.0;".to_owned(),
            FormulaOp::ReadComponentField => return "bind name = comp(1).FIELD;".to_owned(),
            FormulaOp::DriveField => return "drive comp(1).FIELD = value;".to_owned(),
            FormulaOp::SetField => return "set comp(1).FIELD = value;".to_owned(),
            FormulaOp::SetNodeActive => return "set entity(1).NODE_ACTIVE = active;".to_owned(),
            FormulaOp::OnButtonPress => return "on button(comp(1)) { ... }".to_owned(),
            FormulaOp::OnTimer => return "on timer(sec: F32) { ... }".to_owned(),
            FormulaOp::OnGrabStart => return "on grab_start(entity(1)) { ... }".to_owned(),
            FormulaOp::OnGrabEnd => return "on grab_end(entity(1)) { ... }".to_owned(),
            FormulaOp::OnPulse => return "on pulse() { ... }".to_owned(),
            FormulaOp::OnContactEnter => return "on contact_enter(entity(1)) { ... }".to_owned(),
            FormulaOp::OnContactExit => return "on contact_exit(entity(1)) { ... }".to_owned(),
            FormulaOp::OnGazeEnter => return "on gaze_enter(entity(1)) { ... }".to_owned(),
            FormulaOp::OnGazeExit => return "on gaze_exit(entity(1)) { ... }".to_owned(),
            _ => {}
        }
    }
    if let NodePayloadSpec::Shader { op, .. } = entry.payload {
        match op {
            ShaderOp::ParamFloat => {
                return "param name: float = 0.0 range(0.0, 1.0);".to_owned();
            }
            ShaderOp::ParamTexture => return "tex name;".to_owned(),
            ShaderOp::SurfaceOut => return "surface { albedo: col, }".to_owned(),
            _ => {}
        }
    }
    format_generic_signature(sym, entry)
}

/// Build the completion insertion snippet (symbol + argument placeholders) for `entry`.
#[must_use]
pub fn format_node_insert_text(entry: &NodeCatalogEntry) -> String {
    let Some(sym) = entry.dsl_symbol else {
        return entry.display_name.to_owned();
    };
    if let NodePayloadSpec::Formula { op, .. } = entry.payload {
        match op {
            FormulaOp::If => return "if (cond) {\n    \n}".to_owned(),
            FormulaOp::Delay => return "delay(1.0) {\n    \n}".to_owned(),
            FormulaOp::Sequence => return "sequence {\n    \n}".to_owned(),
            FormulaOp::Display => return "display(value);".to_owned(),
            FormulaOp::StateVar => return "var name: f32 = 0.0;".to_owned(),
            FormulaOp::ReadComponentField => return "bind name = comp(1).FIELD;".to_owned(),
            FormulaOp::DriveField => return "drive comp(1).FIELD = value;".to_owned(),
            FormulaOp::SetField => return "set comp(1).FIELD = value;".to_owned(),
            FormulaOp::SetNodeActive => return "NODE_ACTIVE".to_owned(),
            FormulaOp::DriveTransformDelta => {
                return "transform_delta(y: 0.0, yaw: 0.0)".to_owned();
            }
            FormulaOp::OnButtonPress => return "button(comp(1)) {\n    \n}".to_owned(),
            FormulaOp::OnTimer => return "timer(1.0) {\n    \n}".to_owned(),
            FormulaOp::OnGrabStart => return "grab_start(entity(1)) {\n    \n}".to_owned(),
            FormulaOp::OnGrabEnd => return "grab_end(entity(1)) {\n    \n}".to_owned(),
            FormulaOp::OnPulse => return "pulse() {\n    \n}".to_owned(),
            FormulaOp::OnContactEnter => return "contact_enter(entity(1)) {\n    \n}".to_owned(),
            FormulaOp::OnContactExit => return "contact_exit(entity(1)) {\n    \n}".to_owned(),
            FormulaOp::OnGazeEnter => return "gaze_enter(entity(1)) {\n    \n}".to_owned(),
            FormulaOp::OnGazeExit => return "gaze_exit(entity(1)) {\n    \n}".to_owned(),
            _ => {}
        }
    }
    if let NodePayloadSpec::Shader { op, .. } = entry.payload {
        match op {
            ShaderOp::ParamFloat => {
                return "param name: float = 0.0 range(0.0, 1.0);".to_owned();
            }
            ShaderOp::ParamTexture => return "tex main_tex;".to_owned(),
            ShaderOp::SurfaceOut => return "surface {\n    albedo: col,\n}".to_owned(),
            _ => {}
        }
    }
    let args: Vec<&str> = entry
        .inputs
        .iter()
        .filter(|p| p.lane == NodePortLane::Dataflow)
        .map(|p| p.name)
        .collect();
    format!("{sym}({})", args.join(", "))
}

/// Query deterministic prefix-matched DSL completion candidates from `entries`.
///
/// Only entries whose `dsl_symbol` is an ASCII identifier (excluding symbolic operators like `+`)
/// are returned. Results are ranked by match quality (exact symbol > symbol prefix > display_name
/// prefix > alias prefix) with `(label, entry_key)` ascending tie-breaking, truncated to `max_results`.
#[must_use]
pub fn complete_dsl_symbols_from(
    entries: &'static [NodeCatalogEntry],
    prefix: &str,
    max_results: usize,
) -> Vec<NodeCompletionCandidate> {
    if max_results == 0 {
        return Vec::new();
    }
    let trimmed = prefix.trim();
    let needle = trimmed.as_bytes();
    let mut ranked: Vec<(u8, &'static str, &'static NodeCatalogEntry)> = Vec::new();

    for entry in entries {
        let Some(sym) = entry.dsl_symbol else {
            continue;
        };
        if !is_completable_identifier(sym) {
            continue;
        }
        let rank = if needle.is_empty() {
            0
        } else {
            let Some(r) = prefix_rank(sym, entry, needle) else {
                continue;
            };
            r
        };
        ranked.push((rank, sym, entry));
    }

    ranked.sort_unstable_by(|(ra, sa, ea), (rb, sb, eb)| {
        ra.cmp(rb)
            .then_with(|| sa.cmp(sb))
            .then_with(|| ea.key.cmp(eb.key))
    });
    ranked.truncate(max_results);

    ranked
        .into_iter()
        .map(|(_, label, entry)| NodeCompletionCandidate {
            entry_key: entry.key,
            label,
            display_name: entry.display_name,
            signature: format_node_signature(entry),
            insert_text: format_node_insert_text(entry),
            summary: entry.summary,
        })
        .collect()
}

/// Query deterministic prefix-matched DSL completion candidates for `domain`.
#[inline]
#[must_use]
pub fn complete_dsl_symbols(
    domain: NodeDomain,
    prefix: &str,
    max_results: usize,
) -> Vec<NodeCompletionCandidate> {
    complete_dsl_symbols_from(catalog_entries(domain), prefix, max_results)
}

fn is_completable_identifier(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn prefix_rank(sym: &str, entry: &NodeCatalogEntry, needle: &[u8]) -> Option<u8> {
    let sb = sym.as_bytes();
    if sb.len() == needle.len() && sb.eq_ignore_ascii_case(needle) {
        return Some(0);
    }
    if sb.len() > needle.len() && sb[..needle.len()].eq_ignore_ascii_case(needle) {
        return Some(1);
    }
    let db = entry.display_name.as_bytes();
    if db.len() >= needle.len() && db[..needle.len()].eq_ignore_ascii_case(needle) {
        return Some(2);
    }
    for &alias in entry.aliases {
        let ab = alias.as_bytes();
        if ab.len() >= needle.len() && ab[..needle.len()].eq_ignore_ascii_case(needle) {
            return Some(3);
        }
    }
    None
}

fn format_generic_signature(head: &str, entry: &NodeCatalogEntry) -> String {
    let params: Vec<String> = entry
        .inputs
        .iter()
        .filter(|p| p.lane == NodePortLane::Dataflow)
        .map(|p| format!("{}: {}", p.name, format_port_type(p.value_type)))
        .collect();
    let ret = entry
        .outputs
        .iter()
        .find(|p| p.lane == NodePortLane::Dataflow)
        .map(|p| format_port_type(p.value_type));
    match ret {
        Some(ty) => format!("{head}({}) -> {ty}", params.join(", ")),
        None => format!("{head}({})", params.join(", ")),
    }
}

fn format_port_type(ty: NodePortType) -> &'static str {
    match ty {
        NodePortType::Formula(ft) => ft.as_str(),
        NodePortType::Shader(st) => st.as_str(),
        NodePortType::AnyData => "Any",
        NodePortType::Impulse => "Impulse",
    }
}
