//! `MESH_RENDERER_MATERIALS` (700) SetField / Batch / Duplicate / RoomSnapshot / Save
//! round-trip and fail-closed PAYLOAD rejection tests (s-1103).

use super::*;
use crate::live_edit::new_shared_live_edit;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_edit_proposal};
use alchemy_protocol::{
    decode_component_ref_list, edit_field_id, edit_reject, encode_component_ref_list,
    EditAttachComponent, EditDuplicate, EditOp, EditProposal, EditSetField,
    MAX_MESH_MATERIAL_SLOTS,
};
use alchemy_shared_sim::{entity_renderer_view, ComponentKind, PropValue, RoomSnapshot};

fn make_proposal(op_id: u64, ops: Vec<Op>) -> EditProposal {
    let key = generate_signing_key();
    let mut p = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: op_id,
        base_scene_rev: 0,
        op_id,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p);
    p
}

#[test]
fn mesh_renderer_materials_set_field_rejects_bad_payload_and_wrong_kind() {
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led
            .apply_attach_component(1, 701, ComponentKind::MeshRenderer)
            .is_success());
        assert!(led
            .apply_attach_component(1, 702, ComponentKind::Material)
            .is_success());
    }
    let actor = actor_id_from_sub("alice");

    // 1) Non-multiple of 8 bytes and oversized (> 16 slots) must fail closed with PAYLOAD.
    for (op_id, bad_bytes) in [
        (10u64, vec![0u8; 1]),
        (11, vec![0u8; 7]),
        (12, vec![0u8; 9]),
        (13, vec![0u8; (MAX_MESH_MATERIAL_SLOTS + 1) * 8]),
    ] {
        let sf = EditSetField {
            entity_id: 1,
            component_id: 701,
            field_id: edit_field_id::MESH_RENDERER_MATERIALS,
            value: bad_bytes,
            expected_value_hash: vec![],
        };
        let p = make_proposal(op_id, vec![Op::SetField(sf.clone())]);
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for bad MESH_RENDERER_MATERIALS payload");
        };
        assert!(!c.accepted);
        assert_eq!(c.reject_reason, edit_reject::PAYLOAD);
    }

    // 2) Applying MESH_RENDERER_MATERIALS to a non-MeshRenderer (Material) rejects OP_UNSUPPORTED.
    let sf_wrong = EditSetField {
        entity_id: 1,
        component_id: 702,
        field_id: edit_field_id::MESH_RENDERER_MATERIALS,
        value: vec![],
        expected_value_hash: vec![],
    };
    let p_wrong = make_proposal(14, vec![Op::SetField(sf_wrong.clone())]);
    let Ok((Some(c_wrong), None)) = apply_set_field(&p_wrong, sf_wrong, &live, actor) else {
        panic!("expected commit reply for wrong component kind");
    };
    assert!(!c_wrong.accepted);
    assert_eq!(c_wrong.reject_reason, edit_reject::OP_UNSUPPORTED);
}

#[test]
fn mesh_renderer_materials_batch_duplicate_snapshot_and_save_roundtrip() {
    let live = new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led
            .apply_attach_component(1, 1001, ComponentKind::BoxMesh)
            .is_success());
        assert!(led
            .apply_attach_component(1, 1002, ComponentKind::Material)
            .is_success());
        assert!(led
            .apply_attach_component(1, 1003, ComponentKind::LilToonMaterial)
            .is_success());
        // External material on entity 2.
        assert!(led
            .apply_attach_component(2, 2001, ComponentKind::Material)
            .is_success());
    }
    let actor = actor_id_from_sub("alice");

    // 1) Batch: AttachComponent(MeshRenderer=1004) + SetField(MESH) + SetField(MATERIALS).
    let Some(slots_bytes) = encode_component_ref_list(&[1002, 0, 2001, 1003]) else {
        panic!("encoding 4-slot material list must succeed");
    };
    let attach_mr = EditAttachComponent {
        entity_id: 1,
        component_id: 1004,
        component_kind: ComponentKind::MeshRenderer.as_u16() as u32,
    };
    let sf_mesh = EditSetField {
        entity_id: 1,
        component_id: 1004,
        field_id: edit_field_id::MESH_RENDERER_MESH,
        value: alchemy_protocol::encode_component_ref(1001).to_vec(),
        expected_value_hash: vec![],
    };
    let sf_mats = EditSetField {
        entity_id: 1,
        component_id: 1004,
        field_id: edit_field_id::MESH_RENDERER_MATERIALS,
        value: slots_bytes.clone(),
        expected_value_hash: vec![],
    };
    let batch_proposal = make_proposal(
        20,
        vec![
            Op::AttachComponent(attach_mr),
            Op::SetField(sf_mesh.clone()),
            Op::SetField(sf_mats.clone()),
        ],
    );
    let items = vec![
        BatchSubOp::AttachComponent(attach_mr),
        BatchSubOp::SetField(sf_mesh),
        BatchSubOp::SetField(sf_mats),
    ];
    let Ok((Some(batch_commit), None)) = apply_batch(
        &batch_proposal,
        items,
        &shared_scene,
        &live,
        actor,
        "alice",
        true,
    ) else {
        panic!("expected immediate commit for component-only batch");
    };
    assert!(batch_commit.accepted);

    // 2) Duplicate entity 1 -> internal refs (1002, 1003) remapped, 0 preserved, external 2001 kept.
    let dup = EditDuplicate {
        source_entity_id: 1,
        offset_x: 1.0,
        offset_y: 0.0,
        offset_z: 0.0,
        new_root_entity_id: 0,
        entity_remap: vec![],
        component_remap: vec![],
    };
    let dup_proposal = make_proposal(21, vec![Op::Duplicate(dup.clone())]);
    let Ok((None, Some(ReadyEdit::Live(ReadyLiveEdit::Duplicate { plan, .. })))) =
        apply_duplicate(&dup_proposal, dup, &shared_scene, &live, actor)
    else {
        panic!("expected ReadyLiveEdit::Duplicate");
    };
    let cmap: std::collections::HashMap<u64, u64> =
        plan.remap.component_map.iter().copied().collect();
    let new_1002 = cmap[&1002];
    let new_1003 = cmap[&1003];
    let new_1004 = cmap[&1004];

    // 3) RoomSnapshot roundtrip + Save export/seed roundtrip preserve both original and duplicate.
    let (proto, exported_records) = {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        let proto = led.room_snapshot().to_proto();
        let recs = led.export_component_records();
        (proto, recs)
    };
    let restored = RoomSnapshot::from_proto(&proto).to_scene_store();
    assert_eq!(
        restored.component_property(1004, edit_field_id::MESH_RENDERER_MATERIALS),
        Some(&PropValue::Bytes(slots_bytes.clone()))
    );
    let Some(PropValue::Bytes(dup_bytes)) =
        restored.component_property(new_1004, edit_field_id::MESH_RENDERER_MATERIALS)
    else {
        panic!("duplicated MeshRenderer must carry remapped MESH_RENDERER_MATERIALS");
    };
    assert_eq!(
        decode_component_ref_list(dup_bytes),
        Some(vec![new_1002, 0, 2001, new_1003])
    );

    // ResolvedRendererView on restored store resolves slot 0 -> 1002, slot 1 -> fallback 1002, slot 2 -> 2001, slot 3 -> 1003.
    let Some(view) = entity_renderer_view(&restored, 1) else {
        panic!("entity 1 renderer view must resolve after snapshot roundtrip");
    };
    assert_eq!(view.material_ref_for_slot(0), Some(1002));
    assert_eq!(view.material_ref_for_slot(1), Some(1002));
    assert_eq!(view.material_ref_for_slot(2), Some(2001));
    assert_eq!(view.material_ref_for_slot(3), Some(1003));

    // Seed exported component records into a fresh ledger (Save roundtrip).
    let fresh = new_shared_live_edit();
    {
        let Ok(mut led) = fresh.lock() else {
            panic!("fresh ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(
            plan.remap.root_entity_id,
            0,
            0,
            [1.0, 1.0, 1.0, 1.0],
            String::new()
        ));
        led.seed_components(&exported_records);
        assert_eq!(
            led.component_property_of(1004, edit_field_id::MESH_RENDERER_MATERIALS),
            Some(&PropValue::Bytes(slots_bytes))
        );
    }
}
