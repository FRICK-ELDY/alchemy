//! Unit & bidirectional DSL integration tests for 3D spatial `ShaderNode` editing:
//! node move, port wiring/disconnect, type-mismatch & cycle fail-closed rejection,
//! `s-905` `HeldRefGrab` Texture2D bind, Pack/Unpack toggle, and 3D <-> Shader DSL sync (s-1052).

use alchemy_protocol::{edit_field_id as f, shader_mode};
use alchemy_shared_sim::shader_ast::{
    format_shader_root_dsl, plan_shader_text_diff, ShaderConnectReject, ShaderExternalRefReject,
    ShaderOp, ShaderValueType,
};
use alchemy_shared_sim::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};
use glam::{Quat, Vec3};

use super::{
    build_toggle_pack_unpack_command, DualEditorCommand, DualEditorInteraction,
    DualEditorRejectReason,
};
use crate::dual_editor::colors::shader_op_port_layout;
use crate::dual_editor::extract::extract_unpacked_graph;
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, port_world_pos, NodeWorldPose, PoseSource,
};
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

fn ts(n: u64) -> OpTimestamp {
    OpTimestamp {
        lamport: n,
        actor_id: 1,
    }
}

fn ray_at(target: Vec3) -> Ray {
    Ray {
        origin: target + Vec3::new(0.0, 0.0, 1.0),
        dir: Vec3::NEG_Z,
    }
}

fn pose(pos: [f32; 3]) -> NodeWorldPose {
    NodeWorldPose {
        pos: Vec3::from(pos),
        rot: Quat::IDENTITY,
        scale: 1.0,
    }
}

fn spawn_shader_root(
    store: &mut SceneStore,
    root_eid: EntityId,
    root_cid: ComponentId,
    unpacked: bool,
    t: &mut u64,
) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: root_eid,
        parent: None,
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: root_eid,
        component_id: root_cid,
        kind: ComponentKind::ShaderRoot,
        ts: ts(*t),
    });
    for (prop_key, value) in [
        (f::SHADER_ROOT_MODE, PropValue::U32(shader_mode::DUAL_AST)),
        (f::SHADER_ROOT_UNPACKED, PropValue::Bool(unpacked)),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetComponentProperty {
            component_id: root_cid,
            prop_key,
            value,
            ts: ts(*t),
        });
    }
}

type NodeRow<'a> = (
    EntityId,
    ComponentId,
    &'a str,
    ShaderOp,
    ShaderValueType,
    [ComponentId; 4],
    [f32; 4],
    [f32; 3],
);

fn spawn_shader_node(store: &mut SceneStore, root_eid: EntityId, row: NodeRow<'_>, t: &mut u64) {
    let (eid, cid, name, op, vt, inputs, const_f32x4, pos) = row;
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: eid,
        parent: Some(root_eid),
        ts: ts(*t),
    });
    for (prop_key, value) in [
        (f::NODE_NAME, PropValue::Bytes(name.as_bytes().to_vec())),
        (f::POS_X, PropValue::F32(pos[0])),
        (f::POS_Y, PropValue::F32(pos[1])),
        (f::POS_Z, PropValue::F32(pos[2])),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetProperty {
            node: eid,
            prop_key,
            value,
            ts: ts(*t),
        });
    }
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: eid,
        component_id: cid,
        kind: ComponentKind::ShaderNode,
        ts: ts(*t),
    });
    for (prop_key, value) in [
        (f::SHADER_NODE_OP, PropValue::U32(op as u32)),
        (f::SHADER_NODE_VALUE_TYPE, PropValue::U32(vt as u32)),
        (f::SHADER_NODE_IN_A, PropValue::ComponentRef(inputs[0])),
        (f::SHADER_NODE_IN_B, PropValue::ComponentRef(inputs[1])),
        (f::SHADER_NODE_IN_C, PropValue::ComponentRef(inputs[2])),
        (f::SHADER_NODE_IN_D, PropValue::ComponentRef(inputs[3])),
        (f::SHADER_NODE_CONST_F32X4, PropValue::F32x4(const_f32x4)),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetComponentProperty {
            component_id: cid,
            prop_key,
            value,
            ts: ts(*t),
        });
    }
}

fn spawn_asset(
    store: &mut SceneStore,
    eid: EntityId,
    cid: ComponentId,
    kind: ComponentKind,
    t: &mut u64,
) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: eid,
        parent: None,
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: eid,
        component_id: cid,
        kind,
        ts: ts(*t),
    });
}

#[test]
fn shader_node_move_wire_disconnect_fail_closed_ref_grab_and_pack_unpack() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, true, &mut t);
    for row in [
        (
            11,
            101,
            "base_col",
            ShaderOp::ParamColor,
            ShaderValueType::Color,
            [0; 4],
            [1.0, 0.5, 0.25, 1.0],
            [0.0, 1.0, 0.0],
        ),
        (
            12,
            102,
            "tint_a",
            ShaderOp::Add,
            ShaderValueType::Color,
            [101, 0, 0, 0],
            [0.0; 4],
            [0.6, 1.0, 0.0],
        ),
        (
            15,
            105,
            "tint_b",
            ShaderOp::Add,
            ShaderValueType::Color,
            [102, 0, 0, 0],
            [0.0; 4],
            [1.2, 0.4, 0.0],
        ),
        (
            13,
            103,
            "scale_f",
            ShaderOp::ParamFloat,
            ShaderValueType::Float,
            [0; 4],
            [0.5, 0.0, 0.0, 0.0],
            [0.0, 0.4, 0.0],
        ),
        (
            14,
            104,
            "main_tex",
            ShaderOp::ParamTexture,
            ShaderValueType::Texture2D,
            [0; 4],
            [0.0; 4],
            [1.2, 1.0, 0.0],
        ),
    ] {
        spawn_shader_node(&mut store, 10, row, &mut t);
    }
    spawn_asset(&mut store, 20, 200, ComponentKind::Texture2D, &mut t);
    spawn_asset(&mut store, 21, 201, ComponentKind::Material, &mut t);

    let mut inter = DualEditorInteraction::new();

    // 1. Node move preview -> CommitNodeMove.
    assert!(inter.begin_node_move(
        &store,
        PoseSource::StoreOnly,
        ray_at(Vec3::new(0.0, 1.0, 0.0)),
        None,
        false,
    ));
    inter.update_node_move(ray_at(Vec3::new(0.2, 1.3, 0.0)));
    assert!(matches!(
        inter.end_node_move(&store),
        Some(DualEditorCommand::CommitNodeMove { entity_id: 11, .. })
    ));

    // 2. Valid wire drag: base_col (Color) -> tint_a.in_b (Color).
    let add_in_count = shader_op_port_layout(ShaderOp::Add).data_inputs;
    let out_101 = port_world_pos(pose([0.0, 1.0, 0.0]), data_output_port_local(1.0));
    let in_a_102 = port_world_pos(
        pose([0.6, 1.0, 0.0]),
        data_input_port_local(0, add_in_count, 1.0),
    );
    let in_b_102 = port_world_pos(
        pose([0.6, 1.0, 0.0]),
        data_input_port_local(1, add_in_count, 1.0),
    );
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_101), None, false));
    assert_eq!(
        inter.end_wire_drag(&store, PoseSource::StoreOnly, ray_at(in_b_102), false),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: f::SHADER_NODE_IN_B,
            value: PropValue::ComponentRef(101),
        })
    );

    // 3. Type mismatch rejected fail-closed: scale_f (Float) -> tint_a.in_b (Add Color).
    let out_103 = port_world_pos(pose([0.0, 0.4, 0.0]), data_output_port_local(1.0));
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_103), None, false));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_at(in_b_102), false)
        .is_none());
    assert!(matches!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ShaderConnect(
            ShaderConnectReject::TypeMismatch { .. }
        ))
    ));

    // 4. 2-node cycle rejected fail-closed: tint_b (105, downstream of 102) -> tint_a (102).
    let out_105 = port_world_pos(pose([1.2, 0.4, 0.0]), data_output_port_local(1.0));
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_105), None, false));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_at(in_b_102), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ShaderConnect(
            ShaderConnectReject::CycleDetected
        ))
    );

    // 5. Disconnect tint_a.in_a (currently 101 -> 0).
    assert_eq!(
        inter.try_disconnect_port_at_ray(&store, PoseSource::StoreOnly, ray_at(in_a_102), false),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: f::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(0),
        })
    );

    // 6. s-905 HeldRefGrab: Texture2D -> ParamTexture succeeds; Material fails closed.
    let held_tex = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 20,
            component_id: 200,
            kind: ComponentKind::Texture2D,
        },
        source_slot_entity_id: None,
    };
    assert_eq!(
        inter.try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_at(Vec3::new(1.2, 1.0, 0.0)),
            held_tex,
            false,
        ),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 14,
            component_id: 104,
            field_id: f::SHADER_NODE_TEXTURE_REF,
            value: PropValue::ComponentRef(200),
        })
    );
    let held_mat = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 21,
            component_id: 201,
            kind: ComponentKind::Material,
        },
        source_slot_entity_id: None,
    };
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_at(Vec3::new(1.2, 1.0, 0.0)),
            held_mat,
            false,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ShaderExternalRef(
            ShaderExternalRefReject::TypeMismatch
        ))
    );

    // 7. Pack/Unpack toggle command for ShaderRoot (true -> false) and read_only fail-closed.
    assert_eq!(
        build_toggle_pack_unpack_command(&store, 10, false),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 10,
            component_id: 100,
            field_id: f::SHADER_ROOT_UNPACKED,
            value: PropValue::Bool(false),
        })
    );
    assert_eq!(build_toggle_pack_unpack_command(&store, 10, true), None);
}

#[test]
fn bidirectional_3d_wire_updates_dsl_and_text_diff_apply_preserves_3d_positions() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, true, &mut t);
    for row in [
        (
            11,
            101,
            "base_col",
            ShaderOp::ParamColor,
            ShaderValueType::Color,
            [0; 4],
            [1.0, 0.8, 0.6, 1.0],
            [0.0, 1.0, 0.0],
        ),
        (
            12,
            102,
            "emit_col",
            ShaderOp::ParamColor,
            ShaderValueType::Color,
            [0; 4],
            [0.1, 0.2, 0.3, 1.0],
            [0.0, 0.4, 0.0],
        ),
        (
            13,
            103,
            "surface",
            ShaderOp::SurfaceOut,
            ShaderValueType::SurfaceOutput,
            [101, 0, 0, 0],
            [0.0; 4],
            [0.8, 1.0, 0.0],
        ),
    ] {
        spawn_shader_node(&mut store, 10, row, &mut t);
    }

    let Some(dsl_before) = format_shader_root_dsl(&store, 10) else {
        panic!("initial DSL format returned None");
    };
    assert!(!dsl_before.contains("emission: emit_col"));

    // 1. Wire emit_col (102) -> surface.in_b (emission, slot 1) in 3D space.
    let mut inter = DualEditorInteraction::new();
    let out_102 = port_world_pos(pose([0.0, 0.4, 0.0]), data_output_port_local(1.0));
    let in_b_103 = port_world_pos(
        pose([0.8, 1.0, 0.0]),
        data_input_port_local(
            1,
            shader_op_port_layout(ShaderOp::SurfaceOut).data_inputs,
            1.0,
        ),
    );
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_102), None, false));
    let Some(DualEditorCommand::SetComponentField {
        component_id,
        field_id,
        value,
        ..
    }) = inter.end_wire_drag(&store, PoseSource::StoreOnly, ray_at(in_b_103), false)
    else {
        panic!("expected SetComponentField for emit_col -> surface.in_b");
    };
    t += 1;
    let _ = store.apply(CrdtOp::SetComponentProperty {
        component_id,
        prop_key: field_id,
        value,
        ts: ts(t),
    });

    // 2. Formatted Shader DSL reflects the new 3D wire immediately.
    let Some(dsl_after_wire) = format_shader_root_dsl(&store, 10) else {
        panic!("DSL format after 3D wire returned None");
    };
    assert!(dsl_after_wire.contains("emission: emit_col"));

    // 3. Apply a text DSL edit and confirm existing 3D positions remain intact.
    let edited_dsl = dsl_after_wire.replace("color(1, 0.8, 0.6, 1)", "color(0.2, 0.4, 0.6, 1)");
    let plan = match plan_shader_text_diff(&store, 10, &edited_dsl) {
        Ok(p) => p,
        Err(e) => panic!("plan_shader_text_diff failed: {e:?}"),
    };
    assert!(plan.phase_a_spawn.is_none());
    let batch = match plan.resolve_phase_b_ops(&[], &[]) {
        Ok(b) => b,
        Err(e) => panic!("resolve_phase_b_ops failed: {e:?}"),
    };
    for op in &batch {
        if let Some(alchemy_protocol::edit_op::Op::SetField(sf)) = &op.op {
            if let Some(spec) = alchemy_shared_sim::lookup_field_spec(sf.field_id) {
                if let Some(val) = spec.decode_and_validate(&sf.value) {
                    t += 1;
                    let _ = store.apply(CrdtOp::SetComponentProperty {
                        component_id: sf.component_id,
                        prop_key: sf.field_id,
                        value: val,
                        ts: ts(t),
                    });
                }
            }
        }
    }

    // 4. Existing node 3D poses are preserved after text Apply.
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    for (cid, expected) in [
        (101, Vec3::new(0.0, 1.0, 0.0)),
        (102, Vec3::new(0.0, 0.4, 0.0)),
        (103, Vec3::new(0.8, 1.0, 0.0)),
    ] {
        let Some(node) = extracted.nodes.iter().find(|n| n.component_id == cid) else {
            panic!("missing node {cid}");
        };
        assert!((node.pose.pos - expected).length() < 1e-4);
    }
}
