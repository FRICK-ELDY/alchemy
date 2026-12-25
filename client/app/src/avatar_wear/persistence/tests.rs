//! Unit & local-HTTP integration tests for Drive avatar round-trip, `equipped_avatar`
//! persistence, auto-restore, `AssetsOperatorGate`, and generation fencing (s-1155).

#![forbid(unsafe_code)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, export_subtree_prefab_document, remap_subtree_prefab,
    ComponentKind, CrdtOp, ExternalRefPolicy, OpTimestamp, PrefabNodeTrs, PropValue, SceneStore,
};

use crate::api::equipped_avatar::{
    delete_equipped_avatar_checked, get_equipped_avatar_checked, put_equipped_avatar_checked,
    EquippedAvatarRecord,
};
use crate::api::operator::{AssetsOperatorGate, PreConnectDecision, PreConnectMismatch};
use crate::avatar_wear::publish::build_avatar_wear_batch_ops;
use crate::inventory::{subtree_prefab_from_v2_json, subtree_prefab_to_v2_payload_json};
use crate::prefs::operator::Endpoints;
use crate::scene::SharedState;

use super::persist::persist_worn_avatar_sync;
use super::restore::prepare_restore_spawn_doc;
use super::state::{persistence_fence_is_current, AccountScopeKey, WearPersistPayload};

const HEX_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEX_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

type MockServerHandle = (String, Arc<AtomicUsize>, thread::JoinHandle<()>);

fn seed_avatar_entity(store: &mut SceneStore, eid: u32, owner_sub: &str, blake3_hex: &str) {
    let mut ts = 100u64;
    let mut next_ts = || {
        ts += 1;
        OpTimestamp::new(ts, 1)
    };
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(),
        node: eid,
        parent: None,
    });
    let _ = store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: eid,
        prop_key: fid::NODE_NAME,
        value: PropValue::Bytes(b"TestAvatar".to_vec()),
    });
    let _ = store.apply_sparse(CrdtOp::SetProperty {
        ts: next_ts(),
        node: eid,
        prop_key: fid::NODE_ACTIVE,
        value: PropValue::Bool(true),
    });
    let cid_obj = u64::from(eid) * 10 + 1;
    let cid_avatar = u64::from(eid) * 10 + 2;
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        component_id: cid_obj,
        owner: eid,
        kind: ComponentKind::ObjectRoot,
    });
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        component_id: cid_avatar,
        owner: eid,
        kind: ComponentKind::AvatarRoot,
    });
    for (prop_key, value) in [
        (
            fid::AVATAR_ASSET_URI,
            PropValue::Bytes(format!("alch:///blob/{blake3_hex}").into_bytes()),
        ),
        (
            fid::AVATAR_OWNER_SUB,
            PropValue::Bytes(owner_sub.as_bytes().to_vec()),
        ),
        (fid::AVATAR_EYE_HEIGHT_M, PropValue::F32(1.58)),
        (fid::AVATAR_SCHEMA_VERSION, PropValue::U32(1)),
    ] {
        let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(),
            component_id: cid_avatar,
            prop_key,
            value,
        });
    }
}

fn test_shared_state(assets_url: &str, sub: &str, token: Option<&str>) -> SharedState {
    let shared = SharedState::new_for_test();
    shared.apply_endpoints(&Endpoints {
        auth_url: "http://127.0.0.1:4002".into(),
        world_url: "http://127.0.0.1:4003".into(),
        assets_url: assets_url.into(),
        zenoh_connect: "tcp/127.0.0.1:7447".into(),
    });
    if let Ok(mut auth) = shared.auth.lock() {
        auth.local_sub = Some(sub.into());
        auth.access_token = token.map(str::to_string);
    }
    shared
}

fn spawn_mock_http_server(
    responses: Vec<(u16, String)>,
) -> Result<MockServerHandle, Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let url = format!("http://{addr}");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);
    let handle = thread::spawn(move || {
        for (status, body) in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(200)));
            let mut req_buf = Vec::with_capacity(4096);
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&chunk[..n]);
                if let Some(hdr_end) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let hdr_str = String::from_utf8_lossy(&req_buf[..hdr_end]);
                    let content_len = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if req_buf.len() >= hdr_end + 4 + content_len {
                        break;
                    }
                }
            }
            let reason = match status {
                200 => "OK",
                204 => "No Content",
                302 => "Found",
                403 => "Forbidden",
                404 => "Not Found",
                500 => "Internal Server Error",
                _ => "OK",
            };
            let extra = if status == 302 {
                "Location: http://evil.example/steal\r\n"
            } else {
                ""
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    Ok((url, hits, handle))
}

#[test]
fn drive_put_back_take_out_and_trigger_wear_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = SceneStore::new();
    seed_avatar_entity(&mut store, 500, "alice", HEX_A);

    let Some(doc) = export_subtree_prefab_document(&store, 500, |_| Some(PrefabNodeTrs::default()))
    else {
        panic!("expected avatar subtree export");
    };
    let children = doc.referenced_blob_children();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].1, HEX_A);
    assert_eq!(doc.avatar_root_blake3().as_deref(), Some(HEX_A));

    let v2_json = subtree_prefab_to_v2_payload_json(&doc)?;
    let Some(subtree_val) = v2_json.get("subtree") else {
        panic!("missing subtree field in v2 payload");
    };
    let mut restored_doc = subtree_prefab_from_v2_json(subtree_val)?;
    assert!(restored_doc.stamp_avatar_root_owner_sub("bob"));

    let mut room2 = SceneStore::new();
    let _ = room2.apply_sparse(CrdtOp::SpawnNode {
        ts: OpTimestamp::new(10, 1),
        node: 100,
        parent: None,
    });
    let mut next_eid = 700u32;
    let mut next_cid = 7000u64;
    let proto = restored_doc.to_edit_spawn_prefab(0, [0.0, 0.0, 0.0], "ticket".into());
    let Some(spawned_doc) = alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(&proto)
    else {
        panic!("spawned prefab validation failed");
    };
    let Some(plan) = remap_subtree_prefab(
        &spawned_doc.prefab,
        None,
        || {
            let id = next_eid;
            next_eid += 1;
            Some(id)
        },
        || {
            let id = next_cid;
            next_cid += 1;
            Some(id)
        },
        ExternalRefPolicy::Clear,
        OpTimestamp::new(20, 1),
    ) else {
        panic!("remap_subtree_prefab failed");
    };
    assert!(apply_duplicate_plan_sparse(&mut room2, &plan));
    let ops = build_avatar_wear_batch_ops(&room2, 100, plan.remap.root_entity_id, "bob", || 9001)?;
    assert_eq!(ops.len(), 3);
    Ok(())
}

#[test]
fn equipped_avatar_put_get_delete_and_world_move_restore_work(
) -> Result<(), Box<dyn std::error::Error>> {
    let mut store = SceneStore::new();
    seed_avatar_entity(&mut store, 500, "alice", HEX_A);
    let Some(doc) = export_subtree_prefab_document(&store, 500, |_| Some(PrefabNodeTrs::default()))
    else {
        panic!("export failed");
    };
    let subtree_val = subtree_prefab_to_v2_payload_json(&doc)?
        .get("subtree")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let put_back_resp = serde_json::json!({
        "node": {"node_id": "node-avatar-1", "kind": "prefab", "name": "TestAvatar", "blake3": HEX_B}
    })
    .to_string();
    let equipped_resp = serde_json::json!({
        "equipped_avatar": {
            "drive_node_id": "node-avatar-1", "updated_at": "2026-12-25T10:00:00Z",
            "blake3s": [HEX_A], "subtree": subtree_val,
            "spawn_ticket": "jwt-spawn-ticket-room-2", "expires_in": 60
        }
    })
    .to_string();

    let (url, hits, handle) = spawn_mock_http_server(vec![
        (200, put_back_resp),
        (200, equipped_resp.clone()),
        (200, equipped_resp),
        (204, String::new()),
    ])?;
    let shared = test_shared_state(&url, "alice", Some("access-jwt-alice"));
    let Some(scope) = AccountScopeKey::new(&url, "alice") else {
        panic!("expected valid scope");
    };
    let payload = WearPersistPayload {
        avatar_blake3: HEX_A.to_string(),
        display_name: "TestAvatar".to_string(),
        subtree_doc: doc,
        scope: scope.clone(),
        auth_work_epoch: shared.auth_work_epoch(),
        persistence_gen: shared.avatar_wear.persistence.generation(),
        assets_gate_gen: shared.assets_operator_gate_gen(),
    };

    assert_eq!(
        persist_worn_avatar_sync(&shared, &payload)?.as_deref(),
        Some("node-avatar-1")
    );
    assert_eq!(
        shared
            .avatar_wear
            .persistence
            .get_cached_drive_node_id(&scope, HEX_A)
            .as_deref(),
        Some("node-avatar-1")
    );

    shared.avatar_wear.clear_room_state();
    let Some(rec) = get_equipped_avatar_checked(
        &shared.assets_operator_gate,
        &url,
        "access-jwt-alice",
        Some("room-2"),
    )?
    else {
        panic!("expected equipped avatar record");
    };
    let Some((restore_doc, ticket, b3, nid)) = prepare_restore_spawn_doc(
        &shared,
        &scope,
        shared.auth_work_epoch(),
        shared.avatar_wear.persistence.generation(),
        shared.assets_operator_gate_gen(),
        rec,
    ) else {
        panic!("expected valid restore spawn doc");
    };
    assert_eq!(ticket, "jwt-spawn-ticket-room-2");
    assert_eq!(b3, HEX_A);
    assert_eq!(nid, "node-avatar-1");
    assert_eq!(restore_doc.avatar_root_blake3().as_deref(), Some(HEX_A));

    delete_equipped_avatar_checked(&shared.assets_operator_gate, &url, "access-jwt-alice")?;
    let _ = handle.join();
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    Ok(())
}

#[test]
fn gate_blocked_logout_account_switch_and_delayed_responses_fail_closed(
) -> Result<(), Box<dyn std::error::Error>> {
    let (url, hits, _handle) = spawn_mock_http_server(vec![(200, "{}".into())])?;
    let gate = AssetsOperatorGate::new();
    let gen = gate.retarget("http://127.0.0.1:4002", "http://127.0.0.1:4003", &url);
    assert!(gate.record_decision(
        gen,
        "http://127.0.0.1:4002",
        "http://127.0.0.1:4003",
        &url,
        &PreConnectDecision::Mismatch(PreConnectMismatch::AssetsOperatorDisagree {
            auth_world_operator_id: "op-a".into(),
            assets_operator_id: "op-b".into(),
        }),
    ));
    assert!(get_equipped_avatar_checked(&gate, &url, "tok", Some("room-1")).is_err());
    assert!(put_equipped_avatar_checked(&gate, &url, "tok", "node-1").is_err());
    assert!(delete_equipped_avatar_checked(&gate, &url, "tok").is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    let shared = test_shared_state(&url, "alice", None);
    let Some(scope_alice) = AccountScopeKey::new(&url, "alice") else {
        panic!("scope alice");
    };
    let old_epoch = shared.auth_work_epoch();
    let old_pgen = shared.avatar_wear.persistence.generation();
    let old_ggen = shared.assets_operator_gate_gen();
    assert!(shared.avatar_wear.persistence.insert_cached_drive_node_id(
        old_pgen,
        scope_alice.clone(),
        HEX_A,
        "alice-node".into(),
    ));
    assert!(persistence_fence_is_current(
        &shared,
        &scope_alice,
        old_epoch,
        old_pgen,
        old_ggen
    ));

    shared.avatar_wear.clear_account_state();
    if let Ok(mut auth) = shared.auth.lock() {
        auth.local_sub = Some("bob".into());
    }
    assert!(shared
        .avatar_wear
        .persistence
        .get_cached_drive_node_id(&scope_alice, HEX_A)
        .is_none());
    assert!(!shared.avatar_wear.persistence.insert_cached_drive_node_id(
        old_pgen,
        scope_alice.clone(),
        HEX_A,
        "stale-alice-node".into(),
    ));
    let stale_rec = EquippedAvatarRecord {
        drive_node_id: "alice-node".into(),
        updated_at: "2026-12-25T10:00:00Z".into(),
        blake3s: vec![HEX_A.into()],
        subtree: None,
        spawn_ticket: Some("ticket".into()),
        expires_in: Some(60),
    };
    assert!(prepare_restore_spawn_doc(
        &shared,
        &scope_alice,
        old_epoch,
        old_pgen,
        old_ggen,
        stale_rec,
    )
    .is_none());
    Ok(())
}

#[test]
fn restore_deleted_null_redirect_and_server_error_fallback_to_default(
) -> Result<(), Box<dyn std::error::Error>> {
    let (url, _hits, handle) = spawn_mock_http_server(vec![
        (200, r#"{"equipped_avatar":null}"#.into()),
        (302, String::new()),
        (500, r#"{"error":"internal"}"#.into()),
    ])?;
    let gate = AssetsOperatorGate::new();
    let _ = gate.retarget("http://127.0.0.1:4002", "http://127.0.0.1:4003", &url);

    assert!(get_equipped_avatar_checked(&gate, &url, "tok", Some("room-1"))?.is_none());
    assert!(get_equipped_avatar_checked(&gate, &url, "tok", Some("room-1")).is_err());
    assert!(get_equipped_avatar_checked(&gate, &url, "tok", Some("room-1")).is_err());
    let _ = handle.join();
    Ok(())
}

#[test]
fn stale_cached_drive_node_404_invalidates_and_resaves() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = SceneStore::new();
    seed_avatar_entity(&mut store, 500, "alice", HEX_A);
    let Some(doc) = export_subtree_prefab_document(&store, 500, |_| Some(PrefabNodeTrs::default()))
    else {
        panic!("export failed");
    };
    let subtree_val = subtree_prefab_to_v2_payload_json(&doc)?
        .get("subtree")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let put_back_resp = serde_json::json!({
        "node": {"node_id": "node-fresh", "kind": "prefab", "name": "TestAvatar", "blake3": HEX_B}
    })
    .to_string();
    let eq_resp = serde_json::json!({
        "equipped_avatar": {
            "drive_node_id": "node-fresh", "updated_at": "2026-12-25T10:05:00Z",
            "blake3s": [HEX_A], "subtree": subtree_val, "spawn_ticket": null, "expires_in": null
        }
    })
    .to_string();
    let (url, hits, handle) = spawn_mock_http_server(vec![
        (404, r#"{"error":"not_found"}"#.into()),
        (200, put_back_resp),
        (200, eq_resp),
    ])?;
    let shared = test_shared_state(&url, "alice", Some("jwt-alice"));
    let Some(scope) = AccountScopeKey::new(&url, "alice") else {
        panic!("scope");
    };
    let pgen = shared.avatar_wear.persistence.generation();
    assert!(shared.avatar_wear.persistence.insert_cached_drive_node_id(
        pgen,
        scope.clone(),
        HEX_A,
        "node-deleted".into(),
    ));
    let payload = WearPersistPayload {
        avatar_blake3: HEX_A.to_string(),
        display_name: "TestAvatar".to_string(),
        subtree_doc: doc,
        scope: scope.clone(),
        auth_work_epoch: shared.auth_work_epoch(),
        persistence_gen: pgen,
        assets_gate_gen: shared.assets_operator_gate_gen(),
    };
    assert_eq!(
        persist_worn_avatar_sync(&shared, &payload)?.as_deref(),
        Some("node-fresh")
    );
    assert_eq!(
        shared
            .avatar_wear
            .persistence
            .get_cached_drive_node_id(&scope, HEX_A)
            .as_deref(),
        Some("node-fresh")
    );
    let _ = handle.join();
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    Ok(())
}
