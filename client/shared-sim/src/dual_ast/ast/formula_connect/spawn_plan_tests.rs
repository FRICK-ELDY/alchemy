//! Unit tests for `formula_connect::spawn_plan` (s-1060).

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
fn pull_input_const_infers_port_types_and_rejects_invalid_ports_or_types() {
    let n_add_vec3 = make_node(101, 11, 10, FormulaOp::Add, FormulaValueType::Vec3);
    let n_add_bad = make_node(102, 12, 10, FormulaOp::Add, FormulaValueType::Bool);
    let n_select = make_node(103, 13, 10, FormulaOp::Select, FormulaValueType::I32);
    let mut n_extract_w = make_node(
        104,
        14,
        10,
        FormulaOp::ExtractChannel,
        FormulaValueType::F32,
    );
    n_extract_w.field_channel = FormulaFieldChannel::W;
    let n_extract_whole = make_node(
        105,
        15,
        10,
        FormulaOp::ExtractChannel,
        FormulaValueType::F32,
    );
    let n_if = make_node(106, 16, 10, FormulaOp::If, FormulaValueType::Bool);

    let graph = FormulaGraph::from_parts(
        vec![make_root(100, 10)],
        vec![
            n_add_vec3,
            n_add_bad,
            n_select,
            n_extract_w,
            n_extract_whole,
            n_if,
        ],
        Vec::new(),
        vec![999],
        false,
    );

    // Add(Vec3).in_b -> Const(Vec3, [0,0,0]) wired to FORMULA_NODE_IN_B.
    assert_eq!(
        plan_pull_input_const(&graph, 101, FormulaInputPort::DataIn(1)),
        Ok(FormulaPullSpawnPlan {
            root_entity_id: 10,
            anchor_entity_id: 11,
            anchor_component_id: 101,
            kind: FormulaPullSpawnKind::InputConst {
                value_type: FormulaValueType::Vec3,
                default_value: FormulaValue::Vec3([0.0, 0.0, 0.0]),
            },
            wire: FormulaPullWireTarget::ConnectNewAsSource {
                target_entity_id: 11,
                target_component_id: 101,
                field_id: edit_field_id::FORMULA_NODE_IN_B,
            },
        })
    );

    // Select(I32): slot 0 is Bool, slot 1 is I32.
    let sel_cond = plan_pull_input_const(&graph, 103, FormulaInputPort::DataIn(0));
    assert!(matches!(
        sel_cond,
        Ok(FormulaPullSpawnPlan {
            kind: FormulaPullSpawnKind::InputConst {
                value_type: FormulaValueType::Bool,
                default_value: FormulaValue::Bool(false),
            },
            ..
        })
    ));
    let sel_true = plan_pull_input_const(&graph, 103, FormulaInputPort::DataIn(1));
    assert!(matches!(
        sel_true,
        Ok(FormulaPullSpawnPlan {
            kind: FormulaPullSpawnKind::InputConst {
                value_type: FormulaValueType::I32,
                default_value: FormulaValue::I32(0),
            },
            ..
        })
    ));

    // ExtractChannel(W) -> Quat with identity default [0, 0, 0, 1].
    let ext_w = plan_pull_input_const(&graph, 104, FormulaInputPort::DataIn(0));
    assert!(matches!(
        ext_w,
        Ok(FormulaPullSpawnPlan {
            kind: FormulaPullSpawnKind::InputConst {
                value_type: FormulaValueType::Quat,
                default_value: FormulaValue::Quat([0.0, 0.0, 0.0, 1.0]),
            },
            ..
        })
    ));

    // Invalid types / channels / ports fail closed.
    assert_eq!(
        plan_pull_input_const(&graph, 102, FormulaInputPort::DataIn(0)),
        Err(FormulaPullSpawnReject::InvalidPortType)
    );
    assert_eq!(
        plan_pull_input_const(&graph, 105, FormulaInputPort::DataIn(0)),
        Err(FormulaPullSpawnReject::InvalidPortType)
    );
    assert_eq!(
        plan_pull_input_const(&graph, 106, FormulaInputPort::ImpulseIn),
        Err(FormulaPullSpawnReject::UnsupportedPort)
    );
    assert_eq!(
        plan_pull_input_const(&graph, 101, FormulaInputPort::DataIn(2)),
        Err(FormulaPullSpawnReject::UnsupportedPort)
    );
    assert_eq!(
        plan_pull_input_const(&graph, 999, FormulaInputPort::DataIn(0)),
        Err(FormulaPullSpawnReject::NodeQuarantined)
    );
    assert_eq!(
        plan_pull_input_const(&graph, 777, FormulaInputPort::DataIn(0)),
        Err(FormulaPullSpawnReject::NodeNotFound)
    );
}

#[test]
fn pull_output_display_accepts_data_out_and_rejects_impulse_or_sinks() {
    let n_sin = make_node(101, 11, 10, FormulaOp::Sin, FormulaValueType::F32);
    let n_disp = make_node(102, 12, 10, FormulaOp::Display, FormulaValueType::F32);
    let n_btn = make_node(
        103,
        13,
        10,
        FormulaOp::OnButtonPress,
        FormulaValueType::Bool,
    );

    let graph = FormulaGraph::from_parts(
        vec![make_root(100, 10)],
        vec![n_sin, n_disp, n_btn],
        Vec::new(),
        vec![999],
        false,
    );

    assert_eq!(
        plan_pull_output_display(&graph, 101, FormulaOutputPort::DataOut),
        Ok(FormulaPullSpawnPlan {
            root_entity_id: 10,
            anchor_entity_id: 11,
            anchor_component_id: 101,
            kind: FormulaPullSpawnKind::OutputDisplay {
                value_type: FormulaValueType::F32,
            },
            wire: FormulaPullWireTarget::ConnectExistingAsSource {
                source_component_id: 101,
            },
        })
    );

    // ImpulseOut, Display (no DataOut), OnButtonPress (trigger), and quarantined nodes reject.
    assert_eq!(
        plan_pull_output_display(&graph, 101, FormulaOutputPort::ImpulseOut),
        Err(FormulaPullSpawnReject::UnsupportedPort)
    );
    assert_eq!(
        plan_pull_output_display(&graph, 102, FormulaOutputPort::DataOut),
        Err(FormulaPullSpawnReject::UnsupportedPort)
    );
    assert_eq!(
        plan_pull_output_display(&graph, 103, FormulaOutputPort::DataOut),
        Err(FormulaPullSpawnReject::UnsupportedPort)
    );
    assert_eq!(
        plan_pull_output_display(&graph, 999, FormulaOutputPort::DataOut),
        Err(FormulaPullSpawnReject::NodeQuarantined)
    );
}

#[test]
fn plan_ref_node_spawn_builds_source_drive_write_and_rejects_logic_and_invalid_fields() {
    let mut store = SceneStore::new();
    let ts = |l: u64| OpTimestamp::new(l, 1);

    assert!(store.seed_node(50, None));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 50,
            component_id: 501,
            kind: ComponentKind::Light,
            ts: ts(1),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 50,
            component_id: 502,
            kind: ComponentKind::Button,
            ts: ts(2),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 50,
            component_id: 503,
            kind: ComponentKind::FormulaNode,
            ts: ts(3),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 50,
            component_id: 504,
            kind: ComponentKind::Text,
            ts: ts(4),
        })
        .is_success());

    let light_ref = FormulaExternalRef::Component {
        owner_entity_id: 50,
        component_id: 501,
        kind: ComponentKind::Light,
    };

    // Explicit Light intensity field -> Source / Drive / Write all succeed with F32.
    for (mode, expected_op) in [
        (FormulaRefSpawnMode::Source, FormulaOp::ReadComponentField),
        (FormulaRefSpawnMode::Drive, FormulaOp::DriveField),
        (FormulaRefSpawnMode::Write, FormulaOp::SetField),
    ] {
        let spec = plan_ref_node_spawn(&store, light_ref, Some(edit_field_id::LIGHT_RANGE), mode);
        assert_eq!(
            spec,
            Ok(FormulaRefNodeSpawnSpec {
                op: expected_op,
                value_type: FormulaValueType::F32,
                target_component_id: 501,
                field_id: edit_field_id::LIGHT_RANGE,
                field_channel: FormulaFieldChannel::Whole,
                display_name: match mode {
                    FormulaRefSpawnMode::Source => "ReadField",
                    FormulaRefSpawnMode::Drive => "DriveField",
                    FormulaRefSpawnMode::Write => "SetField",
                },
            })
        );
    }

    // Auto field selection (`field_id = None`) on Light selects a valid typed field.
    let auto_light = plan_ref_node_spawn(&store, light_ref, None, FormulaRefSpawnMode::Drive);
    assert!(auto_light.is_ok());

    // TriggerPulse on Button is readable (Source) but read-only for Drive / Write.
    let btn_ref = FormulaExternalRef::Component {
        owner_entity_id: 50,
        component_id: 502,
        kind: ComponentKind::Button,
    };
    assert!(plan_ref_node_spawn(
        &store,
        btn_ref,
        Some(edit_field_id::UI_BUTTON_PULSE),
        FormulaRefSpawnMode::Source,
    )
    .is_ok());
    assert_eq!(
        plan_ref_node_spawn(
            &store,
            btn_ref,
            Some(edit_field_id::UI_BUTTON_PULSE),
            FormulaRefSpawnMode::Drive,
        ),
        Err(FormulaRefSpawnReject::ReadOnlyField)
    );
    assert_eq!(
        plan_ref_node_spawn(
            &store,
            btn_ref,
            Some(edit_field_id::UI_BUTTON_PULSE),
            FormulaRefSpawnMode::Write,
        ),
        Err(FormulaRefSpawnReject::ReadOnlyField)
    );

    // Logic self-rewrite is strictly forbidden even for Source / Drive / Write.
    let logic_ref = FormulaExternalRef::Component {
        owner_entity_id: 50,
        component_id: 503,
        kind: ComponentKind::FormulaNode,
    };
    for mode in [
        FormulaRefSpawnMode::Source,
        FormulaRefSpawnMode::Drive,
        FormulaRefSpawnMode::Write,
    ] {
        assert_eq!(
            plan_ref_node_spawn(&store, logic_ref, None, mode),
            Err(FormulaRefSpawnReject::SelfRewriteForbidden)
        );
    }

    // Unsupported string field (`UI_TEXT_CONTENT`), protected `FLAGS`, wrong-component field, and Entity ref fail closed.
    let text_ref = FormulaExternalRef::Component {
        owner_entity_id: 50,
        component_id: 504,
        kind: ComponentKind::Text,
    };
    assert_eq!(
        plan_ref_node_spawn(
            &store,
            text_ref,
            Some(edit_field_id::UI_TEXT_CONTENT),
            FormulaRefSpawnMode::Source,
        ),
        Err(FormulaRefSpawnReject::UnsupportedField)
    );
    assert_eq!(
        plan_ref_node_spawn(
            &store,
            light_ref,
            Some(edit_field_id::FLAGS),
            FormulaRefSpawnMode::Drive,
        ),
        Err(FormulaRefSpawnReject::UnsupportedField)
    );
    assert_eq!(
        plan_ref_node_spawn(
            &store,
            light_ref,
            Some(edit_field_id::UI_BUTTON_PULSE),
            FormulaRefSpawnMode::Source,
        ),
        Err(FormulaRefSpawnReject::UnsupportedField)
    );
    assert_eq!(
        plan_ref_node_spawn(
            &store,
            FormulaExternalRef::Entity(50),
            None,
            FormulaRefSpawnMode::Source,
        ),
        Err(FormulaRefSpawnReject::UnsupportedRefKind)
    );
}
