//! Unit tests for `s-1060` `FluxTool` spatial editing enhancements:
//! - 3D Bezier wire ray picking & one-action wire cutting
//! - Empty-space `Const` (Input) / `Display` (Output) auto-pull spawn & Phase A -> B wiring
//! - `HeldRefGrab` empty-space drop -> `ReadComponentField` / `DriveField` / `SetField` spawn
//! - Desktop (LMB/RMB/Alt modifier) and OpenXR (Trigger/Grip) arbitration non-conflict

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, DuplicateComponentMapping, EditCommit, EditOp, EditSpawnPrefab,
    SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::dual_ast::{
    FormulaInputPort, FormulaOp, FormulaRefSpawnMode, FormulaRefSpawnReject, FormulaValueType,
};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use glam::Vec3;

use super::{
    DualEditorCommand, DualEditorInteraction, DualEditorRejectReason, PendingPullWireConnect,
};
use crate::context_radial::HandSide;
use crate::dual_editor::arbitration::{
    arbitrate_desktop_lmb_with_flux, arbitrate_desktop_rmb_with_wire, arbitrate_xr_grip_with_wire,
    arbitrate_xr_trigger_with_flux, DesktopLmbTarget, DesktopRmbTarget, XrGripTarget,
    XrTriggerTarget,
};
use crate::dual_editor::extract::extract_unpacked_graph;
use crate::dual_editor::pick::pick_dual_editor_wire;
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, port_world_pos, PoseSource,
};
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

fn ts(l: u64) -> OpTimestamp {
    OpTimestamp::new(l, 1)
}

fn seed_wired_unpacked_graph() -> SceneStore {
    let mut store = SceneStore::new();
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

    let nodes = [
        (
            11u32,
            101u64,
            FormulaOp::Const,
            FormulaValueType::F32,
            0.0f32,
            1.0f32,
        ),
        (12, 102, FormulaOp::Add, FormulaValueType::F32, 0.6, 1.0),
        (
            13,
            103,
            FormulaOp::StateVar,
            FormulaValueType::Bool,
            0.0,
            1.6,
        ),
        (14, 104, FormulaOp::SetVar, FormulaValueType::Bool, 0.6, 1.6),
    ];
    for (eid, cid, op, vt, x, y) in nodes {
        assert!(store.seed_node(eid, Some(10)));
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::FormulaNode,
                ts: ts(3),
            })
            .is_success());
        for (k, v) in [
            (edit_field_id::FORMULA_NODE_OP, PropValue::U32(op as u32)),
            (
                edit_field_id::FORMULA_NODE_VALUE_TYPE,
                PropValue::U32(vt as u32),
            ),
        ] {
            assert!(store
                .apply_sparse(CrdtOp::SetComponentProperty {
                    component_id: cid,
                    prop_key: k,
                    value: v,
                    ts: ts(4),
                })
                .is_success());
        }
        for (axis, val) in [
            (edit_field_id::POS_X, x),
            (edit_field_id::POS_Y, y),
            (edit_field_id::POS_Z, 0.0),
        ] {
            assert!(store
                .apply_sparse(CrdtOp::SetProperty {
                    node: eid,
                    prop_key: axis,
                    value: PropValue::F32(val),
                    ts: ts(5),
                })
                .is_success());
        }
    }

    // Wire 101 (Const F32) -> 102 (Add F32).in_a
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 102,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(101),
            ts: ts(6),
        })
        .is_success());
    // Feedback edge: 104 (SetVar Bool) -> 103 (StateVar Bool)
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 104,
            prop_key: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            value: PropValue::ComponentRef(103),
            ts: ts(6),
        })
        .is_success());

    // External scene target entity 50 with Light + Button + FormulaNode.
    assert!(store.seed_node(50, None));
    for (cid, kind) in [
        (501u64, ComponentKind::Light),
        (502, ComponentKind::Button),
        (503, ComponentKind::FormulaNode),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: 50,
                component_id: cid,
                kind,
                ts: ts(7),
            })
            .is_success());
    }
    store
}

#[test]
fn bezier_wire_picking_and_one_action_cut_respect_locks_and_read_only() {
    let mut store = seed_wired_unpacked_graph();
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let Some(df_wire) = extracted
        .wires
        .iter()
        .find(|w| w.src_component_id == 101 && w.dst_component_id == 102)
    else {
        panic!("expected Dataflow wire 101 -> 102");
    };
    let mid = (df_wire.p0 + df_wire.p1 * 3.0 + df_wire.p2 * 3.0 + df_wire.p3) * 0.125;
    let ray_hit = Ray {
        origin: mid + Vec3::new(0.0, 0.0, 1.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let ray_miss = Ray {
        origin: Vec3::new(5.0, 5.0, 1.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };

    let Some(hit) = pick_dual_editor_wire(&store, PoseSource::StoreOnly, ray_hit, true, None)
    else {
        panic!("expected wire hit at Bezier midpoint");
    };
    assert_eq!(hit.src_component_id, 101);
    assert_eq!(hit.dst_component_id, 102);
    assert_eq!(hit.dst_port, FormulaInputPort::DataIn(0));
    assert!(pick_dual_editor_wire(&store, PoseSource::StoreOnly, ray_miss, true, None).is_none());
    assert!(pick_dual_editor_wire(&store, PoseSource::StoreOnly, ray_hit, false, None).is_none());

    let mut inter = DualEditorInteraction::new();
    // Read-only fails closed with local feedback.
    assert!(inter
        .try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_hit, true)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ReadOnly)
    );

    // Writable cut emits EditSetField clearing FORMULA_NODE_IN_A -> 0.
    let cmd = inter.try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_hit, false);
    assert_eq!(
        cmd,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(0),
        })
    );

    // Locked target entity fails closed with Locked feedback.
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            node: 12,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
            ts: ts(20),
        })
        .is_success());
    assert!(inter
        .try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_hit, false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::Locked)
    );
}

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
fn desktop_and_xr_arbitration_routes_wire_cut_and_input_pull_without_conflicts() {
    // Desktop RMB: FluxTool equipped + wire hit -> DualEditorCutWire; unequipped -> WorldGrab.
    assert_eq!(
        arbitrate_desktop_rmb_with_wire(true, true, false, false, false, true),
        DesktopRmbTarget::DualEditorCutWire
    );
    assert_eq!(
        arbitrate_desktop_rmb_with_wire(false, false, false, false, false, true),
        DesktopRmbTarget::WorldGrab
    );
    // Node body / input port still outrank wire hits.
    assert_eq!(
        arbitrate_desktop_rmb_with_wire(true, false, true, false, false, true),
        DesktopRmbTarget::DualEditorNodeMove
    );
    assert_eq!(
        arbitrate_desktop_rmb_with_wire(true, false, false, true, false, true),
        DesktopRmbTarget::DualEditorDisconnectPort
    );

    // Desktop LMB: Alt+LMB on wire with FluxTool -> DualEditorCutWire; DataIn with FluxTool -> DualEditorWireDrag.
    assert_eq!(
        arbitrate_desktop_lmb_with_flux(true, false, false, false, false, false, false, true, true),
        DesktopLmbTarget::DualEditorCutWire
    );
    assert_eq!(
        arbitrate_desktop_lmb_with_flux(true, false, false, false, true, false, true, false, false),
        DesktopLmbTarget::DualEditorWireDrag
    );
    assert_eq!(
        arbitrate_desktop_lmb_with_flux(
            false, false, false, false, true, false, true, false, false
        ),
        DesktopLmbTarget::PassThrough
    );
    // Existing HeldRefGrab apply on node still takes priority over wire/select.
    assert_eq!(
        arbitrate_desktop_lmb_with_flux(true, false, false, true, true, false, true, false, false),
        DesktopLmbTarget::DualEditorApplyHeldRef
    );

    // OpenXR Grip: FluxTool hand cuts wire; unequipped hand falls through to WorldGrab.
    assert_eq!(
        arbitrate_xr_grip_with_wire(
            false, None, true, true, false, false, true, false, false, false, false, false
        ),
        XrGripTarget::DualEditorCutWire(HandSide::Right)
    );
    assert_eq!(
        arbitrate_xr_grip_with_wire(
            false, None, false, true, false, false, true, false, false, false, false, false
        ),
        XrGripTarget::WorldGrab
    );

    // OpenXR Trigger: FluxTool hand on DataIn starts wire pull drag; unequipped passes through.
    assert_eq!(
        arbitrate_xr_trigger_with_flux(
            Some(HandSide::Left),
            true,
            false,
            false,
            false,
            true,
            false,
            true,
        ),
        XrTriggerTarget::DualEditorWireDrag(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_trigger_with_flux(
            Some(HandSide::Left),
            false,
            false,
            false,
            false,
            true,
            false,
            true,
        ),
        XrTriggerTarget::PassThrough
    );
}

#[test]
fn cut_feedback_wire_targets_specific_set_var_writer_and_respects_ancestor_lock() {
    let mut store = SceneStore::new();
    // Ancestor group entity above FormulaRoot (tests `is_entity_or_ancestor_locked`).
    assert!(store.seed_node(2, None));
    assert!(store.seed_node(1, Some(2)));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 1,
            component_id: 10,
            kind: ComponentKind::FormulaRoot,
            ts: ts(1),
        })
        .is_success());
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 10,
            prop_key: edit_field_id::FORMULA_ROOT_UNPACKED,
            value: PropValue::Bool(true),
            ts: ts(2),
        })
        .is_success());

    let nodes = [
        (11u32, 100u64, FormulaOp::StateVar, 0.0f32, 1.5f32, -2.0f32),
        (12, 101, FormulaOp::SetVar, -0.8, 2.0, -2.0),
        (13, 102, FormulaOp::SetVar, -0.8, 1.0, -2.0),
    ];
    let mut tick = 10u64;
    for (eid, cid, op, x, y, z) in nodes {
        assert!(store.seed_node(eid, Some(1)));
        for (prop_key, v) in [
            (edit_field_id::POS_X, x),
            (edit_field_id::POS_Y, y),
            (edit_field_id::POS_Z, z),
        ] {
            tick += 1;
            assert!(store
                .apply_sparse(CrdtOp::SetProperty {
                    node: eid,
                    prop_key,
                    value: PropValue::F32(v),
                    ts: ts(tick),
                })
                .is_success());
        }
        tick += 1;
        assert!(store
            .apply_sparse(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::FormulaNode,
                ts: ts(tick),
            })
            .is_success());
        tick += 1;
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: ts(tick),
            })
            .is_success());
        tick += 1;
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_VALUE_TYPE,
                value: PropValue::U32(FormulaValueType::F32 as u32),
                ts: ts(tick),
            })
            .is_success());
    }
    for writer_cid in [101u64, 102u64] {
        tick += 1;
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: writer_cid,
                prop_key: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
                value: PropValue::ComponentRef(100),
                ts: ts(tick),
            })
            .is_success());
    }

    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let wire_b = match extracted
        .wires
        .iter()
        .find(|w| w.src_component_id == 102 && w.dst_component_id == 100)
    {
        Some(w) => *w,
        None => panic!("expected feedback wire from SetVar B (102) to StateVar (100)"),
    };
    let mid_b = (wire_b.p0 + wire_b.p1 * 3.0 + wire_b.p2 * 3.0 + wire_b.p3) * 0.125;
    let ray_b = Ray {
        origin: Vec3::new(mid_b.x, mid_b.y, mid_b.z + 1.5),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };

    let mut editor = DualEditorInteraction::new();
    // Aiming at SetVar B's wire cuts SetVar B (cid 102), not SetVar A (cid 101).
    let cmd = editor.try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_b, false);
    assert_eq!(
        cmd,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 13,
            component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            value: PropValue::ComponentRef(0),
        })
    );

    // Locking intermediate ancestor entity 2 fails closed with Locked feedback.
    tick += 1;
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            node: 2,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
            ts: ts(tick),
        })
        .is_success());
    assert!(editor
        .try_cut_wire_at_ray(&store, PoseSource::StoreOnly, ray_b, false)
        .is_none());
    assert!(matches!(
        editor.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::Locked)
    ));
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
