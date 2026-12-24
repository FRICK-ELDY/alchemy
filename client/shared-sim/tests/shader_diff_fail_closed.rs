//! Fail-closed boundary tests for Shader DSL Diff Apply (s-1051).

use alchemy_protocol::{edit_field_id, MAX_EDIT_BATCH_OPS};
use alchemy_shared_sim::{
    builtin_pbs_dsl, parse_shader_dsl, plan_shader_diff_for_existing_root, plan_shader_text_diff,
    ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore, ShaderDiffError,
    ShaderDslErrorKind, ShaderMode, ShaderValidationError, SHADER_ROOT_SCHEMA_VERSION_V1,
};

fn make_root_store(mode: ShaderMode) -> (SceneStore, EntityId) {
    let mut store = SceneStore::default();
    let ts = OpTimestamp::new(1, 1);
    let root_eid = 100;
    let root_cid = 1000;
    store.apply_sparse(CrdtOp::SpawnNode {
        ts,
        node: root_eid,
        parent: None,
    });
    store.apply_sparse(CrdtOp::AttachComponent {
        ts,
        component_id: root_cid,
        owner: root_eid,
        kind: ComponentKind::ShaderRoot,
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts,
        component_id: root_cid,
        prop_key: edit_field_id::SHADER_ROOT_MODE,
        value: PropValue::U32(mode as u32),
    });
    store.apply_sparse(CrdtOp::SetComponentProperty {
        ts,
        component_id: root_cid,
        prop_key: edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
        value: PropValue::U32(SHADER_ROOT_SCHEMA_VERSION_V1),
    });
    (store, root_eid)
}

#[test]
fn batch_limit_exceeded_fails_closed_before_emitting_any_ops() -> Result<(), String> {
    let (store, root_eid) = make_root_store(ShaderMode::DualAst);
    let mut dsl = String::from("param p0: float = 1.0 range(0.0, 2.0);\n");
    let mut prev = String::from("p0");
    for i in 1..=33 {
        let cur = format!("v{i}");
        dsl.push_str(&format!("let {cur}: float = abs({prev});\n"));
        prev = cur;
    }
    dsl.push_str(&format!(
        "let col: color = color({prev}, {prev}, {prev}, {prev});\nsurface {{ albedo: col, }}\n"
    ));

    match plan_shader_text_diff(&store, root_eid, &dsl) {
        Err(ShaderDiffError::BatchLimitExceeded { op_count, max }) => {
            assert_eq!(max, MAX_EDIT_BATCH_OPS);
            assert!(op_count > MAX_EDIT_BATCH_OPS);
        }
        other => return Err(format!("expected BatchLimitExceeded, got {other:?}")),
    }
    assert!(store.children_of(Some(root_eid)).is_empty());
    Ok(())
}

#[test]
fn parse_type_and_missing_root_fail_closed_with_zero_ops() -> Result<(), String> {
    let (store, root_eid) = make_root_store(ShaderMode::DualAst);

    assert!(matches!(
        plan_shader_text_diff(&store, 9999, builtin_pbs_dsl()),
        Err(ShaderDiffError::RootNotFound { entity_id: 9999 })
    ));
    assert!(matches!(
        plan_shader_text_diff(&store, root_eid, "param x: float = ;"),
        Err(ShaderDiffError::Parse(ref e)) if e.span.line == 1 && e.span.col > 1
    ));
    assert!(matches!(
        plan_shader_text_diff(
            &store,
            root_eid,
            "param f: float = 0.5;\nsurface { albedo: f, }\n"
        ),
        Err(ShaderDiffError::Parse(ref e)) if matches!(e.kind, ShaderDslErrorKind::TypeMismatch { .. })
    ));

    let mut bad_graph = parse_shader_dsl(builtin_pbs_dsl()).map_err(|e| e.to_string())?;
    bad_graph
        .errors
        .push(ShaderValidationError::MalformedNode { component_id: 1 });
    assert!(matches!(
        plan_shader_diff_for_existing_root(&store, root_eid, &bad_graph),
        Err(ShaderDiffError::InvalidPayload { .. })
    ));
    assert!(store.children_of(Some(root_eid)).is_empty());
    Ok(())
}

#[test]
fn multi_component_slot_and_quarantined_existing_node_fail_closed() -> Result<(), String> {
    // 1) Multiple ShaderNode components on the same child Slot fail closed.
    let (mut store, root_eid) = make_root_store(ShaderMode::DualAst);
    let ts = OpTimestamp::new(2, 1);
    store.apply_sparse(CrdtOp::SpawnNode {
        ts,
        node: 201,
        parent: Some(root_eid),
    });
    for cid in [2001u64, 2002u64] {
        store.apply_sparse(CrdtOp::AttachComponent {
            ts,
            component_id: cid,
            owner: 201,
            kind: ComponentKind::ShaderNode,
        });
    }
    assert!(matches!(
        plan_shader_text_diff(&store, root_eid, builtin_pbs_dsl()),
        Err(ShaderDiffError::InvalidPayload { .. })
    ));

    // 2) Existing quarantined ShaderNode (unknown ShaderOp) fails closed.
    let (mut store2, root_eid2) = make_root_store(ShaderMode::DualAst);
    store2.apply_sparse(CrdtOp::SpawnNode {
        ts,
        node: 301,
        parent: Some(root_eid2),
    });
    store2.apply_sparse(CrdtOp::AttachComponent {
        ts,
        component_id: 3001,
        owner: 301,
        kind: ComponentKind::ShaderNode,
    });
    store2.apply_sparse(CrdtOp::SetComponentProperty {
        ts,
        component_id: 3001,
        prop_key: edit_field_id::SHADER_NODE_OP,
        value: PropValue::U32(9999),
    });
    assert!(matches!(
        plan_shader_text_diff(&store2, root_eid2, builtin_pbs_dsl()),
        Err(ShaderDiffError::InvalidPayload { .. })
    ));
    Ok(())
}
