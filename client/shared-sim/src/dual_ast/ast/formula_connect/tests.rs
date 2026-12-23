//! Unit tests for `formula_connect` pre-validation (s-914).

use alchemy_protocol::edit_field_id;

use super::*;
use crate::dual_ast::{
    FormulaFieldChannel, FormulaGraph, FormulaGraphNode, FormulaGraphRoot, FormulaOp, FormulaValue,
    FORMULA_ROOT_SCHEMA_VERSION_V1,
};
use crate::scene_store::{CrdtOp, OpTimestamp, SceneStore};

fn make_node(
    cid: ComponentId,
    eid: EntityId,
    root: EntityId,
    op: FormulaOp,
    vt: FormulaValueType,
) -> FormulaGraphNode {
    FormulaGraphNode {
        component_id: cid,
        owner_entity_id: eid,
        root_entity_id: root,
        enabled: true,
        name: format!("n_{cid}"),
        op,
        value_type: vt,
        in_a: 0,
        in_b: 0,
        in_c: 0,
        impulse_in: 0,
        impulse_in_slot: 0,
        source_entity: 0,
        source_field_id: 0,
        target_entity: 0,
        target_component: 0,
        target_field_id: 0,
        field_channel: FormulaFieldChannel::Whole,
        const_value: FormulaValue::default(),
    }
}

fn make_root(rcid: ComponentId, reid: EntityId) -> FormulaGraphRoot {
    FormulaGraphRoot {
        root_component_id: rcid,
        root_entity_id: reid,
        unpacked: true,
        enabled: true,
        schema_version: FORMULA_ROOT_SCHEMA_VERSION_V1,
    }
}

#[test]
fn dataflow_connect_valid_and_rejects_type_self_cross_root_and_cycle() {
    let mut n_const = make_node(101, 11, 10, FormulaOp::Const, FormulaValueType::F32);
    let mut n_add = make_node(102, 12, 10, FormulaOp::Add, FormulaValueType::F32);
    n_add.in_a = 101;
    let mut n_mul = make_node(103, 13, 10, FormulaOp::Mul, FormulaValueType::F32);
    n_mul.in_a = 102;
    let n_bool = make_node(104, 14, 10, FormulaOp::Const, FormulaValueType::Bool);
    let n_other_root = make_node(201, 21, 20, FormulaOp::Const, FormulaValueType::F32);
    n_const.const_value = FormulaValue::F32(1.0);

    let graph = FormulaGraph::from_parts(
        vec![make_root(100, 10), make_root(200, 20)],
        vec![n_const, n_add, n_mul, n_bool, n_other_root],
        Vec::new(),
        Vec::new(),
        false,
    );

    // Valid F32 -> Add.in_b.
    let plan = can_connect_port(
        &graph,
        101,
        FormulaOutputPort::DataOut,
        102,
        FormulaInputPort::DataIn(1),
    );
    assert_eq!(
        plan,
        Ok(FormulaConnectPlan {
            target_entity_id: 12,
            target_component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_B,
            value_component_id: 101,
            is_feedback_edge: false,
            impulse_in_slot: None,
        })
    );

    // Type mismatch: Bool -> Add(F32).in_b.
    assert_eq!(
        can_connect_port(
            &graph,
            104,
            FormulaOutputPort::DataOut,
            102,
            FormulaInputPort::DataIn(1),
        ),
        Err(FormulaConnectReject::TypeMismatch {
            expected: FormulaValueType::F32,
            actual: FormulaValueType::Bool,
        })
    );

    // Self-connection rejected.
    assert_eq!(
        can_connect_port(
            &graph,
            102,
            FormulaOutputPort::DataOut,
            102,
            FormulaInputPort::DataIn(1),
        ),
        Err(FormulaConnectReject::SelfConnection)
    );

    // Cross-root connection rejected.
    assert_eq!(
        can_connect_port(
            &graph,
            201,
            FormulaOutputPort::DataOut,
            102,
            FormulaInputPort::DataIn(1),
        ),
        Err(FormulaConnectReject::DifferentRoot)
    );

    // Dataflow cycle rejected: 103 (Mul) depends on 102 (Add), so 103 -> 102 forms a cycle.
    assert_eq!(
        can_connect_port(
            &graph,
            103,
            FormulaOutputPort::DataOut,
            102,
            FormulaInputPort::DataIn(1),
        ),
        Err(FormulaConnectReject::CycleDetected)
    );

    // Lane mismatch rejected.
    assert_eq!(
        can_connect_port(
            &graph,
            101,
            FormulaOutputPort::DataOut,
            102,
            FormulaInputPort::ImpulseIn,
        ),
        Err(FormulaConnectReject::LaneMismatch)
    );
}

#[test]
fn set_var_to_state_var_feedback_edge_accepted_without_cycle_rejection() {
    let n_state = make_node(101, 11, 10, FormulaOp::StateVar, FormulaValueType::Bool);
    let mut n_not = make_node(102, 12, 10, FormulaOp::Not, FormulaValueType::Bool);
    n_not.in_a = 101;
    let mut n_set = make_node(103, 13, 10, FormulaOp::SetVar, FormulaValueType::Bool);
    n_set.in_a = 102;
    let n_btn = make_node(
        104,
        14,
        10,
        FormulaOp::OnButtonPress,
        FormulaValueType::Bool,
    );

    let graph = FormulaGraph::from_parts(
        vec![make_root(100, 10)],
        vec![n_state, n_not, n_set, n_btn],
        Vec::new(),
        Vec::new(),
        false,
    );

    // Normal Impulse trigger -> SetVar.impulse_in.
    assert_eq!(
        can_connect_port(
            &graph,
            104,
            FormulaOutputPort::ImpulseOut,
            103,
            FormulaInputPort::ImpulseIn,
        ),
        Ok(FormulaConnectPlan {
            target_entity_id: 13,
            target_component_id: 103,
            field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value_component_id: 104,
            is_feedback_edge: false,
            impulse_in_slot: Some(0),
        })
    );

    // SetVar (ImpulseOut) -> StateVar (ImpulseIn) is a valid feedback edge, NOT a cycle.
    assert_eq!(
        can_connect_port(
            &graph,
            103,
            FormulaOutputPort::ImpulseOut,
            101,
            FormulaInputPort::ImpulseIn,
        ),
        Ok(FormulaConnectPlan {
            target_entity_id: 13,
            target_component_id: 103,
            field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            value_component_id: 101,
            is_feedback_edge: true,
            impulse_in_slot: None,
        })
    );

    // Non-SetVar ImpulseOut -> StateVar is rejected.
    assert_eq!(
        can_connect_port(
            &graph,
            104,
            FormulaOutputPort::ImpulseOut,
            101,
            FormulaInputPort::ImpulseIn,
        ),
        Err(FormulaConnectReject::FeedbackSourceNotSetVar)
    );
}

#[test]
fn disconnect_port_clears_dataflow_impulse_and_feedback() {
    let n_state = make_node(101, 11, 10, FormulaOp::StateVar, FormulaValueType::Bool);
    let mut n_set = make_node(102, 12, 10, FormulaOp::SetVar, FormulaValueType::Bool);
    n_set.in_a = 101;
    n_set.impulse_in = 103;
    n_set.target_component = 101;
    let n_btn = make_node(
        103,
        13,
        10,
        FormulaOp::OnButtonPress,
        FormulaValueType::Bool,
    );

    let graph = FormulaGraph::from_parts(
        vec![make_root(100, 10)],
        vec![n_state, n_set, n_btn],
        Vec::new(),
        Vec::new(),
        false,
    );

    assert_eq!(
        can_disconnect_port(&graph, 102, FormulaInputPort::DataIn(0)),
        Some(FormulaConnectPlan {
            target_entity_id: 12,
            target_component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
            value_component_id: 0,
            is_feedback_edge: false,
            impulse_in_slot: None,
        })
    );
    assert_eq!(
        can_disconnect_port(&graph, 102, FormulaInputPort::ImpulseIn),
        Some(FormulaConnectPlan {
            target_entity_id: 12,
            target_component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value_component_id: 0,
            is_feedback_edge: false,
            impulse_in_slot: Some(0),
        })
    );
    // Disconnecting StateVar's ImpulseIn clears SetVar.target_component.
    assert_eq!(
        can_disconnect_port(&graph, 101, FormulaInputPort::ImpulseIn),
        Some(FormulaConnectPlan {
            target_entity_id: 12,
            target_component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            value_component_id: 0,
            is_feedback_edge: true,
            impulse_in_slot: None,
        })
    );
}

#[test]
fn external_ref_bind_validates_button_slider_light_entity_and_rejects_self_rewrite() {
    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);

    // Scene entities: 10 = FormulaRoot, 11..14 = FormulaNodes, 50 = Button/Slider/Light target.
    assert!(store.seed_node(10, None));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 100,
            kind: ComponentKind::FormulaRoot,
            ts: ts(1),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 100,
            prop_key: edit_field_id::FORMULA_ROOT_UNPACKED,
            value: PropValue::Bool(true),
            ts: ts(2),
        })
        .is_success());

    for (eid, cid, op, vt) in [
        (11, 101, FormulaOp::OnButtonPress, FormulaValueType::Bool),
        (
            12,
            102,
            FormulaOp::ReadComponentField,
            FormulaValueType::F32,
        ),
        (13, 103, FormulaOp::DriveField, FormulaValueType::F32),
        (14, 104, FormulaOp::SetNodeActive, FormulaValueType::Bool),
    ] {
        assert!(store.seed_node(eid, Some(10)));
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::FormulaNode,
                ts: ts(3),
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: ts(4),
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_VALUE_TYPE,
                value: PropValue::U32(vt as u32),
                ts: ts(5),
            })
            .is_success());
    }

    assert!(store.seed_node(50, None));
    for (cid, kind) in [
        (501, ComponentKind::Button),
        (502, ComponentKind::Slider),
        (503, ComponentKind::Light),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 50,
                component_id: cid,
                kind,
                ts: ts(6),
            })
            .is_success());
    }

    let graph = FormulaGraph::from_scene_store(&store);

    // Button -> OnButtonPress accepted; Slider -> OnButtonPress rejected.
    assert_eq!(
        can_bind_external_ref(
            &store,
            &graph,
            101,
            FormulaExternalRef::Component {
                owner_entity_id: 50,
                component_id: 501,
                kind: ComponentKind::Button,
            },
        ),
        Ok(FormulaExternalRefPlan {
            target_entity_id: 11,
            target_component_id: 101,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(501),
        })
    );
    assert_eq!(
        can_bind_external_ref(
            &store,
            &graph,
            101,
            FormulaExternalRef::Component {
                owner_entity_id: 50,
                component_id: 502,
                kind: ComponentKind::Slider,
            },
        ),
        Err(FormulaExternalRefReject::TypeMismatch)
    );

    // Slider -> ReadComponentField accepted; Light -> DriveField accepted.
    assert!(can_bind_external_ref(
        &store,
        &graph,
        102,
        FormulaExternalRef::Component {
            owner_entity_id: 50,
            component_id: 502,
            kind: ComponentKind::Slider,
        },
    )
    .is_ok());
    assert!(can_bind_external_ref(
        &store,
        &graph,
        103,
        FormulaExternalRef::Component {
            owner_entity_id: 50,
            component_id: 503,
            kind: ComponentKind::Light,
        },
    )
    .is_ok());

    // Self-rewrite into FormulaNode / FormulaRoot rejected fail-closed.
    assert_eq!(
        can_bind_external_ref(
            &store,
            &graph,
            103,
            FormulaExternalRef::Component {
                owner_entity_id: 10,
                component_id: 100,
                kind: ComponentKind::FormulaRoot,
            },
        ),
        Err(FormulaExternalRefReject::SelfRewriteForbidden)
    );

    // Entity(50) -> SetNodeActive accepted; Entity(50) -> DriveField rejected.
    assert_eq!(
        can_bind_external_ref(&store, &graph, 104, FormulaExternalRef::Entity(50)),
        Ok(FormulaExternalRefPlan {
            target_entity_id: 14,
            target_component_id: 104,
            field_id: edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            value: PropValue::EntityRef(50),
        })
    );
    assert_eq!(
        can_bind_external_ref(&store, &graph, 103, FormulaExternalRef::Entity(50)),
        Err(FormulaExternalRefReject::TypeMismatch)
    );
}

#[test]
fn flow_control_dual_impulse_slots_type_safety_and_cycle_checks() {
    let n_bool = make_node(101, 11, 10, FormulaOp::Const, FormulaValueType::Bool);
    let n_f32 = make_node(102, 12, 10, FormulaOp::Const, FormulaValueType::F32);
    let n_vec3 = make_node(103, 13, 10, FormulaOp::Const, FormulaValueType::Vec3);
    let n_if = make_node(104, 14, 10, FormulaOp::If, FormulaValueType::Bool);
    let mut n_seq = make_node(105, 15, 10, FormulaOp::Sequence, FormulaValueType::Bool);
    n_seq.impulse_in = 104;
    n_seq.impulse_in_slot = 0;
    let n_delay = make_node(106, 16, 10, FormulaOp::Delay, FormulaValueType::F32);
    let n_set_a = make_node(107, 17, 10, FormulaOp::SetVar, FormulaValueType::F32);
    let n_set_b = make_node(108, 18, 10, FormulaOp::SetVar, FormulaValueType::F32);
    let n_disp = make_node(109, 19, 10, FormulaOp::Display, FormulaValueType::F32);

    let graph = FormulaGraph::from_parts(
        vec![make_root(100, 10)],
        vec![
            n_bool, n_f32, n_vec3, n_if, n_seq, n_delay, n_set_a, n_set_b, n_disp,
        ],
        Vec::new(),
        Vec::new(),
        false,
    );

    // `If` accepts Bool on DataIn(0), rejects F32.
    assert!(can_connect_port(
        &graph,
        101,
        FormulaOutputPort::DataOut,
        104,
        FormulaInputPort::DataIn(0),
    )
    .is_ok());
    assert_eq!(
        can_connect_port(
            &graph,
            102,
            FormulaOutputPort::DataOut,
            104,
            FormulaInputPort::DataIn(0),
        ),
        Err(FormulaConnectReject::TypeMismatch {
            expected: FormulaValueType::Bool,
            actual: FormulaValueType::F32,
        })
    );

    // `If` and `Sequence` expose 2 Impulse output slots (0 and 1); `Delay` exposes only slot 0.
    assert_eq!(
        can_connect_port(
            &graph,
            104,
            FormulaOutputPort::ImpulseOut,
            107,
            FormulaInputPort::ImpulseIn,
        ),
        Ok(FormulaConnectPlan {
            target_entity_id: 17,
            target_component_id: 107,
            field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value_component_id: 104,
            is_feedback_edge: false,
            impulse_in_slot: Some(0),
        })
    );
    assert_eq!(
        can_connect_port(
            &graph,
            104,
            FormulaOutputPort::ImpulseOutAlt,
            108,
            FormulaInputPort::ImpulseIn,
        ),
        Ok(FormulaConnectPlan {
            target_entity_id: 18,
            target_component_id: 108,
            field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value_component_id: 104,
            is_feedback_edge: false,
            impulse_in_slot: Some(1),
        })
    );
    assert_eq!(
        can_connect_port(
            &graph,
            105,
            FormulaOutputPort::ImpulseOutAlt,
            106,
            FormulaInputPort::ImpulseIn,
        ),
        Ok(FormulaConnectPlan {
            target_entity_id: 16,
            target_component_id: 106,
            field_id: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value_component_id: 105,
            is_feedback_edge: false,
            impulse_in_slot: Some(1),
        })
    );
    assert_eq!(
        can_connect_port(
            &graph,
            106,
            FormulaOutputPort::ImpulseOutAlt,
            107,
            FormulaInputPort::ImpulseIn,
        ),
        Err(FormulaConnectReject::UnsupportedSourcePort)
    );

    // Impulse cycle check: 105 (`Sequence`) already receives from 104 (`If`), so 105 -> 104 must reject.
    assert_eq!(
        can_connect_port(
            &graph,
            105,
            FormulaOutputPort::ImpulseOutAlt,
            104,
            FormulaInputPort::ImpulseIn,
        ),
        Err(FormulaConnectReject::CycleDetected)
    );

    // `Delay` accepts F32 on DataIn(0), rejects Bool.
    assert!(can_connect_port(
        &graph,
        102,
        FormulaOutputPort::DataOut,
        106,
        FormulaInputPort::DataIn(0),
    )
    .is_ok());
    assert_eq!(
        can_connect_port(
            &graph,
            101,
            FormulaOutputPort::DataOut,
            106,
            FormulaInputPort::DataIn(0),
        ),
        Err(FormulaConnectReject::TypeMismatch {
            expected: FormulaValueType::F32,
            actual: FormulaValueType::Bool,
        })
    );

    // `Display` accepts any typed Dataflow value and exposes no DataOut / Impulse ports.
    for src_cid in [101u64, 102, 103] {
        assert!(can_connect_port(
            &graph,
            src_cid,
            FormulaOutputPort::DataOut,
            109,
            FormulaInputPort::DataIn(0),
        )
        .is_ok());
    }
    assert_eq!(
        can_connect_port(
            &graph,
            109,
            FormulaOutputPort::DataOut,
            107,
            FormulaInputPort::DataIn(0),
        ),
        Err(FormulaConnectReject::UnsupportedSourcePort)
    );
}
