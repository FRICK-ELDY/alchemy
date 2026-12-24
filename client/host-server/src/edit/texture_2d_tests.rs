//! `Texture2D` Attach / SetField / provenance guard / `RoomSnapshot` roundtrip tests (s-1042).

use super::*;
use crate::live_edit::new_shared_live_edit;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_edit_proposal};
use alchemy_protocol::{
    asset_uri_blob_blake3_bytes, edit_field_id, edit_reject, texture_color_space,
    texture_filter_mode, texture_wrap_mode, EditAttachComponent, EditOp, EditProposal,
    EditSetField,
};
use alchemy_shared_sim::{
    texture_2d_asset_uri, texture_2d_asset_view, ComponentKind, RoomSnapshot, Texture2DAssetView,
    TextureColorSpace, TextureFilterMode, TextureWrapMode,
};

const SEEDED_HEX: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const FOREIGN_HEX: &str = "2222222222222222222222222222222222222222222222222222222222222222";

fn make_proposal(op_id: u64, op: Op) -> EditProposal {
    let key = generate_signing_key();
    let mut p = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: op_id,
        base_scene_rev: 0,
        op_id,
        ops: vec![EditOp { op: Some(op) }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p);
    p
}

#[test]
fn texture_2d_attach_set_field_provenance_and_room_snapshot_roundtrip() {
    let live = new_shared_live_edit();
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        // Seed entity 1 with an authorized blake3 digest already present in the live room.
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], SEEDED_HEX.to_string()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    }
    let actor = actor_id_from_sub("alice");

    // 1) Attach Texture2D component (discriminant 38) to entity 2.
    let attach = EditAttachComponent {
        entity_id: 2,
        component_id: 3801,
        component_kind: ComponentKind::Texture2D.as_u16() as u32,
    };
    let attach_prop = make_proposal(1, Op::AttachComponent(attach));
    let Ok((Some(commit), None)) = apply_attach_component(&attach_prop, attach, &live, actor)
    else {
        panic!("expected immediate commit for Texture2D AttachComponent");
    };
    assert!(
        commit.accepted,
        "Texture2D AttachComponent must be accepted"
    );

    // 2) Foreign (unauthenticated) blake3 URI is rejected with AUTH (ownership-laundering guard).
    let foreign_uri = format!("alch:///blob/{FOREIGN_HEX}");
    let sf_foreign = EditSetField {
        entity_id: 2,
        component_id: 3801,
        field_id: edit_field_id::TEXTURE_2D_ASSET_URI,
        value: foreign_uri.into_bytes(),
        expected_value_hash: vec![],
    };
    let p_foreign = make_proposal(2, Op::SetField(sf_foreign.clone()));
    let Ok((Some(c_foreign), None)) = apply_set_field(&p_foreign, sf_foreign, &live, actor) else {
        panic!("expected commit reply for foreign Texture2D URI");
    };
    assert!(!c_foreign.accepted);
    assert_eq!(c_foreign.reject_reason, edit_reject::AUTH);

    // 3) External HTTP URL and out-of-range enum values fail closed with PAYLOAD.
    let sf_http = EditSetField {
        entity_id: 2,
        component_id: 3801,
        field_id: edit_field_id::TEXTURE_2D_ASSET_URI,
        value: b"https://evil.example.com/tex.png".to_vec(),
        expected_value_hash: vec![],
    };
    let p_http = make_proposal(3, Op::SetField(sf_http.clone()));
    let Ok((Some(c_http), None)) = apply_set_field(&p_http, sf_http, &live, actor) else {
        panic!("expected commit reply for invalid URI");
    };
    assert!(!c_http.accepted);
    assert_eq!(c_http.reject_reason, edit_reject::PAYLOAD);

    for (op_id, field_id, bad_val) in [
        (4u64, edit_field_id::TEXTURE_2D_COLOR_SPACE, 2u32),
        (5, edit_field_id::TEXTURE_2D_WRAP_MODE, 3u32),
        (6, edit_field_id::TEXTURE_2D_FILTER_MODE, 2u32),
    ] {
        let sf_bad = EditSetField {
            entity_id: 2,
            component_id: 3801,
            field_id,
            value: bad_val.to_le_bytes().to_vec(),
            expected_value_hash: vec![],
        };
        let p_bad = make_proposal(op_id, Op::SetField(sf_bad.clone()));
        let Ok((Some(c_bad), None)) = apply_set_field(&p_bad, sf_bad, &live, actor) else {
            panic!("expected commit reply for invalid enum");
        };
        assert!(!c_bad.accepted);
        assert_eq!(c_bad.reject_reason, edit_reject::PAYLOAD);
    }

    // 4) Valid seeded URI (uppercase authority + digest) is accepted and canonicalized on Commit.
    let upper_uri = format!(
        "alch://ASSETS.EXAMPLE.COM/blob/{}",
        SEEDED_HEX.to_ascii_uppercase()
    );
    let canonical_uri = format!("alch://assets.example.com/blob/{SEEDED_HEX}");
    let sf_uri = EditSetField {
        entity_id: 2,
        component_id: 3801,
        field_id: edit_field_id::TEXTURE_2D_ASSET_URI,
        value: upper_uri.into_bytes(),
        expected_value_hash: vec![],
    };
    let p_uri = make_proposal(7, Op::SetField(sf_uri.clone()));
    let Ok((Some(c_uri), None)) = apply_set_field(&p_uri, sf_uri, &live, actor) else {
        panic!("expected commit reply for valid Texture2D URI");
    };
    assert!(c_uri.accepted);
    let Some(Op::SetField(committed_sf)) = c_uri.ops.first().and_then(|o| o.op.as_ref()) else {
        panic!("expected committed SetField op");
    };
    assert_eq!(committed_sf.value, canonical_uri.as_bytes());

    // 5) Set valid ColorSpace / WrapMode / FilterMode fields.
    for (op_id, field_id, val) in [
        (
            8u64,
            edit_field_id::TEXTURE_2D_COLOR_SPACE,
            texture_color_space::LINEAR,
        ),
        (
            9,
            edit_field_id::TEXTURE_2D_WRAP_MODE,
            texture_wrap_mode::CLAMP,
        ),
        (
            10,
            edit_field_id::TEXTURE_2D_FILTER_MODE,
            texture_filter_mode::NEAREST,
        ),
    ] {
        let sf = EditSetField {
            entity_id: 2,
            component_id: 3801,
            field_id,
            value: val.to_le_bytes().to_vec(),
            expected_value_hash: vec![],
        };
        let p = make_proposal(op_id, Op::SetField(sf.clone()));
        let Ok((Some(c), None)) = apply_set_field(&p, sf, &live, actor) else {
            panic!("expected commit reply for Texture2D enum SetField");
        };
        assert!(c.accepted);
    }

    // 6) RoomSnapshot wire roundtrip preserves Texture2D component and all fields.
    let proto = {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        RoomSnapshot::from_scene_store(led.store(), led.tip, 1, [0u8; 32]).to_proto()
    };
    let restored_store = RoomSnapshot::from_proto(&proto).to_scene_store();
    let Some(expected_blake3) = asset_uri_blob_blake3_bytes(&canonical_uri) else {
        panic!("canonical URI must decode blake3");
    };
    assert_eq!(
        texture_2d_asset_uri(&restored_store, 3801),
        Some(canonical_uri.as_str())
    );
    assert_eq!(
        texture_2d_asset_view(&restored_store, 3801),
        Some(Texture2DAssetView {
            blake3: expected_blake3,
            color_space: TextureColorSpace::Linear,
            wrap_mode: TextureWrapMode::Clamp,
            filter_mode: TextureFilterMode::Nearest,
        })
    );
}

#[test]
fn texture_2d_batch_and_spawn_prefab_enforce_provenance_and_canonicalize_uri() {
    let pop_key = generate_signing_key();
    let http_auth = SharedHostHttpAuth::new("host".into(), pop_key.clone(), "sub".into());
    let live = new_shared_live_edit();
    let canonical_uri = format!("alch:///blob/{SEEDED_HEX}");
    let mixed_uri = format!("alch:///blob/{}", SEEDED_HEX.to_ascii_uppercase());
    let foreign_uri = format!("alch:///blob/{FOREIGN_HEX}");
    {
        let Ok(mut led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert!(led.note_spawn_with_parent(
            200,
            0,
            0,
            [1.0, 1.0, 1.0, 1.0],
            SEEDED_HEX.to_string(),
        ));
        assert!(led.note_spawn_with_parent(201, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led
            .apply_attach_component(201, 3810, ComponentKind::Texture2D)
            .is_success());
    }
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: None,
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let actor = 9u64;

    // 1) Batch attempting SetField(BLAKE3, foreign) + SetField(TEXTURE_2D_ASSET_URI, foreign)
    //    must reject with AUTH (no same-batch ownership laundering) and roll back atomically.
    let ops_launder = vec![
        BatchSubOp::SetField(EditSetField {
            entity_id: 201,
            field_id: edit_field_id::BLAKE3,
            value: FOREIGN_HEX.as_bytes().to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
        BatchSubOp::SetField(EditSetField {
            entity_id: 201,
            field_id: edit_field_id::TEXTURE_2D_ASSET_URI,
            value: foreign_uri.as_bytes().to_vec(),
            expected_value_hash: vec![],
            component_id: 3810,
        }),
    ];
    let bad_batch_prop = make_proposal(1, Op::SetField(EditSetField::default()));
    let Ok((Some(rej_batch), None)) = apply_batch(
        &bad_batch_prop,
        ops_launder,
        &shared_scene,
        &live,
        actor,
        "editor-sub",
        true,
    ) else {
        panic!("expected AUTH reject for foreign Texture2D batch");
    };
    assert!(!rej_batch.accepted);
    assert_eq!(rej_batch.reject_reason, edit_reject::AUTH);
    {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert_eq!(texture_2d_asset_uri(led.store(), 3810), None);
    }

    // 2) Batch with room-known mixed-case Texture2D URI commits and canonicalizes EditCommit + SceneStore.
    let ops_ok = vec![BatchSubOp::SetField(EditSetField {
        entity_id: 201,
        field_id: edit_field_id::TEXTURE_2D_ASSET_URI,
        value: mixed_uri.as_bytes().to_vec(),
        expected_value_hash: vec![],
        component_id: 3810,
    })];
    let ok_batch_prop = make_proposal(2, Op::SetField(EditSetField::default()));
    let Ok((Some(ok_batch), None)) = apply_batch(
        &ok_batch_prop,
        ops_ok,
        &shared_scene,
        &live,
        actor,
        "editor-sub",
        true,
    ) else {
        panic!("expected commit for room-known Texture2D batch");
    };
    assert!(ok_batch.accepted);
    match ok_batch.ops.first().and_then(|o| o.op.as_ref()) {
        Some(Op::SetField(sf)) => assert_eq!(sf.value, canonical_uri.as_bytes()),
        other => panic!("expected canonicalized SetField in batch EditCommit, got {other:?}"),
    }
    {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert_eq!(
            texture_2d_asset_uri(led.store(), 3810),
            Some(canonical_uri.as_str())
        );
    }

    // Helper to build a valid EditSpawnPrefab carrying a Texture2D component with `uri`.
    let mk_spawn = |uri: &str| {
        let mut src = alchemy_shared_sim::SceneStore::new();
        let ts = alchemy_shared_sim::OpTimestamp::new(1, 1);
        assert!(src
            .apply(alchemy_shared_sim::CrdtOp::SpawnNode {
                node: 10,
                parent: None,
                ts,
            })
            .is_success());
        assert!(src
            .apply(alchemy_shared_sim::CrdtOp::AttachComponent {
                owner: 10,
                component_id: 100,
                kind: ComponentKind::Texture2D,
                ts,
            })
            .is_success());
        assert!(src
            .apply(alchemy_shared_sim::CrdtOp::SetComponentProperty {
                component_id: 100,
                prop_key: edit_field_id::TEXTURE_2D_ASSET_URI,
                value: alchemy_shared_sim::PropValue::Bytes(uri.as_bytes().to_vec()),
                ts,
            })
            .is_success());
        let poses = std::collections::HashMap::from([(
            10u32,
            alchemy_shared_sim::PrefabNodeTrs::default(),
        )]);
        let Some(doc) = alchemy_shared_sim::export_subtree_prefab_document(&src, 10, |eid| {
            poses.get(&eid).copied()
        }) else {
            panic!("export Texture2D prefab doc");
        };
        doc.to_edit_spawn_prefab(0, [0.0, 1.0, 0.0], String::new())
    };

    // 3) SpawnPrefab with unticketed foreign Texture2D URI rejects AUTH.
    let foreign_spawn = mk_spawn(&foreign_uri);
    let foreign_prop = make_proposal(3, Op::SpawnPrefab(foreign_spawn.clone()));
    let Ok((Some(rej_sp), None)) = apply_spawn_prefab(
        &foreign_prop,
        foreign_spawn,
        "local",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        actor,
    ) else {
        panic!("expected AUTH reject for foreign Texture2D prefab");
    };
    assert!(!rej_sp.accepted);
    assert_eq!(rej_sp.reject_reason, edit_reject::AUTH);

    // 4) SpawnPrefab with room-known mixed-case Texture2D URI succeeds and canonicalizes
    //    both SceneStore and broadcast EditCommit payload.
    let ok_spawn = mk_spawn(&mixed_uri);
    let ok_prop = make_proposal(4, Op::SpawnPrefab(ok_spawn.clone()));
    let Ok((None, Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { proposal, plan, .. })))) =
        apply_spawn_prefab(
            &ok_prop,
            ok_spawn,
            "local",
            "http://127.0.0.1:9",
            "tok",
            &pop_key,
            &http_auth,
            &shared_scene,
            &live,
            actor,
        )
    else {
        panic!("expected ReadyLiveEdit::SpawnPrefab for room-known Texture2D prefab");
    };
    let new_cid = plan.remap.component_map[0].1;
    match proposal.ops.first().and_then(|o| o.op.as_ref()) {
        Some(Op::SpawnPrefab(sp)) => {
            let bytes = match sp.components[0].props[0].value.as_ref() {
                Some(alchemy_protocol::prefab_spawn_prop::Value::BytesVal(b)) => b.as_slice(),
                other => panic!("expected BytesVal in SpawnPrefab prop, got {other:?}"),
            };
            assert_eq!(bytes, canonical_uri.as_bytes());
        }
        other => panic!("expected SpawnPrefab in broadcast proposal, got {other:?}"),
    }
    {
        let Ok(led) = live.lock() else {
            panic!("ledger lock poisoned");
        };
        assert_eq!(
            texture_2d_asset_uri(led.store(), new_cid),
            Some(canonical_uri.as_str())
        );
    }
}
