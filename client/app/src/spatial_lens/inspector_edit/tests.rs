use super::signing::validate_and_encode_client_field;
use super::*;
use crate::spatial_lens::extract::{InspectorScrub, INSPECT_FIELD_POS_X};
use crate::sync::intent_session::IntentSession;
use alchemy_protocol::wire_crypto::verify_inspector_pos_scrub;
use alchemy_protocol::{encode_f64, hash_f64};
use alchemy_shared_sim::{ComponentKind, PropValue};

fn scrub_xy_dirty() -> InspectorScrub {
    InspectorScrub {
        field_binding: INSPECT_FIELD_POS_X,
        row: 1,
        entity_id: 10,
        start_uv: [0.0, 0.0],
        last_uv: [0.0, 0.0],
        base_xyz: [1.0, 2.0, 3.0],
        draft_xyz: [2.5, 4.0, 3.0],
        dirty: [true, true, false],
        expected_hash: [hash_f64(1.0), hash_f64(2.0), hash_f64(3.0)],
    }
}

#[test]
fn expected_hash_matches_encode() {
    let v = 1.5_f64;
    assert_eq!(expected_hash_for_axis(v), hash_f64(v));
    assert_eq!(
        expected_hash_for_axis(v),
        alchemy_protocol::field_value_hash(&encode_f64(v))
    );
}

#[test]
fn dirty_pos_commits_skips_clean_axes() {
    let scrub = scrub_xy_dirty();
    let axes = dirty_pos_commits(&scrub);
    assert_eq!(axes.len(), 2);
    assert_eq!(axes[0].field_id, alchemy_protocol::edit_field_id::POS_X);
    assert_eq!(axes[1].field_id, alchemy_protocol::edit_field_id::POS_Y);
    assert_eq!(axes[0].value, 2.5);
    assert_eq!(axes[1].value, 4.0);
}

#[test]
fn sign_set_fields_one_proposal_multi_ops() {
    let mut intent = IntentSession::new();
    let scrub = scrub_xy_dirty();
    let p = sign_inspector_pos_for_test(&mut intent, "room", &scrub).expect("dirty → proposal");
    assert_eq!(p.ops.len(), 2);
    assert_eq!(p.control_seq, 1);
    assert_eq!(p.op_id, 1);
    match p.ops[0].op.as_ref().unwrap() {
        alchemy_protocol::edit_op::Op::SetField(f) => {
            assert_eq!(f.entity_id, 10);
            assert_eq!(f.field_id, alchemy_protocol::edit_field_id::POS_X);
            assert_eq!(f.value, encode_f64(2.5).to_vec());
            assert_eq!(f.expected_value_hash, hash_f64(1.0).to_vec());
        }
        _ => panic!("expected SetField"),
    }
    match p.ops[1].op.as_ref().unwrap() {
        alchemy_protocol::edit_op::Op::SetField(f) => {
            assert_eq!(f.field_id, alchemy_protocol::edit_field_id::POS_Y);
            assert_eq!(f.value, encode_f64(4.0).to_vec());
        }
        _ => panic!("expected SetField"),
    }
    // Second call advances seq once more (proposal-unit).
    let p2 = sign_inspector_pos_for_test(&mut intent, "room", &scrub).expect("dirty → proposal");
    assert_eq!(p2.control_seq, 2);
    assert_eq!(p2.ops.len(), 2);
}

#[test]
fn clean_scrub_yields_no_ops_contract() {
    // Mid-drag / no-delta release: dirty all false → 0 edit ops (no …/edit).
    let scrub = InspectorScrub {
        field_binding: INSPECT_FIELD_POS_X,
        row: 1,
        entity_id: 10,
        start_uv: [0.0, 0.0],
        last_uv: [0.0, 0.0],
        base_xyz: [1.0, 2.0, 3.0],
        draft_xyz: [1.0, 2.0, 3.0],
        dirty: [false; 3],
        expected_hash: [hash_f64(1.0), hash_f64(2.0), hash_f64(3.0)],
    };
    assert!(dirty_pos_commits(&scrub).is_empty());
    let mut intent = IntentSession::new();
    assert!(
        sign_inspector_pos_for_test(&mut intent, "room", &scrub).is_none(),
        "test helper matches publish early-return"
    );
}

#[test]
fn sign_volatile_scrub_advances_scrub_seq_not_control() {
    let mut intent = IntentSession::new();
    let scrub = scrub_xy_dirty();
    let msg =
        intent.sign_inspector_pos_scrub("room", scrub.entity_id, scrub.draft_xyz, scrub.dirty);
    assert_eq!(msg.scrub_seq, 1);
    assert_eq!(
        msg.dirty_mask,
        alchemy_protocol::scrub_dirty::X | alchemy_protocol::scrub_dirty::Y
    );
    assert!(verify_inspector_pos_scrub(&msg).is_ok());
    let msg2 =
        intent.sign_inspector_pos_scrub("room", scrub.entity_id, scrub.draft_xyz, scrub.dirty);
    assert_eq!(msg2.scrub_seq, 2);
    // control_seq untouched (still 0 until edit).
    let p = sign_inspector_pos_for_test(&mut intent, "room", &scrub).expect("edit");
    assert_eq!(p.control_seq, 1);
}

#[test]
fn grab_release_delta_emits_only_moved_finite_axes() {
    let unchanged = dirty_pos_commits_from_delta(
        [1.0, 2.0, 3.0],
        [1.0, 2.0 + 5e-5, 3.0],
        [1.0, 2.0 + 5e-5, 3.0],
        GRAB_RELEASE_COMMIT_EPS_M,
    );
    assert!(unchanged.is_empty());

    let moved = dirty_pos_commits_from_delta(
        [1.0, 2.0, 3.0],
        [1.5, 2.0, 3.25],
        [1.45, 2.0, 3.2],
        GRAB_RELEASE_COMMIT_EPS_M,
    );
    assert_eq!(moved.len(), 2);
    assert_eq!(moved[0].field_id, alchemy_protocol::edit_field_id::POS_X);
    assert_eq!(moved[0].value, 1.5);
    assert_eq!(moved[0].expected_hash, hash_f64(1.45));
    assert_eq!(moved[1].field_id, alchemy_protocol::edit_field_id::POS_Z);
    assert_eq!(moved[1].value, 3.25);
    assert_eq!(moved[1].expected_hash, hash_f64(3.2));

    let non_finite = dirty_pos_commits_from_delta(
        [1.0, f64::NAN, 3.0],
        [f64::INFINITY, 2.0, 4.0],
        [1.0, 2.0, 3.9],
        GRAB_RELEASE_COMMIT_EPS_M,
    );
    assert_eq!(non_finite.len(), 1);
    assert_eq!(
        non_finite[0].field_id,
        alchemy_protocol::edit_field_id::POS_Z
    );
}

#[test]
fn sign_component_lifecycle_and_set_component_field_proposals() {
    use alchemy_protocol::edit_op::Op;
    use alchemy_protocol::wire_crypto::verify_edit_proposal;
    use alchemy_protocol::{edit_field_id, encode_f32};

    let mut intent = IntentSession::new();
    let p_attach = intent.sign_edit_attach_component(
        "room",
        0,
        10,
        1001,
        u32::from(ComponentKind::Light.as_u16()),
    );
    assert!(verify_edit_proposal(&p_attach).is_ok());
    assert!(matches!(
        p_attach.ops[0].op,
        Some(Op::AttachComponent(ref a)) if a.entity_id == 10 && a.component_id == 1001
    ));

    let p_set = intent.sign_edit_set_component_field(
        "room",
        1,
        10,
        1001,
        edit_field_id::LIGHT_RANGE,
        encode_f32(25.0).to_vec(),
        vec![],
    );
    assert!(verify_edit_proposal(&p_set).is_ok());
    assert!(matches!(
        p_set.ops[0].op,
        Some(Op::SetField(ref f))
            if f.entity_id == 10
                && f.component_id == 1001
                && f.field_id == edit_field_id::LIGHT_RANGE
    ));

    let p_en = intent.sign_edit_set_component_enabled("room", 2, 1001, false);
    assert!(verify_edit_proposal(&p_en).is_ok());
    assert!(matches!(
        p_en.ops[0].op,
        Some(Op::SetComponentEnabled(ref e)) if e.component_id == 1001 && !e.enabled
    ));

    let p_det = intent.sign_edit_detach_component("room", 3, 1001);
    assert!(verify_edit_proposal(&p_det).is_ok());
    assert!(matches!(
        p_det.ops[0].op,
        Some(Op::DetachComponent(ref d)) if d.component_id == 1001
    ));

    // Client pre-send validation rejects invalid values and bad hash lengths.
    assert!(validate_and_encode_client_field(
        edit_field_id::LIGHT_RANGE,
        &PropValue::F32(25.0),
        &[]
    )
    .is_ok());
    assert!(validate_and_encode_client_field(
        edit_field_id::LIGHT_RANGE,
        &PropValue::F32(0.0),
        &[]
    )
    .is_err());
    assert!(validate_and_encode_client_field(
        edit_field_id::LIGHT_RANGE,
        &PropValue::F32(25.0),
        &[0xAA; 16]
    )
    .is_err());
}

#[test]
fn s14_gizmo_drag_scrub_and_commit_wire_convergence_desktop_and_xr() {
    use alchemy_protocol::wire_crypto::{verify_edit_proposal, verify_inspector_pos_scrub};
    use alchemy_protocol::{decode_f64, edit_field_id, edit_op::Op, scrub_dirty};
    use glam::Vec3;

    use alchemy_client_core::gizmo::{
        GizmoCommand, GizmoMode, GizmoRuntime, GizmoSpace, GizmoTargetPose, SnapConfig,
    };

    let mut intent = IntentSession::new();
    let target0 = GizmoTargetPose {
        entity_id: 14,
        pos: [0.0, 1.0, 0.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };
    let t0_ms: u64 = 0;
    let snap = SnapConfig {
        grid_step_m: 0.25,
        angle_step_deg: 15.0,
        scale_step: 0.25,
    };

    // ---- Path A: Desktop mouse-ray 3D Gizmo Translate drag -> scrub -> release commit ----
    let mut desktop_rt = GizmoRuntime::default();
    let cam_pos = Vec3::new(0.0, 1.0, 5.0);
    // Hover & press on +X arrow (at x=0.5, y=1.0, z=0.0).
    let cmds_press = desktop_rt.tick_pointer(
        &[target0],
        GizmoMode::Translate,
        GizmoSpace::World,
        snap,
        cam_pos,
        Some((Vec3::new(0.5, 1.0, 5.0), Vec3::NEG_Z)),
        true,
        false,
        false,
        t0_ms,
    );
    assert!(cmds_press.is_empty());
    assert!(desktop_rt.is_dragging());

    // Drag +1.30m along +X -> snapped to +1.25m -> emits VolatileScrub signed for `…/scrub`.
    let cmds_drag = desktop_rt.tick_pointer(
        &[target0],
        GizmoMode::Translate,
        GizmoSpace::World,
        snap,
        cam_pos,
        Some((Vec3::new(1.80, 1.0, 5.0), Vec3::NEG_Z)),
        true,
        false,
        false,
        t0_ms + 50,
    );
    assert_eq!(cmds_drag.len(), 1);
    match &cmds_drag[0] {
        GizmoCommand::VolatileScrub {
            entity_id,
            pos,
            rot,
            scale,
            dirty_mask,
        } => {
            assert_eq!(*entity_id, 14);
            assert!((pos[0] - 1.25).abs() < 1e-4);
            assert_ne!(*dirty_mask & scrub_dirty::X, 0);
            let signed_scrub = intent.sign_inspector_transform_scrub(
                "local",
                *entity_id,
                *pos,
                *rot,
                *scale,
                *dirty_mask,
            );
            assert!(verify_inspector_pos_scrub(&signed_scrub).is_ok());
            assert!((signed_scrub.x - 1.25).abs() < 1e-4);
        }
        other => panic!("expected VolatileScrub, got {other:?}"),
    }

    // Release -> emits Commit -> build_gizmo_commit_ops -> signed EditProposal batch.
    let cmds_rel = desktop_rt.tick_pointer(
        &[target0],
        GizmoMode::Translate,
        GizmoSpace::World,
        snap,
        cam_pos,
        Some((Vec3::new(1.80, 1.0, 5.0), Vec3::NEG_Z)),
        false,
        false,
        false,
        t0_ms + 90,
    );
    assert_eq!(cmds_rel.len(), 1);
    let entries = match &cmds_rel[0] {
        GizmoCommand::Commit(e) => e,
        other => panic!("expected Commit, got {other:?}"),
    };
    let ops = build_gizmo_commit_ops(entries);
    assert_eq!(ops.len(), 1);
    let proposal = intent.sign_edit_batch("local", 1, ops);
    assert!(verify_edit_proposal(&proposal).is_ok());
    match &proposal.ops[0].op {
        Some(Op::SetField(sf)) => {
            assert_eq!(sf.entity_id, 14);
            assert_eq!(sf.field_id, edit_field_id::POS_X);
            assert_eq!(sf.expected_value_hash, hash_f64(0.0).to_vec());
            assert!((decode_f64(&sf.value).unwrap() - 1.25).abs() < 1e-4);
        }
        other => panic!("expected POS_X SetField, got {other:?}"),
    }

    // ---- Path B: OpenXR two-hand manipulation -> scrub -> release atomic POS+ROT+SCALE commit ----
    let mut xr_rt = GizmoRuntime::default();
    assert!(xr_rt
        .tick_two_hand(
            &[target0],
            SnapConfig::default(),
            Some(Vec3::new(-0.25, 1.0, 0.0)),
            Some(Vec3::new(0.25, 1.0, 0.0)),
            true,
            false,
            t0_ms,
        )
        .is_empty());
    let xr_scrub = xr_rt.tick_two_hand(
        &[target0],
        SnapConfig::default(),
        Some(Vec3::new(0.0, 1.5, 0.5)),
        Some(Vec3::new(0.0, 1.5, -0.5)),
        true,
        false,
        t0_ms + 50,
    );
    assert_eq!(xr_scrub.len(), 1);
    match &xr_scrub[0] {
        GizmoCommand::VolatileScrub {
            entity_id,
            pos,
            rot,
            scale,
            dirty_mask,
        } => {
            assert_eq!(*entity_id, 14);
            assert_eq!(*dirty_mask, scrub_dirty::ANY);
            assert!((pos[1] - 1.5).abs() < 1e-4);
            assert!((scale[0] - 2.0).abs() < 1e-4);
            let signed = intent.sign_inspector_transform_scrub(
                "local",
                *entity_id,
                *pos,
                *rot,
                *scale,
                *dirty_mask,
            );
            assert!(verify_inspector_pos_scrub(&signed).is_ok());
        }
        other => panic!("expected XR VolatileScrub, got {other:?}"),
    }
    let xr_rel = xr_rt.tick_two_hand(
        &[target0],
        SnapConfig::default(),
        Some(Vec3::new(0.0, 1.5, 0.5)),
        Some(Vec3::new(0.0, 1.5, -0.5)),
        false,
        false,
        t0_ms + 90,
    );
    assert_eq!(xr_rel.len(), 1);
    let xr_entries = match &xr_rel[0] {
        GizmoCommand::Commit(e) => e,
        other => panic!("expected XR Commit, got {other:?}"),
    };
    let xr_ops = build_gizmo_commit_ops(xr_entries);
    // 1 POS_Y + 1 ROT_QUAT + 3 SCALE_{X,Y,Z} = 5 ops in 1 atomic EditProposal batch.
    assert_eq!(xr_ops.len(), 5);
    let xr_prop = intent.sign_edit_batch("local", 2, xr_ops);
    assert!(verify_edit_proposal(&xr_prop).is_ok());
}

#[test]
fn s14_chunk_gizmo_commit_ops_keeps_entity_atomic_and_topmost_filter() {
    use alchemy_client_core::gizmo::{GizmoCommitEntry, GizmoTargetPose};
    use alchemy_protocol::edit_op::Op;
    use alchemy_shared_sim::SceneStore;

    // 5 entities * 7 ops (3 POS + 1 ROT + 3 SCALE) = 35 ops > MAX_EDIT_BATCH_OPS (32).
    // Must split cleanly at entity boundary: 4 entities (28 ops) + 1 entity (7 ops).
    let entries: Vec<GizmoCommitEntry> = (1..=5u32)
        .map(|id| GizmoCommitEntry {
            entity_id: id,
            before: GizmoTargetPose {
                entity_id: id,
                pos: [0.0, 0.0, 0.0],
                rot: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
            after: GizmoTargetPose {
                entity_id: id,
                pos: [1.0, 2.0, 3.0],
                rot: [
                    0.0,
                    std::f32::consts::FRAC_1_SQRT_2,
                    0.0,
                    std::f32::consts::FRAC_1_SQRT_2,
                ],
                scale: [2.0, 2.0, 2.0],
            },
            pos_dirty: true,
            rot_dirty: true,
            scale_dirty: true,
        })
        .collect();
    let chunks = chunk_gizmo_commit_ops(&entries);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].len(), 28);
    assert_eq!(chunks[1].len(), 7);
    // Entity 5 must appear exclusively in chunk 1 (never split across chunks).
    for op in &chunks[1] {
        match &op.op {
            Some(Op::SetField(sf)) => assert_eq!(sf.entity_id, 5),
            other => panic!("unexpected op: {other:?}"),
        }
    }

    // filter_topmost_selected drops descendants when an ancestor is also selected.
    let mut scene = SceneStore::new();
    assert!(scene.seed_node(10, None));
    assert!(scene.seed_node(20, Some(10)));
    assert!(scene.seed_node(30, Some(20)));
    assert!(scene.seed_node(40, None));
    assert_eq!(
        filter_topmost_selected(&scene, &[20, 10, 30, 40, 10]),
        vec![10, 40]
    );
}

/// s-719 / s-736: flattened Kind list still matches Feel / s-718 stacking order.
#[test]
fn s719_procedural_box_attach_kinds_match_stacking_order() {
    use alchemy_shared_sim::ComponentKind;
    assert_eq!(PROCEDURAL_BOX_ATTACH_KINDS.len(), 6);
    assert_eq!(
        PROCEDURAL_BOX_ATTACH_KINDS,
        &[
            ComponentKind::ObjectRoot,
            ComponentKind::Grabbable,
            ComponentKind::BoxMesh,
            ComponentKind::Material,
            ComponentKind::MeshRenderer,
            ComponentKind::BoxCollider,
        ]
    );
}

/// s-736: hierarchy slots + per-slot Kind partitions cover the flattened list.
#[test]
fn s736_procedural_box_hierarchy_slots_and_kinds() {
    use alchemy_shared_sim::ComponentKind;
    assert_eq!(
        PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES,
        &["box", "assets", "view", "mesh", "material", "render"]
    );
    assert_eq!(
        PROCEDURAL_BOX_ROOT_KINDS,
        &[ComponentKind::ObjectRoot, ComponentKind::Grabbable]
    );
    assert_eq!(PROCEDURAL_BOX_MESH_KINDS, &[ComponentKind::BoxMesh]);
    assert_eq!(PROCEDURAL_BOX_MATERIAL_KINDS, &[ComponentKind::Material]);
    assert_eq!(
        PROCEDURAL_BOX_RENDER_KINDS,
        &[ComponentKind::MeshRenderer, ComponentKind::BoxCollider]
    );
    let mut flat = Vec::new();
    flat.extend_from_slice(PROCEDURAL_BOX_ROOT_KINDS);
    flat.extend_from_slice(PROCEDURAL_BOX_MESH_KINDS);
    flat.extend_from_slice(PROCEDURAL_BOX_MATERIAL_KINDS);
    flat.extend_from_slice(PROCEDURAL_BOX_RENDER_KINDS);
    assert_eq!(flat.as_slice(), PROCEDURAL_BOX_ATTACH_KINDS);
    // s-788: Create Box macro must NOT attach RigidBody so freshly spawned boxes stay
    // airborne and can be placed freely in space until a user explicitly adds RigidBody.
    assert!(
        !PROCEDURAL_BOX_ATTACH_KINDS.contains(&ComponentKind::RigidBody),
        "Create Box macro must keep RigidBody unattached by default (s-788)"
    );
}

/// s-736: empty-child Create payloads wire the parent links of the target tree.
#[test]
fn s736_procedural_box_empty_child_parents() {
    let xyz = [1.0, 2.0, 3.0];
    let assets = procedural_box_empty_child(10, "assets", xyz);
    assert_eq!(assets.parent_entity_id, 10);
    assert_eq!(assets.name, "assets");
    assert_eq!(
        assets.primitive_kind,
        alchemy_protocol::primitive_kind::EMPTY
    );
    let view = procedural_box_empty_child(10, "view", xyz);
    assert_eq!(view.parent_entity_id, 10);
    let mesh = procedural_box_empty_child(20, "mesh", xyz);
    assert_eq!(mesh.parent_entity_id, 20);
    let material = procedural_box_empty_child(20, "material", xyz);
    assert_eq!(material.parent_entity_id, 20);
    let render = procedural_box_empty_child(30, "render", xyz);
    assert_eq!(render.parent_entity_id, 30);
    // Await state carries mesh entity through Material → Render finalize.
    let await_mat = ProceduralBoxMacroAwait::Material {
        box_eid: 10,
        assets_eid: 20,
        view_eid: 30,
        mesh_eid: 40,
        spawn_xyz: xyz,
    };
    if let ProceduralBoxMacroAwait::Material {
        box_eid,
        mesh_eid,
        spawn_xyz,
        ..
    } = await_mat
    {
        let await_render = ProceduralBoxMacroAwait::Render {
            box_eid,
            mesh_eid,
            material_eid: 50,
            spawn_xyz,
        };
        match await_render {
            ProceduralBoxMacroAwait::Render {
                box_eid: 10,
                mesh_eid: 40,
                material_eid: 50,
                ..
            } => {}
            other => panic!("unexpected await: {other:?}"),
        }
    } else {
        panic!("expected Material await");
    }
}

/// s-736: FSM next-Create parents match the target tree (view under box, mesh/material under assets, render under view).
#[test]
fn s736_procedural_box_macro_next_child_parents() {
    let xyz = [0.0, 1.2, -1.5];
    assert_eq!(
        procedural_box_macro_next_child(&ProceduralBoxMacroAwait::BoxRoot, 10),
        Some((10, "assets"))
    );
    assert_eq!(
        procedural_box_macro_next_child(
            &ProceduralBoxMacroAwait::Assets {
                box_eid: 10,
                spawn_xyz: xyz,
            },
            20
        ),
        Some((10, "view"))
    );
    assert_eq!(
        procedural_box_macro_next_child(
            &ProceduralBoxMacroAwait::View {
                box_eid: 10,
                assets_eid: 20,
                spawn_xyz: xyz,
            },
            30
        ),
        Some((20, "mesh"))
    );
    assert_eq!(
        procedural_box_macro_next_child(
            &ProceduralBoxMacroAwait::Mesh {
                box_eid: 10,
                assets_eid: 20,
                view_eid: 30,
                spawn_xyz: xyz,
            },
            40
        ),
        Some((20, "material"))
    );
    assert_eq!(
        procedural_box_macro_next_child(
            &ProceduralBoxMacroAwait::Material {
                box_eid: 10,
                assets_eid: 20,
                view_eid: 30,
                mesh_eid: 40,
                spawn_xyz: xyz,
            },
            50
        ),
        Some((30, "render"))
    );
    assert_eq!(
        procedural_box_macro_next_child(
            &ProceduralBoxMacroAwait::Render {
                box_eid: 10,
                mesh_eid: 40,
                material_eid: 50,
                spawn_xyz: xyz,
            },
            60
        ),
        None
    );
}

/// s-736: finalize plan wires owners + MeshRenderer refs and stays under rate/batch caps.
#[test]
fn s736_procedural_box_finalize_op_budget() {
    use alchemy_protocol::edit_field_id;
    use alchemy_protocol::edit_op::Op;
    let mut next_cid = 100u64;
    let (attaches, ops) = procedural_box_finalize_plan(10, 40, 50, 60, || {
        next_cid += 1;
        Ok(next_cid)
    })
    .expect("finalize plan");
    assert_eq!(attaches.len(), 6);
    assert_eq!(
        attaches
            .iter()
            .map(|a| (a.owner, a.kind))
            .collect::<Vec<_>>(),
        vec![
            (10, ComponentKind::ObjectRoot),
            (10, ComponentKind::Grabbable),
            (40, ComponentKind::BoxMesh),
            (50, ComponentKind::Material),
            (60, ComponentKind::MeshRenderer),
            (60, ComponentKind::BoxCollider),
        ]
    );
    assert_eq!(ops.len(), 8);
    assert!(ops.len() <= alchemy_protocol::MAX_EDIT_BATCH_OPS);
    let mesh_cid = attaches
        .iter()
        .find(|a| a.kind == ComponentKind::BoxMesh)
        .map(|a| a.component_id)
        .unwrap();
    let mat_cid = attaches
        .iter()
        .find(|a| a.kind == ComponentKind::Material)
        .map(|a| a.component_id)
        .unwrap();
    let renderer_cid = attaches
        .iter()
        .find(|a| a.kind == ComponentKind::MeshRenderer)
        .map(|a| a.component_id)
        .unwrap();
    let setfields: Vec<_> = ops
        .iter()
        .filter_map(|op| match op.op.as_ref() {
            Some(Op::SetField(f)) => Some(f),
            _ => None,
        })
        .collect();
    assert_eq!(setfields.len(), 2);
    assert!(setfields
        .iter()
        .all(|f| f.entity_id == 60 && f.component_id == renderer_cid));
    assert_eq!(setfields[0].field_id, edit_field_id::MESH_RENDERER_MESH);
    assert_eq!(setfields[1].field_id, edit_field_id::MESH_RENDERER_MATERIAL);
    let mesh_bytes = validate_and_encode_client_field(
        edit_field_id::MESH_RENDERER_MESH,
        &PropValue::ComponentRef(mesh_cid),
        &[],
    )
    .unwrap();
    let mat_bytes = validate_and_encode_client_field(
        edit_field_id::MESH_RENDERER_MATERIAL,
        &PropValue::ComponentRef(mat_cid),
        &[],
    )
    .unwrap();
    assert_eq!(setfields[0].value, mesh_bytes);
    assert_eq!(setfields[1].value, mat_bytes);
    // Create chain (6) + finalize batch (1) stays under SharedControlRate 8/10s.
    assert!(PROCEDURAL_BOX_HIERARCHY_SLOT_NAMES.len() < 8);
}
