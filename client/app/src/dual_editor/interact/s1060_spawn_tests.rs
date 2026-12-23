//! Unit tests for `s-1060` `FluxTool` pull-spawn and `HeldRefGrab` spatial drop node spawning:
//! - Empty-space `Const` (Input) / `Display` (Output) auto-pull spawn & Phase A -> B wiring
//! - `HeldRefGrab` empty-space drop -> `ReadComponentField` / `DriveField` / `SetField` spawn
//! - `pending_pull_wires` room leave / target despawn cleanup

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, DuplicateComponentMapping, EditCommit, EditOp, EditSpawnPrefab,
    SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::dual_ast::{FormulaRefSpawnMode, FormulaRefSpawnReject};
use alchemy_shared_sim::{ComponentKind, CrdtOp, PropValue, SceneStore};
use glam::Vec3;

use super::s1060_tests::{seed_wired_unpacked_graph, ts};
use super::{
    DualEditorCommand, DualEditorInteraction, DualEditorRejectReason, PendingPullWireConnect,
};
use crate::dual_editor::extract::extract_unpacked_graph;
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, port_world_pos, PoseSource,
};
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

#[test]
fn empty_space_pull_spawns_display_from_output_and_const_with_two_phase_wire_from_input() {
    let store = seed_wired_unpacked_graph();
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let Some(n_const) = extracted.nodes.iter().find(|n| n.component_id == 101) else {
        panic!("expected node 101");
    };
    let Some(n_add) = extracted.nodes.iter().find(|n| n.component_id == 102) else {
        panic!("expected node 102");
    };

    let out_pos = port_world_pos(n_const.pose, data_output_port_local(n_const.pose.scale));
    let out_ray = Ray {
        origin: out_pos + Vec3::new(0.0, 0.0, 1.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let empty_ray = Ray {
        origin: Vec3::new(-1.5, 2.5, 1.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };

    // 1. Drag from DataOut -> empty space -> 1-step atomic Display prefab wired to 101.
    let mut inter = DualEditorInteraction::new();
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        out_ray,
        None,
        false,
        true,
    ));
    let cmd_display =
        inter.end_wire_drag_with_pull(&store, PoseSource::StoreOnly, empty_ray, false, true);
    let Some(DualEditorCommand::SpawnFormulaNode {
        prefab,
        pending_wire,
    }) = cmd_display
    else {
        panic!("expected SpawnFormulaNode for Display pull");
    };
    assert_eq!(pending_wire, None);
    assert_eq!(prefab.parent_entity_id, 10);
    assert_eq!(prefab.nodes.len(), 1);
    assert_eq!(prefab.components.len(), 1);
    assert!(prefab.components[0]
        .props
        .iter()
        .any(|p| p.prop_key == edit_field_id::FORMULA_NODE_IN_A));

    // 2. Drag from DataIn(1) on Add(F32) -> empty space -> Phase A Const prefab + Phase B pending wire.
    let in_b_pos = port_world_pos(n_add.pose, data_input_port_local(1, 2, n_add.pose.scale));
    let in_b_ray = Ray {
        origin: in_b_pos + Vec3::new(0.0, 0.0, 1.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        in_b_ray,
        None,
        false,
        true,
    ));
    let cmd_const =
        inter.end_wire_drag_with_pull(&store, PoseSource::StoreOnly, empty_ray, false, true);
    let Some(DualEditorCommand::SpawnFormulaNode {
        prefab: const_prefab,
        pending_wire: Some(pending),
    }) = cmd_const
    else {
        panic!("expected SpawnFormulaNode with pending wire for Const pull");
    };
    assert_eq!(const_prefab.parent_entity_id, 10);
    assert_eq!(
        pending,
        PendingPullWireConnect {
            local_component_id: 1,
            target_entity_id: 12,
            target_component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_B,
        }
    );

    // Register Phase A op_id and resolve host EditCommit with component_remap -> Phase B SetComponentField.
    inter.register_pending_pull_wire(77, pending);
    let commit = EditCommit {
        op_id: 77,
        accepted: true,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(EditSpawnPrefab {
                component_remap: vec![DuplicateComponentMapping {
                    old_component_id: 1,
                    new_component_id: 9001,
                }],
                ..Default::default()
            })),
        }],
        ..Default::default()
    };
    assert_eq!(
        inter.resolve_pending_pull_wire_commit(&commit),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_B,
            value: PropValue::ComponentRef(9001),
        })
    );

    // 3. Reverse drag from DataIn(1) onto DataOut(101) connects directly without pull-spawn.
    assert!(inter.begin_wire_drag_or_pull(
        &store,
        PoseSource::StoreOnly,
        in_b_ray,
        None,
        false,
        true,
    ));
    let cmd_connect =
        inter.end_wire_drag_with_pull(&store, PoseSource::StoreOnly, out_ray, false, true);
    assert_eq!(
        cmd_connect,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_B,
            value: PropValue::ComponentRef(101),
        })
    );
}

#[test]
fn held_ref_grab_spatial_drop_spawns_source_drive_write_and_rejects_locked_read_only_and_logic() {
    let mut store = seed_wired_unpacked_graph();
    let mut inter = DualEditorInteraction::new();
    let ray = Ray {
        origin: Vec3::new(0.0, 1.5, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let light_held = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 50,
            component_id: 501,
            kind: ComponentKind::Light,
        },
        source_slot_entity_id: None,
    };

    // Source / Drive / Write modes with packing root 10 spawn 1 child FormulaNode under root 10.
    for mode in [
        FormulaRefSpawnMode::Source,
        FormulaRefSpawnMode::Drive,
        FormulaRefSpawnMode::Write,
    ] {
        let cmd = inter.try_spawn_ref_node_at_ray(
            &store,
            ray,
            light_held,
            Some(edit_field_id::LIGHT_RANGE),
            mode,
            Some(10),
            false,
        );
        let Some(DualEditorCommand::SpawnFormulaNode {
            prefab,
            pending_wire,
        }) = cmd
        else {
            panic!("expected SpawnFormulaNode for mode {mode:?}");
        };
        assert_eq!(pending_wire, None);
        assert_eq!(prefab.parent_entity_id, 10);
        assert_eq!(prefab.nodes.len(), 1);
    }

    // Without packing root, atomically spawns FormulaRoot + child FormulaNode (2 nodes).
    let Some(DualEditorCommand::SpawnFormulaNode { prefab, .. }) = inter.try_spawn_ref_node_at_ray(
        &store,
        ray,
        light_held,
        Some(edit_field_id::LIGHT_RANGE),
        FormulaRefSpawnMode::Source,
        None,
        false,
    ) else {
        panic!("expected 2-node SpawnFormulaNode when packing root is None");
    };
    assert_eq!(prefab.parent_entity_id, 0);
    assert_eq!(prefab.nodes.len(), 2);

    // Read-only fails closed with feedback.
    assert!(inter
        .try_spawn_ref_node_at_ray(
            &store,
            ray,
            light_held,
            None,
            FormulaRefSpawnMode::Source,
            Some(10),
            true,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ReadOnly)
    );

    // Logic role component fails closed with SelfRewriteForbidden feedback.
    let logic_held = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 50,
            component_id: 503,
            kind: ComponentKind::FormulaNode,
        },
        source_slot_entity_id: None,
    };
    assert!(inter
        .try_spawn_ref_node_at_ray(
            &store,
            ray,
            logic_held,
            None,
            FormulaRefSpawnMode::Drive,
            Some(10),
            false,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::RefSpawn(
            FormulaRefSpawnReject::SelfRewriteForbidden
        ))
    );

    // Locked target entity fails closed with Locked feedback.
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            node: 50,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
            ts: ts(30),
        })
        .is_success());
    assert!(inter
        .try_spawn_ref_node_at_ray(
            &store,
            ray,
            light_held,
            None,
            FormulaRefSpawnMode::Drive,
            Some(10),
            false,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::Locked)
    );
}

#[test]
fn pending_pull_wires_cleared_on_room_leave_or_target_despawn() {
    let mut store = SceneStore::new();
    assert!(store.seed_node(11, None));

    let mut editor = DualEditorInteraction::new();
    editor.register_pending_pull_wire(
        55,
        PendingPullWireConnect {
            local_component_id: 0x8000_0001,
            target_entity_id: 11,
            target_component_id: 101,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
        },
    );
    // Live target stays registered.
    editor.sync_from_scene(&store);

    // Empty scene (room leave/switch) clears pending entries so reused op_id cannot misfire.
    let empty = SceneStore::new();
    editor.sync_from_scene(&empty);
    let commit = EditCommit {
        op_id: 55,
        accepted: true,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(EditSpawnPrefab {
                component_remap: vec![DuplicateComponentMapping {
                    old_component_id: 0x8000_0001,
                    new_component_id: 999,
                }],
                ..Default::default()
            })),
        }],
        ..Default::default()
    };
    assert!(editor.resolve_pending_pull_wire_commit(&commit).is_none());
}
