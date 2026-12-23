//! Unit tests for `dual_editor` spatial picking, node move, port wiring, `s-905` `HeldRefGrab`,
//! Pack/Unpack roundtrip, and Desktop/OpenXR input arbitration (s-914).

use alchemy_protocol::{edit_field_id, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::dual_ast::{
    FormulaConnectReject, FormulaExternalRefReject, FormulaOp, FormulaValueType,
};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use glam::Vec3;

use super::{
    build_node_move_pos_batch_ops, build_toggle_pack_unpack_command, DualEditorCommand,
    DualEditorInteraction, DualEditorRejectReason,
};
use crate::context_radial::HandSide;
use crate::dual_editor::arbitration::{
    arbitrate_desktop_lmb, arbitrate_desktop_rmb, arbitrate_xr_grip, arbitrate_xr_trigger,
    dual_editor_suppresses_world_grab, DesktopLmbTarget, DesktopRmbTarget, XrGripTarget,
    XrTriggerTarget,
};
use crate::dual_editor::extract::extract_unpacked_graph;
use crate::dual_editor::pack::DualEditorPacker;
use crate::dual_editor::pick::{pick_dual_editor, DualEditorHitKind, DualEditorPort};
use crate::dual_editor::pose::{
    data_input_port_local, data_output_port_local, impulse_input_port_local,
    impulse_output_port_local, port_world_pos, PoseSource,
};
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

fn ts(l: u64) -> OpTimestamp {
    OpTimestamp::new(l, 1)
}

fn seed_unpacked_graph() -> SceneStore {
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
        (13, 103, FormulaOp::Const, FormulaValueType::Bool, 1.2, 1.0),
        (
            14,
            104,
            FormulaOp::StateVar,
            FormulaValueType::Bool,
            0.0,
            1.5,
        ),
        (15, 105, FormulaOp::SetVar, FormulaValueType::Bool, 0.6, 1.5),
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
        for (k, v) in [
            (edit_field_id::POS_X, PropValue::F32(x)),
            (edit_field_id::POS_Y, PropValue::F32(y)),
            (edit_field_id::POS_Z, PropValue::F32(0.0)),
        ] {
            assert!(store
                .apply_sparse(CrdtOp::SetProperty {
                    node: eid,
                    prop_key: k,
                    value: v,
                    ts: ts(5),
                })
                .is_success());
        }
    }
    store
}

fn ray_to(target: Vec3) -> Ray {
    let origin = target + Vec3::new(0.0, 0.0, 1.5);
    Ray {
        origin,
        dir: (target - origin).normalize(),
    }
}

#[test]
fn node_move_preview_and_3_axis_pos_batch_commit() {
    let mut store = seed_unpacked_graph();
    // Connect 101 -> 102 so we also verify existing wires follow the dragged node live.
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 102,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(101),
            ts: ts(6),
        })
        .is_success());
    let mut inter = DualEditorInteraction::new();
    let mut packer = DualEditorPacker::new();

    // Aim directly at node 11 center (0.0, 1.0, 0.0).
    let start_ray = ray_to(Vec3::new(0.0, 1.0, 0.0));
    assert!(inter.begin_node_move(&store, PoseSource::StoreOnly, start_ray, None, false));
    assert!(inter.is_active());

    // Move ray to (0.35, 1.25, 0.15) -> local volatile preview updates without mutating SceneStore.
    let moved_ray = Ray {
        origin: Vec3::new(0.35, 1.25, 1.65),
        dir: Vec3::NEG_Z,
    };
    inter.update_node_move(moved_ray);
    let Some((ov_eid, ov_pos)) = inter.preview_node_override() else {
        panic!("expected preview override");
    };
    assert_eq!(ov_eid, 11);
    assert!((ov_pos.x - 0.35).abs() < 1e-3);
    assert!((ov_pos.y - 1.25).abs() < 1e-3);

    // Live pack with interaction must apply override before wire synthesis so connected wire follows.
    let r_drag = packer.sync_with_interaction(&store, PoseSource::StoreOnly, Some(&inter));
    assert!(r_drag.repacked);
    assert!(r_drag.wire_instances > 0);

    // Release emits 1 CommitNodeMove (world-space POS_X/Y/Z) -> at most 3 CAS ops in 1 EditProposal.
    let Some(DualEditorCommand::CommitNodeMove {
        entity_id,
        before_world_pos,
        after_world_pos,
    }) = inter.end_node_move(&store)
    else {
        panic!("expected CommitNodeMove");
    };
    assert_eq!(entity_id, 11);
    assert!((before_world_pos[0] - 0.0).abs() < 1e-3);
    assert!((before_world_pos[1] - 1.0).abs() < 1e-3);
    assert!((after_world_pos[0] - 0.35).abs() < 1e-3);
    assert!((after_world_pos[1] - 1.25).abs() < 1e-3);
    let ops = build_node_move_pos_batch_ops(entity_id, before_world_pos, after_world_pos);
    assert_eq!(ops.len(), 3, "all 3 axes moved -> 3 POS ops in 1 batch");
    assert!(!inter.is_active());
}

#[test]
fn port_wire_drag_accepts_valid_and_feedback_rejects_mismatch_self_and_cycle_and_disconnects() {
    let mut store = seed_unpacked_graph();
    let extracted = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let pose_of = |cid: u64| {
        extracted
            .nodes
            .iter()
            .find(|n| n.component_id == cid)
            .map(|n| n.pose)
    };
    let (Some(p101), Some(p102), Some(p103), Some(p104), Some(p105)) = (
        pose_of(101),
        pose_of(102),
        pose_of(103),
        pose_of(104),
        pose_of(105),
    ) else {
        panic!("missing expected nodes");
    };

    let mut inter = DualEditorInteraction::new();

    // 1) Valid F32 DataOut (101) -> Add DataIn(0) (102).
    let src_pt = port_world_pos(p101, data_output_port_local(p101.scale));
    let dst_pt = port_world_pos(p102, data_input_port_local(0, 2, p102.scale));
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_to(src_pt), None, false));
    assert!(inter.preview_wire().is_some());
    let cmd = inter.end_wire_drag(&store, PoseSource::StoreOnly, ray_to(dst_pt), false);
    assert_eq!(
        cmd,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(101),
        })
    );

    // Apply 101 -> 102 to store and test disconnect on DataIn(0).
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id: 102,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(101),
            ts: ts(10),
        })
        .is_success());
    let disconn =
        inter.try_disconnect_port_at_ray(&store, PoseSource::StoreOnly, ray_to(dst_pt), false);
    assert_eq!(
        disconn,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 12,
            component_id: 102,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(0),
        })
    );

    // 2) Type mismatch: Bool (103) -> Add(F32) DataIn(1) (102) fails closed with local feedback.
    let src_bool = port_world_pos(p103, data_output_port_local(p103.scale));
    let dst_in_b = port_world_pos(p102, data_input_port_local(1, 2, p102.scale));
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_to(src_bool), None, false));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_to(dst_in_b), false)
        .is_none());
    assert!(matches!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::Connect(
            FormulaConnectReject::TypeMismatch { .. }
        ))
    ));

    // 3) Self-connection: 102 DataOut -> 102 DataIn(1) fails closed and renders feedback marker.
    let src_102 = port_world_pos(p102, data_output_port_local(p102.scale));
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_to(src_102), None, false));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_to(dst_in_b), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::Connect(
            FormulaConnectReject::SelfConnection
        ))
    );
    let mut packer = DualEditorPacker::new();
    let r_base = packer.sync_with_interaction(&store, PoseSource::StoreOnly, None);
    let r_fb = packer.sync_with_interaction(&store, PoseSource::StoreOnly, Some(&inter));
    assert!(
        r_fb.card_instances > r_base.card_instances,
        "rejection feedback must emit a visual warning marker instance"
    );

    // 3b) Dataflow cycle: add node 16 (comp 106, Add F32), wire 102 -> 106, then dragging
    // 106 DataOut -> 102 DataIn(1) must be rejected with CycleDetected.
    assert!(store.seed_node(16, Some(10)));
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            owner: 16,
            component_id: 106,
            kind: ComponentKind::FormulaNode,
            ts: ts(11),
        })
        .is_success());
    for (k, v) in [
        (edit_field_id::POS_X, PropValue::F32(1.2)),
        (edit_field_id::POS_Y, PropValue::F32(1.6)),
        (edit_field_id::POS_Z, PropValue::F32(0.0)),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::SetProperty {
                node: 16,
                prop_key: k,
                value: v,
                ts: ts(12),
            })
            .is_success());
    }
    for (k, v) in [
        (
            edit_field_id::FORMULA_NODE_OP,
            PropValue::U32(FormulaOp::Add as u32),
        ),
        (
            edit_field_id::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(FormulaValueType::F32 as u32),
        ),
        (
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(102),
        ),
    ] {
        assert!(store
            .apply_sparse(CrdtOp::SetComponentProperty {
                component_id: 106,
                prop_key: k,
                value: v,
                ts: ts(12),
            })
            .is_success());
    }
    let extracted2 = extract_unpacked_graph(&store, PoseSource::StoreOnly);
    let Some(p106) = extracted2
        .nodes
        .iter()
        .find(|n| n.component_id == 106)
        .map(|n| n.pose)
    else {
        panic!("expected node 106");
    };
    let src_106 = port_world_pos(p106, data_output_port_local(p106.scale));
    assert!(inter.begin_wire_drag(&store, PoseSource::StoreOnly, ray_to(src_106), None, false));
    assert!(inter
        .end_wire_drag(&store, PoseSource::StoreOnly, ray_to(dst_in_b), false)
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::Connect(
            FormulaConnectReject::CycleDetected
        ))
    );

    // 4) Feedback edge: SetVar (105 ImpulseOut) -> StateVar (104 ImpulseIn) accepted!
    let src_setvar = port_world_pos(p105, impulse_output_port_local(p105.scale));
    let dst_statevar = port_world_pos(p104, impulse_input_port_local(p104.scale));
    assert!(inter.begin_wire_drag(
        &store,
        PoseSource::StoreOnly,
        ray_to(src_setvar),
        None,
        false
    ));
    let fb_cmd = inter.end_wire_drag(&store, PoseSource::StoreOnly, ray_to(dst_statevar), false);
    assert_eq!(
        fb_cmd,
        Some(DualEditorCommand::SetComponentField {
            entity_id: 15,
            component_id: 105,
            field_id: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            value: PropValue::ComponentRef(104),
        })
    );
}

#[test]
fn held_ref_grab_binds_button_slider_light_material_and_fails_closed_on_invalid_readonly_locked() {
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

    for (eid, cid, op, vt, x) in [
        (
            11u32,
            101u64,
            FormulaOp::OnButtonPress,
            FormulaValueType::Bool,
            0.0f32,
        ),
        (
            12,
            102,
            FormulaOp::ReadComponentField,
            FormulaValueType::F32,
            0.6,
        ),
        (13, 103, FormulaOp::DriveField, FormulaValueType::F32, 1.2),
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
                ts: ts(4),
            })
            .is_success());
        assert!(store
            .apply_sparse(CrdtOp::SetProperty {
                node: eid,
                prop_key: edit_field_id::POS_X,
                value: PropValue::F32(x),
                ts: ts(5),
            })
            .is_success());
    }

    assert!(store.seed_node(50, None));
    for (cid, kind) in [
        (501u64, ComponentKind::Button),
        (502, ComponentKind::Slider),
        (503, ComponentKind::Light),
        (504, ComponentKind::Material),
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

    let mut inter = DualEditorInteraction::new();
    let held_btn = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 50,
            component_id: 501,
            kind: ComponentKind::Button,
        },
        source_slot_entity_id: None,
    };
    let held_slider = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 50,
            component_id: 502,
            kind: ComponentKind::Slider,
        },
        source_slot_entity_id: None,
    };
    let held_light = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 50,
            component_id: 503,
            kind: ComponentKind::Light,
        },
        source_slot_entity_id: None,
    };
    let held_mat = HeldRefGrab {
        payload: GrabbedRefPayload::Component {
            owner_entity_id: 50,
            component_id: 504,
            kind: ComponentKind::Material,
        },
        source_slot_entity_id: None,
    };

    // Button -> OnButtonPress, Slider -> ReadComponentField, Light & Material -> DriveField.
    assert_eq!(
        inter.try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_to(Vec3::new(0.0, 0.0, 0.0)),
            held_btn,
            false,
        ),
        Some(DualEditorCommand::SetComponentField {
            entity_id: 11,
            component_id: 101,
            field_id: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(501),
        })
    );
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_to(Vec3::new(0.6, 0.0, 0.0)),
            held_slider,
            false,
        )
        .is_some());
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_to(Vec3::new(1.2, 0.0, 0.0)),
            held_light,
            false,
        )
        .is_some());
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_to(Vec3::new(1.2, 0.0, 0.0)),
            held_mat,
            false,
        )
        .is_some());

    // Incompatible type: Slider -> OnButtonPress rejected fail-closed.
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_to(Vec3::new(0.0, 0.0, 0.0)),
            held_slider,
            false,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ExternalRef(
            FormulaExternalRefReject::TypeMismatch
        ))
    );

    // read_only rejected fail-closed.
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_to(Vec3::new(0.0, 0.0, 0.0)),
            held_btn,
            true,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::ReadOnly)
    );

    // SCENE_FLAG_LOCKED on root or child rejected fail-closed.
    assert!(store
        .apply_sparse(CrdtOp::SetProperty {
            node: 10,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_LOCKED),
            ts: ts(20),
        })
        .is_success());
    assert!(inter
        .try_apply_held_ref_at_ray(
            &store,
            PoseSource::StoreOnly,
            ray_to(Vec3::new(0.0, 0.0, 0.0)),
            held_btn,
            false,
        )
        .is_none());
    assert_eq!(
        inter.last_feedback.map(|f| f.reason),
        Some(DualEditorRejectReason::Locked)
    );
}

#[test]
fn pack_unpack_hides_render_and_picking_then_restores_3d_positions() {
    let mut store = seed_unpacked_graph();
    let mut packer = DualEditorPacker::new();

    // Unpacked initially: renders cards and picks node 11 at (0.0, 1.0, 0.0).
    let r0 = packer.sync(&store, PoseSource::StoreOnly);
    assert!(r0.card_instances > 0);
    assert!(pick_dual_editor(
        &store,
        PoseSource::StoreOnly,
        ray_to(Vec3::new(0.0, 1.0, 0.0)),
        true,
        None,
    )
    .is_some());

    // Toggle to Pack (FORMULA_ROOT_UNPACKED = false).
    let Some(DualEditorCommand::SetComponentField {
        component_id,
        field_id,
        value,
        ..
    }) = build_toggle_pack_unpack_command(&store, 10, false)
    else {
        panic!("expected pack toggle command");
    };
    assert_eq!(value, PropValue::Bool(false));
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id,
            prop_key: field_id,
            value,
            ts: ts(30),
        })
        .is_success());

    let r1 = packer.sync(&store, PoseSource::StoreOnly);
    assert_eq!(r1.card_instances, 0);
    assert_eq!(r1.wire_instances, 0);
    assert_eq!(r1.label_instances, 0);
    assert!(pick_dual_editor(
        &store,
        PoseSource::StoreOnly,
        ray_to(Vec3::new(0.0, 1.0, 0.0)),
        true,
        None,
    )
    .is_none());

    // Toggle back to Unpack -> 3D coordinates of child Slots are preserved verbatim.
    let Some(DualEditorCommand::SetComponentField {
        component_id,
        field_id,
        value,
        ..
    }) = build_toggle_pack_unpack_command(&store, 10, false)
    else {
        panic!("expected unpack toggle command");
    };
    assert_eq!(value, PropValue::Bool(true));
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            component_id,
            prop_key: field_id,
            value,
            ts: ts(31),
        })
        .is_success());

    let r2 = packer.sync(&store, PoseSource::StoreOnly);
    assert_eq!(r2.card_instances, r0.card_instances);
    let hit = pick_dual_editor(
        &store,
        PoseSource::StoreOnly,
        ray_to(Vec3::new(0.6, 1.0, 0.0)),
        true,
        None,
    );
    assert!(matches!(
        hit,
        Some(h) if h.component_id == 102 && h.kind == DualEditorHitKind::NodeBody
    ));
}

#[test]
fn desktop_and_openxr_input_arbitration_suppresses_grab_on_nodes_and_allows_in_open_space() {
    // Desktop RMB (unequipped): InspectorRefGrab > Port Disconnect > Node Move > Output Port Suppress > WorldGrab.
    assert_eq!(
        arbitrate_desktop_rmb(false, true, true, false, false),
        DesktopRmbTarget::InspectorRefGrab
    );
    assert_eq!(
        arbitrate_desktop_rmb(false, false, false, true, false),
        DesktopRmbTarget::DualEditorDisconnectPort
    );
    assert_eq!(
        arbitrate_desktop_rmb(false, false, true, false, false),
        DesktopRmbTarget::DualEditorNodeMove
    );
    assert_eq!(
        arbitrate_desktop_rmb(false, false, false, false, true),
        DesktopRmbTarget::DualEditorSuppressGrab
    );
    assert_eq!(
        arbitrate_desktop_rmb(false, false, false, false, false),
        DesktopRmbTarget::WorldGrab
    );

    // Desktop LMB (unequipped): HeldRef apply on node, Output port wire drag, PassThrough outside.
    assert_eq!(
        arbitrate_desktop_lmb(false, false, false, true, true, false),
        DesktopLmbTarget::DualEditorApplyHeldRef
    );
    assert_eq!(
        arbitrate_desktop_lmb(false, false, false, false, true, true),
        DesktopLmbTarget::DualEditorWireDrag
    );
    assert_eq!(
        arbitrate_desktop_lmb(false, false, false, false, true, false),
        DesktopLmbTarget::PassThrough
    );
    assert_eq!(
        arbitrate_desktop_lmb(false, false, false, false, false, false),
        DesktopLmbTarget::PassThrough
    );
    assert_eq!(
        arbitrate_desktop_lmb(false, true, false, true, true, true),
        DesktopLmbTarget::PassThrough
    );

    // OpenXR Grip (unequipped): Right priority over Left, port hits suppress WorldGrab, blocked while active
    // hand holds a gesture, WorldGrab when outside nodes/ports.
    assert_eq!(
        arbitrate_xr_grip(false, None, false, true, true, false, false, true, true, false),
        XrGripTarget::DualEditorNodeMove(HandSide::Right)
    );
    assert_eq!(
        arbitrate_xr_grip(false, None, false, true, false, true, false, false, false, false),
        XrGripTarget::DualEditorSuppressGrab(HandSide::Right)
    );
    assert_eq!(
        arbitrate_xr_grip(false, None, false, false, false, false, false, true, true, false),
        XrGripTarget::DualEditorNodeMove(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_grip(false, None, false, false, false, false, false, true, false, true),
        XrGripTarget::DualEditorSuppressGrab(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_grip(
            false,
            Some(HandSide::Left),
            false,
            true,
            true,
            false,
            false,
            false,
            false,
            false
        ),
        XrGripTarget::Blocked
    );
    assert_eq!(
        arbitrate_xr_grip(false, None, false, true, false, false, false, false, false, false),
        XrGripTarget::WorldGrab
    );

    // OpenXR Trigger (unequipped): Left/Right hand integrity.
    assert_eq!(
        arbitrate_xr_trigger(Some(HandSide::Left), false, false, false, true, true, false),
        XrTriggerTarget::DualEditorApplyHeldRef(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_trigger(
            Some(HandSide::Right),
            false,
            false,
            false,
            false,
            true,
            true
        ),
        XrTriggerTarget::DualEditorWireDrag(HandSide::Right)
    );
    assert_eq!(
        arbitrate_xr_trigger(
            Some(HandSide::Right),
            false,
            false,
            false,
            false,
            true,
            false
        ),
        XrTriggerTarget::PassThrough
    );
    assert!(dual_editor_suppresses_world_grab(true, false));
    assert!(!dual_editor_suppresses_world_grab(false, false));

    // Port enum helpers sanity check.
    assert_eq!(DualEditorPort::DataOut.as_input(), None);
    assert_eq!(DualEditorPort::DataIn(0).as_output(), None);
}

#[test]
fn flux_tool_equipped_prioritizes_spatial_node_ops_and_falls_back_in_open_space() {
    // Desktop RMB with FluxTool equipped: Unpacked node/port ops beat both WorldGrab and InspectorRefGrab.
    assert_eq!(
        arbitrate_desktop_rmb(true, true, true, false, false),
        DesktopRmbTarget::DualEditorNodeMove
    );
    assert_eq!(
        arbitrate_desktop_rmb(true, true, false, true, false),
        DesktopRmbTarget::DualEditorDisconnectPort
    );
    assert_eq!(
        arbitrate_desktop_rmb(true, true, false, false, true),
        DesktopRmbTarget::DualEditorSuppressGrab
    );
    // Outside Unpacked nodes/ports: normal InspectorRefGrab / WorldGrab still applies.
    assert_eq!(
        arbitrate_desktop_rmb(true, true, false, false, false),
        DesktopRmbTarget::InspectorRefGrab
    );
    assert_eq!(
        arbitrate_desktop_rmb(true, false, false, false, false),
        DesktopRmbTarget::WorldGrab
    );

    // Desktop LMB with FluxTool equipped: node body selects for FluxTool, output port still wire-drags,
    // open space passes through.
    assert_eq!(
        arbitrate_desktop_lmb(true, false, false, false, true, false),
        DesktopLmbTarget::FluxToolSelectNode
    );
    assert_eq!(
        arbitrate_desktop_lmb(true, false, false, false, true, true),
        DesktopLmbTarget::DualEditorWireDrag
    );
    assert_eq!(
        arbitrate_desktop_lmb(true, false, false, true, true, false),
        DesktopLmbTarget::DualEditorApplyHeldRef
    );
    assert_eq!(
        arbitrate_desktop_lmb(true, false, false, false, false, false),
        DesktopLmbTarget::PassThrough
    );
    assert_eq!(
        arbitrate_desktop_lmb(true, true, false, false, true, false),
        DesktopLmbTarget::PassThrough
    );

    // OpenXR Grip: Left hand with FluxTool equipped takes priority over unequipped Right hand on dual hits,
    // while open space still falls through to WorldGrab.
    assert_eq!(
        arbitrate_xr_grip(false, None, false, true, true, false, true, true, true, false),
        XrGripTarget::DualEditorNodeMove(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_grip(false, None, false, true, false, false, true, true, false, true),
        XrGripTarget::DualEditorSuppressGrab(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_grip(false, None, true, true, false, false, true, true, false, false),
        XrGripTarget::WorldGrab
    );

    // OpenXR Trigger with FluxTool equipped: node body selects, output port wire-drags, open space passes through.
    assert_eq!(
        arbitrate_xr_trigger(Some(HandSide::Left), true, false, false, false, true, false),
        XrTriggerTarget::FluxToolSelectNode(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_trigger(Some(HandSide::Left), true, false, false, false, true, true),
        XrTriggerTarget::DualEditorWireDrag(HandSide::Left)
    );
    assert_eq!(
        arbitrate_xr_trigger(
            Some(HandSide::Left),
            true,
            false,
            false,
            false,
            false,
            false
        ),
        XrTriggerTarget::PassThrough
    );
}
