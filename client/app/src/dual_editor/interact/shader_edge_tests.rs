//! Edge-case spatial interaction tests for `ShaderNode` in `dual_editor/interact`:
//! cross-domain (`Formula <-> Shader`) rejection, cross-`ShaderRoot` `DifferentRoot` rejection,
//! reverse drag (`DataIn -> DataOut`), 3D Bezier wire cut (`try_cut_wire_at_ray`),
//! `read_only` / `SCENE_FLAG_LOCKED` guards, and `PreviewWire.domain` alignment (s-1052).

use alchemy_protocol::{edit_field_id as f, shader_mode, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::dual_ast::{FormulaConnectReject, FormulaOp, FormulaValueType};
use alchemy_shared_sim::shader_ast::{ShaderConnectReject, ShaderOp, ShaderValueType};
use alchemy_shared_sim::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};
use glam::{Quat, Vec3};

use super::{DualEditorCommand, DualEditorInteraction, DualEditorRejectReason};
use crate::dual_editor::colors::{shader_op_port_layout, DualNodeDomain};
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

fn spawn_shader_root(store: &mut SceneStore, eid: EntityId, cid: ComponentId, t: &mut u64) {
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
        kind: ComponentKind::ShaderRoot,
        ts: ts(*t),
    });
    for (prop_key, value) in [
        (f::SHADER_ROOT_MODE, PropValue::U32(shader_mode::DUAL_AST)),
        (f::SHADER_ROOT_UNPACKED, PropValue::Bool(true)),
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

#[allow(clippy::too_many_arguments)]
fn spawn_shader_node(
    store: &mut SceneStore,
    root_eid: EntityId,
    eid: EntityId,
    cid: ComponentId,
    op: ShaderOp,
    vt: ShaderValueType,
    inputs: [ComponentId; 4],
    pos: [f32; 3],
    t: &mut u64,
) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: eid,
        parent: Some(root_eid),
        ts: ts(*t),
    });
    for (prop_key, value) in [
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

fn spawn_formula_root_and_node(store: &mut SceneStore, t: &mut u64) {
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: 50,
        parent: None,
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: 50,
        component_id: 500,
        kind: ComponentKind::FormulaRoot,
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::SetComponentProperty {
        component_id: 500,
        prop_key: f::FORMULA_ROOT_UNPACKED,
        value: PropValue::Bool(true),
        ts: ts(*t),
    });
    *t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: 51,
        parent: Some(50),
        ts: ts(*t),
    });
    for (prop_key, value) in [
        (f::POS_X, PropValue::F32(0.0)),
        (f::POS_Y, PropValue::F32(2.0)),
        (f::POS_Z, PropValue::F32(0.0)),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetProperty {
            node: 51,
            prop_key,
            value,
            ts: ts(*t),
        });
    }
    *t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: 51,
        component_id: 501,
        kind: ComponentKind::FormulaNode,
        ts: ts(*t),
    });
    for (prop_key, value) in [
        (f::FORMULA_NODE_OP, PropValue::U32(FormulaOp::Const as u32)),
        (
            f::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(FormulaValueType::F32 as u32),
        ),
    ] {
        *t += 1;
        let _ = store.apply(CrdtOp::SetComponentProperty {
            component_id: 501,
            prop_key,
            value,
            ts: ts(*t),
        });
    }
}

#[test]
fn cross_domain_cross_root_reverse_drag_and_wire_cut() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, &mut t);
    spawn_shader_root(&mut store, 20, 200, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
        [0.0, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        ShaderOp::Add,
        ShaderValueType::Float,
        [101, 0, 0, 0],
        [0.8, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        20,
        21,
        201,
        ShaderOp::Add,
        ShaderValueType::Float,
        [0; 4],
        [0.8, 0.2, 0.0],
        &mut t,
    );
    spawn_formula_root_and_node(&mut store, &mut t);

    let add_in = shader_op_port_layout(ShaderOp::Add).data_inputs;
    let out_s101 = port_world_pos(pose([0.0, 1.0, 0.0]), data_output_port_local(1.0));
    let in_b_s102 = port_world_pos(pose([0.8, 1.0, 0.0]), data_input_port_local(1, add_in, 1.0));
    let in_a_s201 = port_world_pos(pose([0.8, 0.2, 0.0]), data_input_port_local(0, add_in, 1.0));
    let out_f501 = port_world_pos(pose([0.0, 2.0, 0.0]), data_output_port_local(1.0));

    let mut inter = DualEditorInteraction::new();

    // 1. Cross-ShaderRoot forward & reverse drags return DifferentRoot.
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_s101), None, false));
    assert_eq!(
        inter.preview_wire().map(|pw| pw.domain),
        Some(DualNodeDomain::Shader)
    );
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_at(in_a_s201), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::ShaderConnect(
            ShaderConnectReject::DifferentRoot
        ))
    );
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        ray_at(in_a_s201),
        None,
        false,
        true,
    ));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_s101), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::ShaderConnect(
            ShaderConnectReject::DifferentRoot
        ))
    );

    // 2. Cross-domain (Formula -> Shader and Shader -> Formula) rejected fail-closed.
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_f501), None, false));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_at(in_b_s102), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::Connect(
            FormulaConnectReject::DifferentRoot
        ))
    );
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        ray_at(in_b_s102),
        None,
        false,
        true,
    ));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_f501), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::ShaderConnect(
            ShaderConnectReject::DifferentRoot
        ))
    );

    // 3. Reverse drag (DataIn -> DataOut) within the same ShaderRoot succeeds.
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        ray_at(in_b_s102),
        None,
        false,
        true,
    ));
    assert_eq!(
        inter.end_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_s101), false),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: f::SHADER_NODE_IN_B,
            value: PropValue::ComponentRef(101),
        })
    );

    // 4. 3D Bezier wire cut on existing Shader wire (101 -> 102.in_a).
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let Some(w) = extracted
        .wires
        .iter()
        .find(|w| w.src_component_id == 101 && w.dst_component_id == 102)
    else {
        panic!("missing shader wire 101 -> 102");
    };
    let mid = 0.125 * w.p0 + 0.375 * w.p1 + 0.375 * w.p2 + 0.125 * w.p3;
    assert_eq!(
        inter.try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_at(mid), false),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: f::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(0),
        })
    );
}

#[test]
fn read_only_and_locked_guards_fail_closed_for_shader_ops() {
    let mut store = SceneStore::new();
    let mut t = 0;
    spawn_shader_root(&mut store, 10, 100, &mut t);
    spawn_shader_node(
        &mut store,
        10,
        11,
        101,
        ShaderOp::Const,
        ShaderValueType::Float,
        [0; 4],
        [0.0, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        12,
        102,
        ShaderOp::Add,
        ShaderValueType::Float,
        [101, 0, 0, 0],
        [0.8, 1.0, 0.0],
        &mut t,
    );
    spawn_shader_node(
        &mut store,
        10,
        13,
        103,
        ShaderOp::ParamTexture,
        ShaderValueType::Texture2D,
        [0; 4],
        [1.6, 1.0, 0.0],
        &mut t,
    );
    t += 1;
    let _ = store.apply(CrdtOp::SpawnNode {
        node: 30,
        parent: None,
        ts: ts(t),
    });
    t += 1;
    let _ = store.apply(CrdtOp::AttachComponent {
        owner: 30,
        component_id: 300,
        kind: ComponentKind::Texture2D,
        ts: ts(t),
    });

    let out_101 = port_world_pos(pose([0.0, 1.0, 0.0]), data_output_port_local(1.0));
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let Some(w) = extracted.wires.first() else {
        panic!("missing wire");
    };
    let wire_mid = 0.125 * w.p0 + 0.375 * w.p1 + 0.375 * w.p2 + 0.125 * w.p3;
    let held_tex = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 30,
            component_id: 300,
            kind: ComponentKind::Texture2D,
        },
        source_slot_entity_id: None,
    };

    let mut inter = DualEditorInteraction::new();

    // read_only = true blocks move, wire drag, wire cut, and HeldRefGrab.
    assert!(!inter.begin_node_move(
        &store,
        PoseSource::StoreOnly,
        ray_at(Vec3::new(0.0, 1.0, 0.0)),
        None,
        true,
    ));
    assert!(!inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_101), None, true));
    assert!(inter
        .try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_at(wire_mid), true)
        .is_none());
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_at(Vec3::new(1.6, 1.0, 0.0)),
            held_tex,
            true,
        )
        .is_none());

    // Lock ShaderRoot (10) -> move, wire commit, wire cut, and HeldRefGrab all fail closed with Locked.
    t += 1;
    let _ = store.apply(CrdtOp::SetProperty {
        node: 10,
        prop_key: f::FLAGS,
        value: PropValue::U32(SCENE_FLAG_LOCKED),
        ts: ts(t),
    });
    assert!(!inter.begin_node_move(
        &store,
        PoseSource::StoreOnly,
        ray_at(Vec3::new(0.0, 1.0, 0.0)),
        None,
        false,
    ));
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::Locked)
    );
    assert!(!inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_at(out_101), None, false));
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::Locked)
    );
    assert!(inter
        .try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_at(wire_mid), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::Locked)
    );
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_at(Vec3::new(1.6, 1.0, 0.0)),
            held_tex,
            false,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|fb| fb.reason),
        Some(DualEditorRejectReason::Locked)
    );
}
