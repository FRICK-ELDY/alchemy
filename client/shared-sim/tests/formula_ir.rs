//! Integration tests for typed `FormulaValue` / `FormulaOp` / `FormulaGraph` extraction,
//! Kahn Dataflow topological sorting, cycle quarantine, feedback-edge separation,
//! budget truncation, fail-closed schema/payload quarantine, and `ComponentRole::Logic`
//! self-rewrite rejection (s-909).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, DualAstKernel, FormulaFeedbackEdge, FormulaFieldChannel, FormulaGraph,
    FormulaOp, FormulaValue, FormulaValueType, LogicNodeKind, LogicTargetOp, OpTimestamp,
    PropValue, SceneStore, FORMULA_NODE_CONST_MAX, FORMULA_NODE_FIELD_ID_MAX,
    FORMULA_ROOT_SCHEMA_VERSION_V1, MAX_LOGIC_NODES_PER_TICK,
};

fn ts(l: u64) -> OpTimestamp {
    OpTimestamp::new(l, 1)
}

fn spawn_formula_root(
    store: &mut SceneStore,
    seq: &mut u64,
    root_eid: u32,
    root_cid: u64,
    schema_ver: Option<u32>,
) {
    *seq += 1;
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(*seq),
            node: root_eid,
            parent: None,
        })
        .is_success());
    *seq += 1;
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(*seq),
            component_id: root_cid,
            owner: root_eid,
            kind: ComponentKind::FormulaRoot,
        })
        .is_success());
    if let Some(ver) = schema_ver {
        *seq += 1;
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                ts: ts(*seq),
                component_id: root_cid,
                prop_key: edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
                value: PropValue::U32(ver),
            })
            .is_success());
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_formula_node(
    store: &mut SceneStore,
    seq: &mut u64,
    root_eid: u32,
    node_eid: u32,
    node_cid: u64,
    name: &str,
    op: FormulaOp,
    vt: FormulaValueType,
) {
    *seq += 1;
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(*seq),
            node: node_eid,
            parent: Some(root_eid),
        })
        .is_success());
    if !name.is_empty() {
        *seq += 1;
        assert!(store
            .apply(CrdtOp::SetProperty {
                ts: ts(*seq),
                node: node_eid,
                prop_key: edit_field_id::NODE_NAME,
                value: PropValue::Bytes(name.as_bytes().to_vec()),
            })
            .is_success());
    }
    *seq += 1;
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(*seq),
            component_id: node_cid,
            owner: node_eid,
            kind: ComponentKind::FormulaNode,
        })
        .is_success());
    *seq += 1;
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(*seq),
            component_id: node_cid,
            prop_key: edit_field_id::FORMULA_NODE_OP,
            value: PropValue::U32(op as u32),
        })
        .is_success());
    *seq += 1;
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(*seq),
            component_id: node_cid,
            prop_key: edit_field_id::FORMULA_NODE_VALUE_TYPE,
            value: PropValue::U32(vt as u32),
        })
        .is_success());
}

fn set_comp_prop(store: &mut SceneStore, seq: &mut u64, cid: u64, field_id: u32, val: PropValue) {
    *seq += 1;
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(*seq),
            component_id: cid,
            prop_key: field_id,
            value: val,
        })
        .is_success());
}

#[test]
fn formula_value_and_enums_fail_closed_on_non_finite_and_unknown() {
    assert_eq!(FormulaValue::try_f32(1.5), Some(FormulaValue::F32(1.5)));
    assert_eq!(FormulaValue::try_f32(f32::NAN), None);
    assert_eq!(FormulaValue::try_f32(f32::INFINITY), None);
    assert_eq!(FormulaValue::try_f32(f32::NEG_INFINITY), None);

    assert_eq!(
        FormulaValue::try_vec3([1.0, 2.0, 3.0]),
        Some(FormulaValue::Vec3([1.0, 2.0, 3.0]))
    );
    assert_eq!(FormulaValue::try_vec3([1.0, f32::NAN, 3.0]), None);
    assert_eq!(
        FormulaValue::try_quat([0.0, 0.0, 0.0, 1.0]),
        Some(FormulaValue::Quat([0.0, 0.0, 0.0, 1.0]))
    );
    assert_eq!(FormulaValue::try_quat([0.0, 0.0, f32::INFINITY, 1.0]), None);

    assert!(FormulaValue::Bool(true).is_finite());
    assert!(FormulaValue::I32(-42).is_finite());
    assert!(FormulaValue::EntityRef(7).is_finite());
    assert!(FormulaValue::ComponentRef(99).is_finite());
    assert!(!FormulaValue::F32(f32::NAN).is_finite());
    assert!(!FormulaValue::Vec3([0.0, f32::INFINITY, 0.0]).is_finite());
    assert!(!FormulaValue::Quat([0.0, 0.0, 0.0, f32::NEG_INFINITY]).is_finite());

    assert_eq!(
        FormulaValue::from_const_payload(FormulaValueType::F32, [f32::NAN, 0.0, 0.0, 0.0], 0, 0, 0),
        None
    );
    assert_eq!(
        FormulaValue::from_const_payload(FormulaValueType::Bool, [0.0; 4], 1, 0, 0),
        Some(FormulaValue::Bool(true))
    );
    assert_eq!(
        FormulaValue::from_const_payload(FormulaValueType::I32, [0.0; 4], (-5i32) as u32, 0, 0),
        Some(FormulaValue::I32(-5))
    );

    assert_eq!(
        FormulaValueType::from_u32(FormulaValueType::LABELS.len() as u32),
        None
    );
    assert_eq!(
        FormulaFieldChannel::from_u32(FormulaFieldChannel::LABELS.len() as u32),
        None
    );
    assert_eq!(FormulaOp::from_u32(FormulaOp::LABELS.len() as u32), None);
}

#[test]
fn formula_graph_multi_port_topo_order_is_deterministic() {
    let mut store = SceneStore::new();
    let mut seq = 0;

    spawn_formula_root(
        &mut store,
        &mut seq,
        10,
        100,
        Some(FORMULA_ROOT_SCHEMA_VERSION_V1),
    );
    // Lerp(a=201, b=202, t=205) -> DriveField(204), inserted out of component_id order.
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        14,
        204,
        "drive_light",
        FormulaOp::DriveField,
        FormulaValueType::F32,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        13,
        203,
        "lerp_node",
        FormulaOp::Lerp,
        FormulaValueType::F32,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        11,
        201,
        "const_a",
        FormulaOp::Const,
        FormulaValueType::F32,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        12,
        202,
        "const_b",
        FormulaOp::Const,
        FormulaValueType::F32,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        15,
        205,
        "const_t",
        FormulaOp::Const,
        FormulaValueType::F32,
    );

    set_comp_prop(
        &mut store,
        &mut seq,
        203,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(201),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        203,
        edit_field_id::FORMULA_NODE_IN_B,
        PropValue::ComponentRef(202),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        203,
        edit_field_id::FORMULA_NODE_IN_C,
        PropValue::ComponentRef(205),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        204,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(203),
    );

    let g1 = FormulaGraph::from_scene_store(&store);
    let g2 = FormulaGraph::from_scene_store(&store);
    assert_eq!(g1, g2, "extraction must be deterministic");
    assert!(g1.cycle_nodes.is_empty());
    assert!(g1.quarantined_roots.is_empty());
    assert!(g1.quarantined_nodes.is_empty());
    assert!(!g1.truncated);

    let topo_cids: Vec<u64> = g1
        .dataflow_topo_order
        .iter()
        .map(|&idx| g1.nodes[idx].component_id)
        .collect();
    assert_eq!(topo_cids, vec![201, 202, 205, 203, 204]);
    let Some(lerp) = g1.find_node(203) else {
        panic!("missing lerp node 203");
    };
    assert_eq!(lerp.name, "lerp_node");
    assert_eq!(lerp.in_a, 201);
    assert_eq!(lerp.in_b, 202);
    assert_eq!(lerp.in_c, 205);
}

#[test]
fn formula_graph_separates_setvar_feedback_edge_for_toggle_circuit() {
    let mut store = SceneStore::new();
    let mut seq = 0;

    spawn_formula_root(&mut store, &mut seq, 10, 100, Some(1));
    // Toggle circuit: StateVar(301) -> Not(302) -> SetVar(303, target_component=301).
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        21,
        301,
        "door_open",
        FormulaOp::StateVar,
        FormulaValueType::Bool,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        22,
        302,
        "invert_door",
        FormulaOp::Not,
        FormulaValueType::Bool,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        23,
        303,
        "write_door",
        FormulaOp::SetVar,
        FormulaValueType::Bool,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        24,
        304,
        "btn_trigger",
        FormulaOp::OnButtonPress,
        FormulaValueType::Bool,
    );

    set_comp_prop(
        &mut store,
        &mut seq,
        302,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(301),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        303,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(302),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        303,
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        PropValue::ComponentRef(304),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        303,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(301),
    );

    let g = FormulaGraph::from_scene_store(&store);
    assert!(
        g.cycle_nodes.is_empty(),
        "SetVar -> StateVar feedback edge must NOT trigger Dataflow cycle quarantine"
    );
    let topo_cids: Vec<u64> = g
        .dataflow_topo_order
        .iter()
        .map(|&idx| g.nodes[idx].component_id)
        .collect();
    assert_eq!(topo_cids, vec![301, 302, 303, 304]);
    assert_eq!(
        g.feedback_edges,
        vec![FormulaFeedbackEdge {
            writer_idx: 2,
            state_var_idx: 0,
        }]
    );
}

#[test]
fn formula_graph_quarantines_dataflow_cycles_and_drops_cyclic_feedback_edges() {
    let mut store = SceneStore::new();
    let mut seq = 0;

    spawn_formula_root(&mut store, &mut seq, 10, 100, Some(1));
    // Pure Dataflow cycle: 401 <-> 402 (where 402 is SetVar targeting StateVar 403), plus acyclic 403.
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        31,
        401,
        "cyc_a",
        FormulaOp::Add,
        FormulaValueType::F32,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        32,
        402,
        "cyc_setvar",
        FormulaOp::SetVar,
        FormulaValueType::F32,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        33,
        403,
        "ok_state",
        FormulaOp::StateVar,
        FormulaValueType::F32,
    );

    set_comp_prop(
        &mut store,
        &mut seq,
        401,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(402),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        402,
        edit_field_id::FORMULA_NODE_IN_A,
        PropValue::ComponentRef(401),
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        402,
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        PropValue::ComponentRef(403),
    );

    let g = FormulaGraph::from_scene_store(&store);
    assert_eq!(g.cycle_nodes, vec![401, 402]);
    assert!(
        g.feedback_edges.is_empty(),
        "feedback edges referencing cycle-quarantined nodes must be dropped"
    );
    let topo_cids: Vec<u64> = g
        .dataflow_topo_order
        .iter()
        .map(|&idx| g.nodes[idx].component_id)
        .collect();
    assert_eq!(topo_cids, vec![403]);
}

#[test]
fn formula_graph_quarantines_unknown_schema_version_and_invalid_node_payloads() {
    let mut store = SceneStore::new();
    let mut seq = 0;

    // Root 10 has unknown schema_version = 99 -> quarantined, its child node 501 ignored.
    spawn_formula_root(&mut store, &mut seq, 10, 100, Some(99));
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        11,
        501,
        "under_bad_root",
        FormulaOp::Const,
        FormulaValueType::F32,
    );

    // Root 20 is valid; child 502 has NaN const_f32x4, child 504 has out-of-range const_f32x4,
    // child 505 has out-of-range source_field_id -> all quarantined; child 503 valid.
    spawn_formula_root(&mut store, &mut seq, 20, 200, Some(1));
    spawn_formula_node(
        &mut store,
        &mut seq,
        20,
        21,
        502,
        "nan_const",
        FormulaOp::Const,
        FormulaValueType::F32,
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        502,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([f32::NAN, 0.0, 0.0, 0.0]),
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        20,
        22,
        503,
        "good_const",
        FormulaOp::Const,
        FormulaValueType::F32,
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        20,
        23,
        504,
        "huge_const",
        FormulaOp::Const,
        FormulaValueType::F32,
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        504,
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4([FORMULA_NODE_CONST_MAX + 1.0, 0.0, 0.0, 0.0]),
    );
    spawn_formula_node(
        &mut store,
        &mut seq,
        20,
        24,
        505,
        "bad_source_fid",
        FormulaOp::ReadComponentField,
        FormulaValueType::F32,
    );
    set_comp_prop(
        &mut store,
        &mut seq,
        505,
        edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        PropValue::U32(FORMULA_NODE_FIELD_ID_MAX + 1),
    );

    let g = FormulaGraph::from_scene_store(&store);
    assert_eq!(g.quarantined_roots, vec![100]);
    assert_eq!(g.quarantined_nodes, vec![502, 504, 505]);
    assert_eq!(g.roots.len(), 1);
    assert_eq!(g.roots[0].root_component_id, 200);
    assert_eq!(g.nodes.len(), 1);
    assert_eq!(g.nodes[0].component_id, 503);
}

#[test]
fn formula_graph_truncates_at_max_logic_nodes_per_tick() {
    let mut store = SceneStore::new();
    let mut seq = 0;

    spawn_formula_root(&mut store, &mut seq, 10, 100, Some(1));
    let total = MAX_LOGIC_NODES_PER_TICK + 5;
    for i in 0..total {
        let eid = 1000 + (i as u32);
        let cid = 10_000 + (i as u64);
        spawn_formula_node(
            &mut store,
            &mut seq,
            10,
            eid,
            cid,
            "",
            FormulaOp::Const,
            FormulaValueType::F32,
        );
    }

    let g = FormulaGraph::from_scene_store(&store);
    assert!(g.truncated);
    assert_eq!(g.nodes.len(), MAX_LOGIC_NODES_PER_TICK);
    assert_eq!(g.dataflow_topo_order.len(), MAX_LOGIC_NODES_PER_TICK);
    assert_eq!(g.nodes[0].component_id, 10_000);
    assert_eq!(
        g.nodes[MAX_LOGIC_NODES_PER_TICK - 1].component_id,
        10_000 + (MAX_LOGIC_NODES_PER_TICK as u64) - 1
    );
}

#[test]
fn legacy_logic_driver_rejects_set_component_field_f32_on_formula_components() {
    let mut store = SceneStore::new();
    let mut seq = 0;

    spawn_formula_root(&mut store, &mut seq, 10, 100, Some(1));
    spawn_formula_node(
        &mut store,
        &mut seq,
        10,
        11,
        101,
        "target_node",
        FormulaOp::Const,
        FormulaValueType::F32,
    );

    // Attach two legacy Logic Driver nodes attempting to rewrite FormulaRoot(100) and FormulaNode(101).
    for (idx, (driver_cid, target_cid, target_fid)) in [
        (200u64, 100u64, edit_field_id::FORMULA_ROOT_ENABLED),
        (201u64, 101u64, edit_field_id::FORMULA_NODE_OP),
    ]
    .into_iter()
    .enumerate()
    {
        let driver_eid = 30 + (idx as u32);
        seq += 1;
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: ts(seq),
                node: driver_eid,
                parent: None,
            })
            .is_success());
        seq += 1;
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: ts(seq),
                component_id: driver_cid,
                owner: driver_eid,
                kind: ComponentKind::Logic,
            })
            .is_success());
        set_comp_prop(
            &mut store,
            &mut seq,
            driver_cid,
            edit_field_id::LOGIC_KIND,
            PropValue::U32(LogicNodeKind::Driver as u32),
        );
        set_comp_prop(
            &mut store,
            &mut seq,
            driver_cid,
            edit_field_id::LOGIC_TARGET_OP,
            PropValue::U32(LogicTargetOp::SetComponentFieldF32 as u32),
        );
        set_comp_prop(
            &mut store,
            &mut seq,
            driver_cid,
            edit_field_id::LOGIC_TARGET_COMPONENT,
            PropValue::ComponentRef(target_cid),
        );
        set_comp_prop(
            &mut store,
            &mut seq,
            driver_cid,
            edit_field_id::LOGIC_VALUE_A,
            PropValue::F32(1.0),
        );
        set_comp_prop(
            &mut store,
            &mut seq,
            driver_cid,
            edit_field_id::LOGIC_VALUE_B,
            PropValue::F32(target_fid as f32),
        );
    }

    let mut kernel = DualAstKernel::new();
    let effects = kernel.step(&store, 1.0 / 60.0);
    assert!(
        effects.is_empty(),
        "SetComponentFieldF32 must reject ComponentRole::Logic targets (FormulaRoot / FormulaNode): {effects:?}"
    );
}
