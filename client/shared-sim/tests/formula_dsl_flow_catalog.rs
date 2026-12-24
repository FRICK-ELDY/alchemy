//! Integration tests for s-1062: Formula DSL Flow/Display roundtrip, Diff Apply,
//! fail-closed structured diagnostics, and `NodeCatalog` completion/signature/templates.

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{edit_field_id, EditOp, EditSpawnPrefab, MAX_EDIT_BATCH_OPS};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, complete_dsl_symbols, dsl_templates, extract_formula_root_graph,
    format_formula_dsl, format_formula_root_dsl, format_node_insert_text, format_node_signature,
    formula_catalog_entry, lookup_dsl_template, lookup_field_spec, parse_formula_dsl,
    plan_formula_text_diff, remap_subtree_with_fixed_map, subtree_prefab_from_edit_spawn_prefab,
    ComponentId, ComponentKind, CrdtOp, EntityId, ExternalRefPolicy, FormulaDiffError,
    FormulaDslErrorKind, FormulaOp, FormulaValue, NodeDomain, OpTimestamp, PropValue, SceneStore,
    FORMULA_DSL_TEMPLATES, FORMULA_ROOT_SCHEMA_VERSION_V1, MAX_FORMULA_DSL_BLOCK_DEPTH,
    TRASH_ENTITY_ID,
};

type SpawnIdMap = (Vec<(EntityId, EntityId)>, Vec<(ComponentId, ComponentId)>);

struct FlowTestApplier {
    store: SceneStore,
    lamport: u64,
    next_eid: EntityId,
    next_cid: ComponentId,
}

impl FlowTestApplier {
    fn new() -> Self {
        Self {
            store: SceneStore::default(),
            lamport: 1,
            next_eid: 100,
            next_cid: 1000,
        }
    }

    fn next_ts(&mut self) -> OpTimestamp {
        self.lamport += 1;
        OpTimestamp::new(self.lamport, 1)
    }

    fn spawn_formula_root(&mut self) -> EntityId {
        let root_eid = self.next_eid;
        self.next_eid += 1;
        let root_cid = self.next_cid;
        self.next_cid += 1;
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::SpawnNode {
            ts,
            node: root_eid,
            parent: None,
        });
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::AttachComponent {
            ts,
            component_id: root_cid,
            owner: root_eid,
            kind: ComponentKind::FormulaRoot,
        });
        let ts = self.next_ts();
        self.store.apply_sparse(CrdtOp::SetComponentProperty {
            ts,
            component_id: root_cid,
            prop_key: edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
            value: PropValue::U32(FORMULA_ROOT_SCHEMA_VERSION_V1),
        });
        root_eid
    }

    fn apply_phase_a(&mut self, spawn: &EditSpawnPrefab) -> Result<SpawnIdMap, String> {
        let doc = subtree_prefab_from_edit_spawn_prefab(spawn)
            .ok_or_else(|| "subtree_prefab_from_edit_spawn_prefab failed".to_owned())?;
        let mut entity_map = Vec::with_capacity(doc.prefab.nodes.len());
        for node in &doc.prefab.nodes {
            let new_eid = self.next_eid;
            self.next_eid += 1;
            entity_map.push((node.entity_id, new_eid));
        }
        let mut component_map = Vec::with_capacity(doc.prefab.components.len());
        for comp in &doc.prefab.components {
            let new_cid = self.next_cid;
            self.next_cid += 1;
            component_map.push((comp.component_id, new_cid));
        }
        let parent = (spawn.parent_entity_id != 0).then_some(spawn.parent_entity_id);
        let ts = self.next_ts();
        let plan = remap_subtree_with_fixed_map(
            &doc.prefab,
            Some(parent),
            &entity_map,
            &component_map,
            ExternalRefPolicy::Clear,
            ts,
        )
        .ok_or_else(|| "remap_subtree_with_fixed_map failed".to_owned())?;
        if !apply_duplicate_plan_sparse(&mut self.store, &plan) {
            return Err("apply_duplicate_plan_sparse failed".to_owned());
        }
        Ok((entity_map, component_map))
    }

    fn apply_phase_b(&mut self, ops: &[EditOp]) -> Result<(), String> {
        if ops.len() > MAX_EDIT_BATCH_OPS {
            return Err(format!("batch limit exceeded: {}", ops.len()));
        }
        for edit_op in ops {
            let Some(ref op) = edit_op.op else {
                return Err("empty EditOp".to_owned());
            };
            match op {
                Op::Reparent(r) => {
                    let ts = self.next_ts();
                    let new_parent =
                        (r.new_parent_entity_id != 0).then_some(r.new_parent_entity_id);
                    self.store.apply_sparse(CrdtOp::MoveNode {
                        ts,
                        node: r.child_entity_id,
                        new_parent,
                    });
                }
                Op::SetField(f) => {
                    let spec = lookup_field_spec(f.field_id)
                        .ok_or_else(|| format!("unknown field_id {}", f.field_id))?;
                    let prop = spec
                        .decode_and_validate(&f.value)
                        .ok_or_else(|| format!("decode failed for field_id {}", f.field_id))?;
                    let ts = self.next_ts();
                    if f.component_id > 0 {
                        self.store.apply_sparse(CrdtOp::SetComponentProperty {
                            ts,
                            component_id: f.component_id,
                            prop_key: f.field_id,
                            value: prop,
                        });
                    } else {
                        self.store.apply_sparse(CrdtOp::SetProperty {
                            ts,
                            node: f.entity_id,
                            prop_key: f.field_id,
                            value: prop,
                        });
                    }
                }
                Op::Despawn(d) => {
                    let ts = self.next_ts();
                    self.store.apply_sparse(CrdtOp::MoveNode {
                        ts,
                        node: d.entity_id,
                        new_parent: Some(TRASH_ENTITY_ID),
                    });
                }
                _ => return Err("unexpected EditOp variant".to_owned()),
            }
        }
        Ok(())
    }

    fn apply_text(&mut self, root_eid: EntityId, dsl: &str) -> Result<(), String> {
        let plan = plan_formula_text_diff(&self.store, root_eid, dsl)
            .map_err(|e| format!("plan_formula_text_diff failed: {e}"))?;
        let (e_remap, c_remap) = match &plan.phase_a_spawn {
            Some(spawn) => self.apply_phase_a(spawn)?,
            None => (Vec::new(), Vec::new()),
        };
        let ops = plan
            .resolve_phase_b_ops(&e_remap, &c_remap)
            .map_err(|e| format!("resolve_phase_b_ops failed: {e}"))?;
        self.apply_phase_b(&ops)
    }
}

#[test]
fn flow_and_display_dsl_roundtrips_and_applies_to_3d_nodes() -> Result<(), String> {
    let src = r#"
var armed: bool = true;
var step: i32 = 0;
let wait_sec: f32 = 0.75;
let wave: f32 = sin(elapsed_time());
display(wave);
on button(comp(10)) {
    if (armed) {
        delay(wait_sec) {
            sequence {
                armed = false;
                step = step + 1;
            }
        }
    } else {
        delay(1.5) {
            armed = true;
        }
    }
}
"#;

    let ast1 = parse_formula_dsl(src).map_err(|e| e.to_string())?;
    let formatted1 = format_formula_dsl(&ast1);
    let ast2 = parse_formula_dsl(&formatted1).map_err(|e| e.to_string())?;
    assert_eq!(ast1, ast2, "parse(format(ast)) must equal ast");
    let formatted2 = format_formula_dsl(&ast2);
    assert_eq!(
        formatted1, formatted2,
        "canonical formatting must be idempotent"
    );

    // Verify presence of If (slot 0 + slot 1 children), Delay (expr + const), Sequence, Display.
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::Display));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::If));
    assert!(ast1.nodes.iter().any(|n| n.op == FormulaOp::Sequence));
    assert_eq!(
        ast1.nodes
            .iter()
            .filter(|n| n.op == FormulaOp::Delay)
            .count(),
        2
    );
    assert!(
        ast1.nodes.iter().any(|n| n.impulse_in_slot == 1),
        "else / sequence slot-1 edges must carry impulse_in_slot == 1"
    );

    // Full AST Diff Apply -> SceneStore 3D child Slots -> extract -> re-format -> re-parse.
    let mut applier = FlowTestApplier::new();
    let root_eid = applier.spawn_formula_root();
    applier.apply_text(root_eid, &formatted1)?;

    let live_graph = extract_formula_root_graph(&applier.store, root_eid)
        .ok_or_else(|| "extract_formula_root_graph returned None".to_owned())?;
    assert_eq!(live_graph.nodes.len(), ast1.nodes.len());
    assert!(
        live_graph.nodes.iter().any(|n| n.impulse_in_slot == 1),
        "FORMULA_NODE_IMPULSE_IN_SLOT=1 must survive SceneStore Diff Apply"
    );
    assert!(live_graph
        .nodes
        .iter()
        .any(|n| n.op == FormulaOp::Delay && n.const_value == FormulaValue::F32(1.5)));

    let live_formatted = format_formula_root_dsl(&applier.store, root_eid)
        .ok_or_else(|| "format_formula_root_dsl returned None".to_owned())?;
    let reparsed_live = parse_formula_dsl(&live_formatted).map_err(|e| e.to_string())?;
    assert_eq!(
        reparsed_live, ast1,
        "3D SceneStore graph must roundtrip 100% back to identical AST"
    );

    // Second apply with identical text must be a strict noop.
    let noop_plan = plan_formula_text_diff(&applier.store, root_eid, &live_formatted)
        .map_err(|e| e.to_string())?;
    assert!(
        noop_plan.is_noop(),
        "re-applying formatted live DSL must emit 0 Ops"
    );
    Ok(())
}

#[test]
fn sequence_multi_stmt_slot0_and_else_if_roundtrip() -> Result<(), String> {
    let src = r#"
var a: bool = false;
var b: bool = false;
var c: bool = false;
on pulse() {
    if (a) {
        sequence {
            {
                a = false;
                b = true;
            }
            c = true;
        }
    } else if (b) {
        b = false;
    } else {
        a = true;
    }
}
"#;
    let ast1 = parse_formula_dsl(src).map_err(|e| e.to_string())?;
    let formatted = format_formula_dsl(&ast1);
    let ast2 = parse_formula_dsl(&formatted).map_err(|e| e.to_string())?;
    assert_eq!(ast1, ast2);
    Ok(())
}

#[test]
fn flow_syntax_and_type_errors_fail_closed_with_line_col_and_zero_ops() {
    let mut applier = FlowTestApplier::new();
    let root_eid = applier.spawn_formula_root();

    // 1. Non-Bool condition in `if`
    let bad_if = "var x: f32 = 1.0;\non pulse() {\n    if (x) {\n        x = 2.0;\n    }\n}\n";
    let err = match plan_formula_text_diff(&applier.store, root_eid, bad_if) {
        Err(FormulaDiffError::Parse(e)) => e,
        other => panic!("expected parse/type error for non-Bool if, got {other:?}"),
    };
    assert_eq!(err.span.line, 3);
    assert!(matches!(err.kind, FormulaDslErrorKind::TypeMismatch { .. }));

    // 2. Non-F32 duration in `delay`
    let bad_delay_ty =
        "var flag: bool = true;\non pulse() {\n    delay(flag) {\n        flag = false;\n    }\n}\n";
    let err = match plan_formula_text_diff(&applier.store, root_eid, bad_delay_ty) {
        Err(FormulaDiffError::Parse(e)) => e,
        other => panic!("expected parse/type error for non-F32 delay, got {other:?}"),
    };
    assert_eq!(err.span.line, 3);
    assert!(matches!(err.kind, FormulaDslErrorKind::TypeMismatch { .. }));

    // 3. Negative literal in `delay`
    let neg_delay =
        "var flag: bool = true;\non pulse() {\n    delay(-1.0) {\n        flag = false;\n    }\n}\n";
    let err = match plan_formula_text_diff(&applier.store, root_eid, neg_delay) {
        Err(FormulaDiffError::Parse(e)) => e,
        other => panic!("expected InvalidLiteral for negative delay, got {other:?}"),
    };
    assert_eq!(err.span.line, 3);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidLiteral { .. }
    ));

    // 3b. Over-cap literal in `delay` (> MAX_DELAY_DURATION_SEC)
    let over_delay =
        "var flag: bool = true;\non pulse() {\n    delay(3600.1) {\n        flag = false;\n    }\n}\n";
    let err = match plan_formula_text_diff(&applier.store, root_eid, over_delay) {
        Err(FormulaDiffError::Parse(e)) => e,
        other => panic!("expected InvalidLiteral for over-cap delay, got {other:?}"),
    };
    assert_eq!(err.span.line, 3);
    assert!(matches!(
        err.kind,
        FormulaDslErrorKind::InvalidLiteral { .. }
    ));

    // 4. Block nesting depth exceeded
    let mut deep = String::from("var flag: bool = true;\non pulse() {\n");
    for _ in 0..=MAX_FORMULA_DSL_BLOCK_DEPTH {
        deep.push_str("if (flag) {\n");
    }
    deep.push_str("flag = false;\n");
    for _ in 0..=MAX_FORMULA_DSL_BLOCK_DEPTH {
        deep.push_str("}\n");
    }
    deep.push_str("}\n");
    let err = match plan_formula_text_diff(&applier.store, root_eid, &deep) {
        Err(FormulaDiffError::Parse(e)) => e,
        other => panic!("expected BlockDepthExceeded, got {other:?}"),
    };
    assert!(err.span.line >= 3);
    assert_eq!(
        err.kind,
        FormulaDslErrorKind::BlockDepthExceeded {
            max: MAX_FORMULA_DSL_BLOCK_DEPTH
        }
    );

    // SceneStore must remain completely untouched (0 nodes spawned).
    let live = extract_formula_root_graph(&applier.store, root_eid);
    assert!(live.is_some_and(|g| g.nodes.is_empty()));
}

#[test]
fn node_catalog_completion_signatures_and_templates_all_parse_cleanly() -> Result<(), String> {
    // Prefix completion query (case-insensitive, deterministic, excludes `+` / `==` operators)
    let sm = complete_dsl_symbols(NodeDomain::Formula, "sm", 8);
    assert!(!sm.is_empty());
    assert_eq!(sm[0].label, "smoothstep");
    assert_eq!(
        sm[0].signature,
        "smoothstep(edge0: F32, edge1: F32, x: F32) -> F32"
    );
    assert_eq!(sm[0].insert_text, "smoothstep(edge0, edge1, x)");

    let sin_upper = complete_dsl_symbols(NodeDomain::Formula, "SIN", 8);
    assert!(!sin_upper.is_empty());
    assert_eq!(sin_upper[0].label, "sin");
    assert_eq!(sin_upper[0].signature, "sin(x: F32) -> F32");
    assert_eq!(sin_upper[0].insert_text, "sin(x)");

    let del = complete_dsl_symbols(NodeDomain::Formula, "del", 8);
    let del_labels: Vec<&str> = del.iter().map(|c| c.label).collect();
    assert!(del_labels.contains(&"delay"));
    assert!(del_labels.contains(&"delta_time"));

    let all = complete_dsl_symbols(NodeDomain::Formula, "", 128);
    assert!(!all.is_empty());
    assert!(
        all.iter().all(|c| c
            .label
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')),
        "symbolic operators must not appear in identifier completion"
    );
    assert!(complete_dsl_symbols(NodeDomain::Formula, "sin", 0).is_empty());
    let shader_all = complete_dsl_symbols(NodeDomain::Shader, "", 8);
    assert!(!shader_all.is_empty());
    assert!(shader_all
        .iter()
        .all(|c| c.entry_key.starts_with("shader.")));

    // Flow / Display signatures & insert snippets
    assert_eq!(
        format_node_signature(formula_catalog_entry(FormulaOp::If)),
        "if(cond: Bool) { ... } else { ... }"
    );
    assert_eq!(
        format_node_signature(formula_catalog_entry(FormulaOp::Delay)),
        "delay(sec: F32) { ... }"
    );
    assert_eq!(
        format_node_signature(formula_catalog_entry(FormulaOp::Sequence)),
        "sequence { ... }"
    );
    assert_eq!(
        format_node_signature(formula_catalog_entry(FormulaOp::Display)),
        "display(value: Any);"
    );
    assert_eq!(
        format_node_insert_text(formula_catalog_entry(FormulaOp::Display)),
        "display(value);"
    );

    // Every built-in Formula starter template must parse, typecheck, and roundtrip with 0 errors.
    let templates = dsl_templates(NodeDomain::Formula);
    assert_eq!(templates.len(), FORMULA_DSL_TEMPLATES.len());
    assert!(templates.len() >= 3);
    assert!(!dsl_templates(NodeDomain::Shader).is_empty());
    assert!(lookup_dsl_template("").is_none());

    for tpl in templates {
        assert_eq!(lookup_dsl_template(tpl.key), Some(tpl));
        let graph = parse_formula_dsl(tpl.body)
            .map_err(|e| format!("template '{}' failed to parse: {e}", tpl.key))?;
        let formatted = format_formula_dsl(&graph);
        let reparsed = parse_formula_dsl(&formatted)
            .map_err(|e| format!("template '{}' failed roundtrip reparse: {e}", tpl.key))?;
        assert_eq!(
            graph, reparsed,
            "template '{}' must roundtrip cleanly",
            tpl.key
        );
    }
    Ok(())
}
