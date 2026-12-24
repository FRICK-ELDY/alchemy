//! Unit tests for `node_catalog` 1:1 coverage, unique keys, hierarchy traversal, and search (s-1056).

use std::collections::BTreeSet;

use crate::dual_ast::{
    op_data_input_count, op_has_data_out, op_has_impulse_in, op_has_impulse_out, FormulaOp,
};
use crate::shader_ast::{
    op_has_shader_data_out, op_shader_input_count, parse_shader_dsl, ShaderOp,
};

use super::*;

#[test]
fn formula_catalog_covers_every_formula_op_1_to_1_with_matching_ports() {
    assert_eq!(FORMULA_NODE_CATALOG.len(), FormulaOp::LABELS.len());

    let mut seen_keys: BTreeSet<&str> = BTreeSet::new();
    let mut seen_ops: BTreeSet<u32> = BTreeSet::new();

    for raw in 0..FormulaOp::LABELS.len() as u32 {
        let Some(op) = FormulaOp::from_u32(raw) else {
            panic!("FormulaOp::from_u32({raw}) must return Some");
        };
        let entry = formula_catalog_entry(op);
        assert_eq!(entry.domain, NodeDomain::Formula);
        assert!(!entry.key.is_empty(), "key must not be empty for {op:?}");
        assert!(
            seen_keys.insert(entry.key),
            "duplicate catalog key detected: {}",
            entry.key
        );
        assert!(
            seen_ops.insert(raw),
            "duplicate FormulaOp discriminant detected: {raw}"
        );
        assert_eq!(
            entry.display_name,
            op.as_str(),
            "display_name must match FormulaOp::as_str for {op:?}"
        );
        assert!(
            !entry.category_path.is_empty()
                && entry.category_path.iter().all(|seg| !seg.is_empty()),
            "category_path must be non-empty without empty segments for {op:?}"
        );
        assert!(
            !entry.summary.is_empty(),
            "summary must not be empty for {op:?}"
        );

        assert_eq!(
            entry.data_input_count(),
            usize::from(op_data_input_count(op)),
            "data_input_count mismatch for {op:?}"
        );
        assert_eq!(
            entry.has_data_output(),
            op_has_data_out(op),
            "has_data_output mismatch for {op:?}"
        );
        assert_eq!(
            entry.has_impulse_input(),
            op_has_impulse_in(op),
            "has_impulse_input mismatch for {op:?}"
        );
        assert_eq!(
            entry.has_impulse_output(),
            op_has_impulse_out(op),
            "has_impulse_output mismatch for {op:?}"
        );
        assert_eq!(lookup_node_entry(entry.key), Some(entry));
    }

    assert_eq!(seen_ops.len(), FormulaOp::LABELS.len());
    assert_eq!(lookup_node_entry(""), None);
    assert_eq!(lookup_node_entry("formula.does.not.exist"), None);
}

#[test]
fn category_hierarchy_traversal_is_deterministic_and_fail_closed() {
    let root = node_category_children(NodeDomain::Formula, &[]);
    assert_eq!(
        root.subcategories,
        vec!["Actions", "Debug", "Flow", "Input", "Logic", "Math"]
    );
    assert!(root.entries.is_empty());

    let math = node_category_children(NodeDomain::Formula, &["Math"]);
    assert_eq!(
        math.subcategories,
        vec!["Arithmetic", "Functions", "Trig", "Vector"]
    );
    assert!(math.entries.is_empty());

    let trig = node_category_children(NodeDomain::Formula, &["Math", "Trig"]);
    assert!(trig.subcategories.is_empty());
    let trig_names: Vec<&str> = trig.entries.iter().map(|e| e.display_name).collect();
    assert_eq!(trig_names, vec!["Cos", "Sin"]);

    let time = node_category_children(NodeDomain::Formula, &["Input", "Time"]);
    let time_names: Vec<&str> = time.entries.iter().map(|e| e.display_name).collect();
    assert_eq!(time_names, vec!["DeltaTime", "ElapsedTime"]);

    let impulse = node_category_children(NodeDomain::Formula, &["Flow", "Impulse"]);
    assert_eq!(impulse.entries.len(), 5);

    let flow_ctrl = node_category_children(NodeDomain::Formula, &["Flow", "Control"]);
    let flow_ctrl_names: Vec<&str> = flow_ctrl.entries.iter().map(|e| e.display_name).collect();
    assert_eq!(flow_ctrl_names, vec!["Delay", "If", "Sequence"]);

    let debug_disp = node_category_children(NodeDomain::Formula, &["Debug", "Display"]);
    let debug_disp_names: Vec<&str> = debug_disp.entries.iter().map(|e| e.display_name).collect();
    assert_eq!(debug_disp_names, vec!["Display"]);

    // Fail-closed on empty segments or unknown paths.
    assert!(node_category_children(NodeDomain::Formula, &[""]).is_empty());
    assert!(node_category_children(NodeDomain::Formula, &["Math", ""]).is_empty());
    assert!(node_category_children(NodeDomain::Formula, &["Unknown"]).is_empty());

    // Shader domain exposes deterministic top-level categories (s-1063).
    assert_eq!(
        catalog_entries(NodeDomain::Shader).len(),
        ShaderOp::LABELS.len()
    );
    let shader_root = node_category_children(NodeDomain::Shader, &[]);
    assert_eq!(
        shader_root.subcategories,
        vec![
            "Input",
            "Lighting",
            "Math",
            "Output",
            "Parameters",
            "Texture"
        ]
    );
    assert!(shader_root.entries.is_empty());
}

#[test]
fn search_matches_names_aliases_dsl_and_categories_deterministically() {
    let all = search_node_catalog(NodeDomain::Formula, "   ");
    assert_eq!(all.len(), FORMULA_NODE_CATALOG.len());

    // Exact match ranks first regardless of case.
    let sin_hits = search_node_catalog(NodeDomain::Formula, "SIN");
    assert!(!sin_hits.is_empty());
    assert_eq!(sin_hits[0].key, "formula.math.sin");

    // Alias match ("sine" -> Sin, "dt" -> DeltaTime).
    let alias_hits = search_node_catalog(NodeDomain::Formula, "sine");
    assert_eq!(alias_hits.first().map(|e| e.key), Some("formula.math.sin"));

    let dt_hits = search_node_catalog(NodeDomain::Formula, "dt");
    assert_eq!(
        dt_hits.first().map(|e| e.key),
        Some("formula.time.delta_time")
    );

    // Category match ("Trig" -> Cos, Sin).
    let trig_hits = search_node_catalog(NodeDomain::Formula, "trig");
    let trig_keys: BTreeSet<&str> = trig_hits.iter().map(|e| e.key).collect();
    assert!(trig_keys.contains("formula.math.sin"));
    assert!(trig_keys.contains("formula.math.cos"));

    // DSL symbol match ("elapsed_time").
    let elapsed_hits = search_node_catalog(NodeDomain::Formula, "elapsed_time");
    assert_eq!(
        elapsed_hits.first().map(|e| e.key),
        Some("formula.time.elapsed_time")
    );

    // Domain-isolated search: Formula vs Shader never leak across domains (s-1063).
    let shader_sin = search_node_catalog(NodeDomain::Shader, "sin");
    assert_eq!(shader_sin.first().map(|e| e.key), Some("shader.math.sin"));
    assert!(shader_sin.iter().all(|e| e.domain == NodeDomain::Shader));
    assert!(search_node_catalog(NodeDomain::Formula, "toon_ramp").is_empty());
    assert_eq!(
        search_node_catalog(NodeDomain::Shader, "toon_ramp")
            .first()
            .map(|e| e.key),
        Some("shader.lighting.toon_ramp")
    );
    assert!(search_node_catalog(NodeDomain::Shader, "elapsed_time").is_empty());
}

#[test]
fn shader_catalog_covers_every_shader_op_1_to_1_with_matching_ports() {
    assert_eq!(SHADER_NODE_CATALOG.len(), ShaderOp::LABELS.len());

    let mut seen_keys: BTreeSet<&str> = FORMULA_NODE_CATALOG.iter().map(|e| e.key).collect();
    let mut seen_ops: BTreeSet<u32> = BTreeSet::new();

    for raw in 0..ShaderOp::LABELS.len() as u32 {
        let Some(op) = ShaderOp::from_u32(raw) else {
            panic!("ShaderOp::from_u32({raw}) must return Some");
        };
        let entry = shader_catalog_entry(op);
        assert_eq!(entry.domain, NodeDomain::Shader);
        assert!(!entry.key.is_empty(), "key must not be empty for {op:?}");
        assert!(
            seen_keys.insert(entry.key),
            "duplicate catalog key across domains: {}",
            entry.key
        );
        assert!(
            seen_ops.insert(raw),
            "duplicate ShaderOp discriminant detected: {raw}"
        );
        assert_eq!(
            entry.display_name,
            op.as_str(),
            "display_name must match ShaderOp::as_str for {op:?}"
        );
        assert!(
            !entry.category_path.is_empty()
                && entry.category_path.iter().all(|seg| !seg.is_empty()),
            "category_path must be non-empty without empty segments for {op:?}"
        );
        assert!(
            !entry.summary.is_empty(),
            "summary must not be empty for {op:?}"
        );
        assert_eq!(
            entry.data_input_count(),
            usize::from(op_shader_input_count(op)),
            "data_input_count mismatch for {op:?}"
        );
        assert_eq!(
            entry.has_data_output(),
            op_has_shader_data_out(op),
            "has_data_output mismatch for {op:?}"
        );
        assert!(!entry.has_impulse_input());
        assert!(!entry.has_impulse_output());
        assert_eq!(lookup_node_entry(entry.key), Some(entry));
    }

    assert_eq!(seen_ops.len(), ShaderOp::LABELS.len());
}

#[test]
fn shader_completion_and_starter_templates_are_isolated_and_valid() {
    let toon = complete_dsl_symbols(NodeDomain::Shader, "toon", 6);
    assert_eq!(toon.first().map(|c| c.label), Some("toon_ramp"));
    assert!(toon[0].signature.contains("Color"));
    assert_eq!(toon[0].insert_text, "toon_ramp(base, shadow, border, blur)");

    let sample = complete_dsl_symbols(NodeDomain::Shader, "sample", 6);
    assert_eq!(sample.first().map(|c| c.label), Some("sample_tex2d"));
    assert!(sample[0].signature.contains("Texture2D"));

    let formula_toon = complete_dsl_symbols(NodeDomain::Formula, "toon", 6);
    assert!(formula_toon.is_empty());

    let shader_templates = dsl_templates(NodeDomain::Shader);
    assert_eq!(shader_templates.len(), 2);
    for tpl in shader_templates {
        assert_eq!(tpl.domain, NodeDomain::Shader);
        assert_eq!(lookup_dsl_template(tpl.key), Some(tpl));
        assert!(
            parse_shader_dsl(tpl.body).is_ok(),
            "Shader starter template {} must parse cleanly",
            tpl.key
        );
    }
}

#[test]
fn node_domain_discriminants_fail_closed() {
    assert_eq!(NodeDomain::from_u32(0), Some(NodeDomain::Formula));
    assert_eq!(NodeDomain::from_u32(1), Some(NodeDomain::Shader));
    assert_eq!(NodeDomain::from_u32(2), None);
    assert_eq!(NodeDomain::from_u32(u32::MAX), None);
    assert_eq!(NodeDomain::Formula.as_str(), "Formula");
    assert_eq!(NodeDomain::Shader.as_str(), "Shader");
}
