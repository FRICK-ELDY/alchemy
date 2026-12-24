//! Unit tests for `FluxTool` Shader wire cut, `Const` input pull-spawn, and `Texture2D`
//! `HeldRefGrab` -> `ParamTexture` spawn (s-1063).

use alchemy_protocol::{
    edit_field_id as fid, edit_op::Op, DuplicateComponentMapping, EditCommit, EditOp,
    EditSpawnPrefab,
};
use alchemy_shared_sim::dual_ast::FormulaRefSpawnMode;
use alchemy_shared_sim::shader_ast::{
    ShaderExternalRefReject, ShaderOp, ShaderPullSpawnReject, ShaderValueType,
};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use glam::Vec3;

use super::{DualEditorCommand, DualEditorInteraction, DualEditorRejectReason};
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, port_world_pos, PoseSource,
};
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

fn ray_to(target: Vec3) -> Ray {
    Ray {
        origin: target + Vec3::new(0.0, 0.0, 1.0),
        dir: Vec3::NEG_Z,
    }
}

fn seed_shader_scene() -> SceneStore {
    let mut store = SceneStore::new();
    let ts = OpTimestamp::new(1, 1);

    // Unpacked ShaderRoot (eid=10, cid=100)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        node: 10,
        parent: None,
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        component_id: 100,
        owner: 10,
        kind: ComponentKind::ShaderRoot,
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 100,
        prop_key: fid::SHADER_ROOT_UNPACKED,
        value: PropValue::Bool(true),
        ts,
    });

    // ShaderNode 1: Const(Float) at x=0.0 (eid=11, cid=101)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        node: 11,
        parent: Some(10),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        component_id: 101,
        owner: 11,
        kind: ComponentKind::ShaderNode,
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 101,
        prop_key: fid::SHADER_NODE_OP,
        value: PropValue::U32(ShaderOp::Const as u32),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 101,
        prop_key: fid::SHADER_NODE_VALUE_TYPE,
        value: PropValue::U32(ShaderValueType::Float as u32),
        ts,
    });

    // ShaderNode 2: Add(Float) at x=0.8 (eid=12, cid=102), wired IN_A <- 101
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        node: 12,
        parent: Some(10),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetProperty {
        node: 12,
        prop_key: fid::POS_X,
        value: PropValue::F32(0.8),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        component_id: 102,
        owner: 12,
        kind: ComponentKind::ShaderNode,
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: fid::SHADER_NODE_OP,
        value: PropValue::U32(ShaderOp::Add as u32),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: fid::SHADER_NODE_VALUE_TYPE,
        value: PropValue::U32(ShaderValueType::Float as u32),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 102,
        prop_key: fid::SHADER_NODE_IN_A,
        value: PropValue::ComponentRef(101),
        ts,
    });

    // ShaderNode 3: SampleTex2D at y=0.6 (eid=13, cid=103)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        node: 13,
        parent: Some(10),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetProperty {
        node: 13,
        prop_key: fid::POS_Y,
        value: PropValue::F32(0.6),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        component_id: 103,
        owner: 13,
        kind: ComponentKind::ShaderNode,
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 103,
        prop_key: fid::SHADER_NODE_OP,
        value: PropValue::U32(ShaderOp::SampleTex2D as u32),
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: 103,
        prop_key: fid::SHADER_NODE_VALUE_TYPE,
        value: PropValue::U32(ShaderValueType::Vec4 as u32),
        ts,
    });

    // Live Texture2D component on entity 20 (cid=200) + non-texture MeshRenderer (cid=201)
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        node: 20,
        parent: None,
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        component_id: 200,
        owner: 20,
        kind: ComponentKind::Texture2D,
        ts,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        component_id: 201,
        owner: 20,
        kind: ComponentKind::MeshRenderer,
        ts,
    });

    store
}

#[test]
fn shader_wire_cut_clears_input_ref() {
    let store = seed_shader_scene();
    let mut inter = DualEditorInteraction::new();
    let (_, extracted) = crate::dual_editor::extract::extract_unpacked_graph_with_override(
        &store,
        PoseSource::StoreOnly,
        None,
    );
    let Some(wire) = extracted
        .wires
        .iter()
        .find(|w| w.src_component_id == 101 && w.dst_component_id == 102)
    else {
        panic!("expected Shader wire 101 -> 102");
    };
    let mid = wire.p0 * 0.125 + wire.p1 * 0.375 + wire.p2 * 0.375 + wire.p3 * 0.125;
    let cmd = inter.try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_to(mid), false);
    assert_eq!(
        cmd,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: fid::SHADER_NODE_IN_A,
            value: PropValue::ComponentRef(0),
        })
    );
}

#[test]
fn shader_input_pull_spawns_const_and_resolves_phase_b_wire() {
    let store = seed_shader_scene();
    let mut inter = DualEditorInteraction::new();
    let (_, extracted) = crate::dual_editor::extract::extract_unpacked_graph_with_override(
        &store,
        PoseSource::StoreOnly,
        None,
    );
    let Some(add_node) = extracted.nodes.iter().find(|n| n.component_id == 102) else {
        panic!("Add ShaderNode 102 must be extracted");
    };
    let in_b_pos = port_world_pos(
        add_node.pose,
        data_input_port_local(1, add_node.port_layout.data_inputs, add_node.pose.scale),
    );

    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        ray_to(in_b_pos),
        None,
        false,
        true,
    ));
    let empty_ray = Ray {
        origin: Vec3::new(0.4, -0.5, 1.0),
        dir: Vec3::NEG_Z,
    };
    let Some(DualEditorCommand::SpawnFormulaNode {
        prefab,
        pending_wire: Some(pending),
    }) = inter.end_wire_drag_with_pull(&store, PoseSource::StoreOnly, empty_ray, false, true)
    else {
        panic!("pulling Shader Add IN_B into empty space must emit Phase A prefab + pending wire");
    };
    assert_eq!(prefab.parent_entity_id, 10);
    assert_eq!(
        prefab.components[0].component_kind,
        ComponentKind::ShaderNode.as_u16() as u32
    );
    assert_eq!(pending.target_entity_id, 12);
    assert_eq!(pending.target_component_id, 102);
    assert_eq!(pending.field_id, fid::SHADER_NODE_IN_B);

    // Phase B: host EditCommit remaps local_component_id=1 -> 901.
    inter.register_pending_pull_wire(77, pending);
    let commit = EditCommit {
        op_id: 77,
        accepted: true,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(EditSpawnPrefab {
                component_remap: vec![DuplicateComponentMapping {
                    old_component_id: 1,
                    new_component_id: 901,
                }],
                ..Default::default()
            })),
        }],
        ..Default::default()
    };
    let phase_b = inter.resolve_pending_pull_wire_commit(&commit);
    assert_eq!(
        phase_b,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: fid::SHADER_NODE_IN_B,
            value: PropValue::ComponentRef(901),
        })
    );
}

#[test]
fn shader_pull_fails_closed_for_texture2d_port_and_output_pull() {
    let store = seed_shader_scene();
    let mut inter = DualEditorInteraction::new();
    let (_, extracted) = crate::dual_editor::extract::extract_unpacked_graph_with_override(
        &store,
        PoseSource::StoreOnly,
        None,
    );
    let Some(sample_node) = extracted.nodes.iter().find(|n| n.component_id == 103) else {
        panic!("SampleTex2D 103 must be extracted");
    };
    let tex_in_pos = port_world_pos(
        sample_node.pose,
        data_input_port_local(
            0,
            sample_node.port_layout.data_inputs,
            sample_node.pose.scale,
        ),
    );
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        ray_to(tex_in_pos),
        None,
        false,
        true,
    ));
    let empty_ray = Ray {
        origin: Vec3::new(-0.5, 0.6, 1.0),
        dir: Vec3::NEG_Z,
    };
    assert!(inter
        .end_wire_drag_with_pull(&store, PoseSource::StoreOnly, empty_ray, false, true)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ShaderPullSpawn(
            ShaderPullSpawnReject::InvalidPortType
        ))
    );

    // Pulling Shader output port into empty space fails closed (no Shader Display node).
    let out_pos = port_world_pos(
        sample_node.pose,
        data_output_port_local(sample_node.pose.scale),
    );
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        ray_to(out_pos),
        None,
        false,
        true,
    ));
    assert!(inter
        .end_wire_drag_with_pull(&store, PoseSource::StoreOnly, empty_ray, false, true)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ShaderPullSpawn(
            ShaderPullSpawnReject::UnsupportedPort
        ))
    );
}

#[test]
fn shader_texture_ref_grab_spawns_param_texture_and_rejects_non_texture() {
    let store = seed_shader_scene();
    let mut inter = DualEditorInteraction::new();
    let ray = Ray {
        origin: Vec3::new(0.0, 1.2, 1.0),
        dir: Vec3::NEG_Z,
    };
    let tex_grab = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 20,
            component_id: 200,
            kind: ComponentKind::Texture2D,
        },
        source_slot_entity_id: Some(20),
    };

    let Some(DualEditorCommand::SpawnFormulaNode {
        prefab,
        pending_wire: None,
    }) = inter.try_spawn_ref_node_at_ray(
        &store,
        ray,
        tex_grab,
        None,
        FormulaRefSpawnMode::Source,
        Some(10),
        false,
    )
    else {
        panic!("Texture2D grab drop under ShaderRoot must spawn ParamTexture prefab");
    };
    assert_eq!(prefab.parent_entity_id, 10);
    assert_eq!(prefab.nodes.len(), 1);
    assert_eq!(prefab.components.len(), 1);
    assert_eq!(
        prefab.components[0].component_kind,
        ComponentKind::ShaderNode.as_u16() as u32
    );
    assert!(prefab.components[0]
        .props
        .iter()
        .any(|p| p.prop_key == fid::SHADER_NODE_TEXTURE_REF));

    // Non-Texture2D ref under ShaderRoot fails closed (does not spawn FormulaRoot).
    let mesh_grab = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 20,
            component_id: 201,
            kind: ComponentKind::MeshRenderer,
        },
        source_slot_entity_id: Some(20),
    };
    assert!(inter
        .try_spawn_ref_node_at_ray(
            &store,
            ray,
            mesh_grab,
            None,
            FormulaRefSpawnMode::Source,
            Some(10),
            false,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ShaderExternalRef(
            ShaderExternalRefReject::TypeMismatch
        ))
    );
}
