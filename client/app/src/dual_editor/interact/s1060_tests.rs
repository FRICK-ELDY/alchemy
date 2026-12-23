//! Unit tests for `s-1060` `FluxTool` wire picking, cutting, and input arbitration:
//! - 3D Bezier wire ray picking & one-action wire cutting (including Feedback writer targeting)
//! - Desktop (LMB/RMB/Alt modifier) and OpenXR (Trigger/Grip) arbitration non-conflict

use alchemy_protocol::{edit_field_id, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::dual_ast::{FormulaInputPort, FormulaOp, FormulaValueType};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use glam::Vec3;

use super::{DualEditorCommand, DualEditorInteraction, DualEditorRejectReason};
use crate::context_radial::HandSide;
use crate::dual_editor::arbitration::{
    arbitrate_desktop_lmb_with_flux, arbitrate_desktop_rmb_with_wire, arbitrate_xr_grip_with_wire,
    arbitrate_xr_trigger_with_flux, DesktopLmbTarget, DesktopRmbTarget, XrGripTarget,
    XrTriggerTarget,
};
use crate::dual_editor::extract::extract_unpacked_graph;
use crate::dual_editor::pick::pick_dual_editor_wire;
use crate::dual_editor::pose::PoseSource;
use crate::world_hit::Ray;

pub(super) fn ts(l: u64) -> OpTimestamp {
    OpTimestamp::new(l, 1)
}

pub(super) fn seed_wired_unpacked_graph() -> SceneStore {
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
