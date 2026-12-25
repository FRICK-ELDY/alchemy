//! Unit & integration tests for s-1148 owner-only avatar summon / wear ACL and volatile Save filtering.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::prefab_spawn_prop::Value as PrefabPropVal;
use alchemy_protocol::sim_capability::intent_caps_for_role;
use alchemy_protocol::wire_crypto::{sign_edit_proposal, SigningKey};
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_avatar_eye_height_m, encode_entity_ref, EditAttachComponent,
    EditCommit, EditDetachComponent, EditOp, EditProposal, EditSetComponentEnabled, EditSetField,
    EditSpawnPrefab, InputEvent, Message, PrefabSpawnComponent, PrefabSpawnNode, PrefabSpawnProp,
    RenderFrame, USER_ROOT_ENTITY_FIRST,
};
use alchemy_shared_sim::{entity_avatar_wearer_view, ComponentKind, PropValue};
use anyhow::Result;

use super::super::super::commit::ReadyEdit;
use super::super::super::listener::process_proposal_with_presence;
use super::super::super::save::save_patches_from_ledger;
use super::super::super::SharedLiveEdit;
use super::super::logic_ring1_target_allowed;
use crate::control_rate::SharedControlRate;
use crate::live_edit::LiveEditLedger;
use crate::presence::PresenceIntents;
use crate::room_token::{RoomScene, SharedHostHttpAuth};
use crate::session::{PendingBind, SessionTable};

const ROOM_ID: &str = "room-s1148";
const AVATAR_HEX_ALICE_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AVATAR_HEX_ALICE_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const AVATAR_HEX_BOB: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const AVATAR_HEX_UNVERIFIED: &str =
    "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn fake_spawn_ticket(sub: &str, room_id: &str, blake3_hex: &str) -> String {
    use base64::Engine as _;
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() + 600)
        .unwrap_or(4_000_000_000);
    let hdr = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#);
    let body = serde_json::json!({
        "typ": "spawn_ticket",
        "aud": "alchemy-world-spawn",
        "sub": sub,
        "room_id": room_id,
        "exp": exp,
        "blake3s": [blake3_hex],
    });
    let pay = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&body).unwrap_or_default());
    format!("{hdr}.{pay}.sig")
}

struct AvatarTestRig {
    alice_key: SigningKey,
    bob_key: SigningKey,
    guest_key: SigningKey,
    unauth_key: SigningKey,
    alice_root: u32,
    bob_root: u32,
    sessions: Arc<Mutex<SessionTable>>,
    presence: Arc<Mutex<PresenceIntents>>,
    http_auth: SharedHostHttpAuth,
    shared_scene: Arc<RwLock<RoomScene>>,
    live_edit: SharedLiveEdit,
    force_reseal: AtomicBool,
    snapshot_cache: Arc<Mutex<RenderFrame>>,
}

fn seed_avatar_root(led: &mut LiveEditLedger, eid: u32, cid: u64, owner: &str, hex_b3: &str) {
    assert!(led.note_spawn_with_parent(eid, 0, 0, [1.0; 4], format!("Avatar_{eid}")));
    assert!(led
        .apply_attach_component(eid, cid, ComponentKind::AvatarRoot)
        .is_success());
    assert!(led
        .apply_set_component_field(
            cid,
            edit_field_id::AVATAR_OWNER_SUB,
            PropValue::Bytes(owner.as_bytes().to_vec()),
        )
        .is_success());
    assert!(led
        .apply_set_component_field(
            cid,
            edit_field_id::AVATAR_ASSET_URI,
            PropValue::Bytes(format!("alch:///blob/{hex_b3}").into_bytes()),
        )
        .is_success());
}

fn setup_rig() -> AvatarTestRig {
    let (alice_key, bob_key, guest_key, unauth_key) = (
        signing_key(1),
        signing_key(2),
        signing_key(3),
        signing_key(4),
    );
    let mut sessions = SessionTable::default();
    let now = Instant::now();
    let bind = |table: &mut SessionTable, key: &SigningKey, sub: &str, role: &str| {
        let ev = InputEvent {
            session_pub: key.verifying_key().to_bytes().to_vec(),
            intent_seq: 1,
            ..Default::default()
        };
        let _ = table.commit_bind(
            &ev,
            PendingBind {
                sub: sub.to_string(),
                jti: format!("jti-{sub}"),
                caps: intent_caps_for_role(role),
                role: role.to_string(),
            },
        );
    };
    bind(&mut sessions, &alice_key, "alice", "host");
    bind(&mut sessions, &bob_key, "bob", "editor");
    bind(&mut sessions, &guest_key, "guest", "guest");

    let mut presence = PresenceIntents::with_slots(4);
    let Some(alice_slot) = presence.assign_or_lookup("alice", "jti-alice", now) else {
        panic!("expected alice presence slot");
    };
    let Some(bob_slot) = presence.assign_or_lookup("bob", "jti-bob", now) else {
        panic!("expected bob presence slot");
    };
    let alice_root = USER_ROOT_ENTITY_FIRST + alice_slot as u32;
    let bob_root = USER_ROOT_ENTITY_FIRST + bob_slot as u32;

    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(alice_root, 0, 0, [1.0; 4], "AliceRoot".into()));
    assert!(led.note_spawn_with_parent(bob_root, 0, 0, [1.0; 4], "BobRoot".into()));
    seed_avatar_root(&mut led, 500, 5000, "alice", AVATAR_HEX_ALICE_A);
    seed_avatar_root(&mut led, 501, 5001, "alice", AVATAR_HEX_ALICE_B);
    seed_avatar_root(&mut led, 600, 6000, "bob", AVATAR_HEX_BOB);
    led.pending_asset_tickets.insert(
        AVATAR_HEX_UNVERIFIED.to_string(),
        fake_spawn_ticket("bob", ROOM_ID, AVATAR_HEX_UNVERIFIED),
    );

    let scene = RoomScene {
        revision: 1,
        owner_sub: Some("alice".to_string()),
        ..Default::default()
    };
    let http_auth = SharedHostHttpAuth::new("tok".into(), signing_key(9), "alice".into());
    AvatarTestRig {
        alice_key,
        bob_key,
        guest_key,
        unauth_key,
        alice_root,
        bob_root,
        sessions: Arc::new(Mutex::new(sessions)),
        presence: Arc::new(Mutex::new(presence)),
        http_auth,
        shared_scene: Arc::new(RwLock::new(scene)),
        live_edit: Arc::new(Mutex::new(led)),
        force_reseal: AtomicBool::new(false),
        snapshot_cache: Arc::new(Mutex::new(RenderFrame::default())),
    }
}

fn send_ops(
    rig: &AvatarTestRig,
    key: &SigningKey,
    seq: u64,
    ops: Vec<Op>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut prop = EditProposal {
        room_id: ROOM_ID.to_string(),
        session_pub: key.verifying_key().to_bytes().to_vec(),
        control_seq: seq,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        ..Default::default()
    };
    sign_edit_proposal(key, &mut prop);
    let rate = SharedControlRate::new_shared();
    process_proposal_with_presence(
        &prop.encode_to_vec(),
        ROOM_ID,
        "http://127.0.0.1:9",
        &rig.sessions,
        Some(&rig.presence),
        &rig.http_auth,
        &rig.shared_scene,
        &rig.live_edit,
        &rate,
        &rig.force_reseal,
        &rig.snapshot_cache,
    )
}

fn avatar_prefab_op(owner_sub: Option<&str>, uri: &str, ticket: &str) -> EditSpawnPrefab {
    let mut props = vec![PrefabSpawnProp {
        prop_key: edit_field_id::AVATAR_ASSET_URI,
        value: Some(PrefabPropVal::BytesVal(uri.as_bytes().to_vec())),
    }];
    if let Some(sub) = owner_sub {
        props.push(PrefabSpawnProp {
            prop_key: edit_field_id::AVATAR_OWNER_SUB,
            value: Some(PrefabPropVal::BytesVal(sub.as_bytes().to_vec())),
        });
    }
    EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        nodes: vec![PrefabSpawnNode {
            local_entity_id: 1,
            parent_local_id: 0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            ..Default::default()
        }],
        components: vec![PrefabSpawnComponent {
            local_component_id: 10,
            owner_local_id: 1,
            component_kind: ComponentKind::AvatarRoot.as_u16() as u32,
            enabled: true,
            props,
        }],
        spawn_ticket: ticket.to_string(),
        ..Default::default()
    }
}

fn assert_auth_reject(res: (Option<EditCommit>, Option<ReadyEdit>)) {
    let Some(c) = res.0 else {
        panic!("expected immediate reject EditCommit");
    };
    assert!(!c.accepted, "expected reject, got accepted");
    assert_eq!(c.reject_reason, edit_reject::AUTH);
}

#[test]
fn s1148_rejects_spoofed_hijacked_and_tampered_avatar_root_and_normalizes_uri() -> Result<()> {
    let rig = setup_rig();

    // 1. Privileged Alice spoofing Bob's sub, missing owner_sub, or spawning AvatarWearer -> AUTH.
    assert_auth_reject(send_ops(
        &rig,
        &rig.alice_key,
        1,
        vec![Op::SpawnPrefab(avatar_prefab_op(
            Some("bob"),
            &format!("alch:///blob/{AVATAR_HEX_ALICE_A}"),
            "",
        ))],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.alice_key,
        2,
        vec![Op::SpawnPrefab(avatar_prefab_op(
            None,
            &format!("alch:///blob/{AVATAR_HEX_ALICE_A}"),
            "",
        ))],
    )?);
    let mut bad_wearer = avatar_prefab_op(
        Some("alice"),
        &format!("alch:///blob/{AVATAR_HEX_ALICE_A}"),
        "",
    );
    bad_wearer.components[0].component_kind = ComponentKind::AvatarWearer.as_u16() as u32;
    assert_auth_reject(send_ops(
        &rig,
        &rig.alice_key,
        3,
        vec![Op::SpawnPrefab(bad_wearer)],
    )?);

    // 2. Bob attempting to hijack Alice's live AvatarRoot blake3 via SpawnPrefab (empty ticket or
    // Alice's ticket) or SetField(AVATAR_ASSET_URI) on Bob's own AvatarRoot -> AUTH.
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        1,
        vec![Op::SpawnPrefab(avatar_prefab_op(
            Some("bob"),
            &format!("alch:///blob/{AVATAR_HEX_ALICE_A}"),
            "",
        ))],
    )?);
    let alice_ticket = fake_spawn_ticket("alice", ROOM_ID, AVATAR_HEX_ALICE_A);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        2,
        vec![Op::SpawnPrefab(avatar_prefab_op(
            Some("bob"),
            &format!("alch:///blob/{AVATAR_HEX_ALICE_A}"),
            &alice_ticket,
        ))],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        3,
        vec![Op::SetField(EditSetField {
            entity_id: 600,
            component_id: 6000,
            field_id: edit_field_id::AVATAR_ASSET_URI,
            value: format!("alch:///blob/{AVATAR_HEX_ALICE_A}").into_bytes(),
            expected_value_hash: vec![],
        })],
    )?);

    // 3. Non-owner Bob tampering with Alice's AvatarRoot -> all AUTH.
    let Some(eye_bytes) = encode_avatar_eye_height_m(1.8) else {
        panic!("expected valid eye height");
    };
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        4,
        vec![Op::SetField(EditSetField {
            entity_id: 500,
            component_id: 5000,
            field_id: edit_field_id::AVATAR_OWNER_SUB,
            value: b"bob".to_vec(),
            expected_value_hash: vec![],
        })],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        5,
        vec![Op::SetField(EditSetField {
            entity_id: 500,
            component_id: 5000,
            field_id: edit_field_id::AVATAR_EYE_HEIGHT_M,
            value: eye_bytes.to_vec(),
            expected_value_hash: vec![],
        })],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        6,
        vec![Op::DetachComponent(EditDetachComponent {
            component_id: 5000,
        })],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        7,
        vec![Op::SetComponentEnabled(EditSetComponentEnabled {
            component_id: 5000,
            enabled: false,
        })],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        8,
        vec![Op::AttachComponent(EditAttachComponent {
            entity_id: 500,
            component_id: 1,
            component_kind: ComponentKind::AvatarRoot.as_u16() as u32,
        })],
    )?);
    // Non-owner Bob cannot Despawn Alice's AvatarRoot entity.
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        9,
        vec![Op::Despawn(alchemy_protocol::EditDespawn {
            entity_id: 500,
        })],
    )?);
    // CoEditor Bob disabling his own AvatarRoot (6000) is NOT locked out from re-enabling it.
    let (Some(bob_dis), _) = send_ops(
        &rig,
        &rig.bob_key,
        10,
        vec![Op::SetComponentEnabled(EditSetComponentEnabled {
            component_id: 6000,
            enabled: false,
        })],
    )?
    else {
        panic!("expected accept for Bob disabling own AvatarRoot");
    };
    assert!(bob_dis.accepted);
    let (Some(bob_en), _) = send_ops(
        &rig,
        &rig.bob_key,
        11,
        vec![Op::SetComponentEnabled(EditSetComponentEnabled {
            component_id: 6000,
            enabled: true,
        })],
    )?
    else {
        panic!("expected accept for Bob re-enabling own AvatarRoot");
    };
    assert!(bob_en.accepted);

    // 4. Uppercase alch:// URI in Alice's AvatarRoot SpawnPrefab is lowercased in broadcast EditCommit.
    let upper_uri = format!("alch:///blob/{}", AVATAR_HEX_ALICE_A.to_ascii_uppercase());
    let (_, ready) = send_ops(
        &rig,
        &rig.alice_key,
        4,
        vec![Op::SpawnPrefab(avatar_prefab_op(
            Some("alice"),
            &upper_uri,
            "",
        ))],
    )?;
    let Some(ReadyEdit::Live(live)) = ready else {
        panic!("expected ReadyEdit::Live for valid Alice AvatarRoot SpawnPrefab");
    };
    let Some(Op::SpawnPrefab(committed)) = live.proposal().ops.first().and_then(|o| o.op.as_ref())
    else {
        panic!("expected committed SpawnPrefab op");
    };
    let uri_bytes = committed.components[0]
        .props
        .iter()
        .find(|p| p.prop_key == edit_field_id::AVATAR_ASSET_URI)
        .and_then(|p| match p.value.as_ref() {
            Some(PrefabPropVal::BytesVal(b)) => Some(b.as_slice()),
            _ => None,
        });
    assert_eq!(
        uri_bytes,
        Some(format!("alch:///blob/{AVATAR_HEX_ALICE_A}").as_bytes())
    );

    // 5. Dual-AST Ring 1 defense-in-depth rejects AvatarRoot / AvatarWearer.
    let led = rig
        .live_edit
        .lock()
        .map_err(|_| anyhow::anyhow!("ledger poisoned"))?;
    assert!(!logic_ring1_target_allowed(
        &led,
        0,
        500,
        Some(ComponentKind::AvatarRoot),
        Some(edit_field_id::AVATAR_EYE_HEIGHT_M),
    ));
    assert!(!logic_ring1_target_allowed(
        &led,
        0,
        rig.alice_root,
        Some(ComponentKind::AvatarWearer),
        Some(edit_field_id::AVATAR_WEARER_ASSET_URI),
    ));
    Ok(())
}

#[test]
fn s1148_rejects_foreign_wear_unsigned_tickets_other_user_root_and_unauth() -> Result<()> {
    let rig = setup_rig();

    let (Some(ok_attach), _) = send_ops(
        &rig,
        &rig.bob_key,
        1,
        vec![Op::AttachComponent(EditAttachComponent {
            entity_id: rig.bob_root,
            component_id: 9100,
            component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
        })],
    )?
    else {
        panic!("expected accept for Bob own user_root attach");
    };
    assert!(ok_attach.accepted);

    // Bob cannot wear Alice's AvatarRoot (by source_node or asset_uri) nor unsigned pending_asset_tickets.
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        2,
        vec![Op::SetField(EditSetField {
            entity_id: rig.bob_root,
            component_id: 9100,
            field_id: edit_field_id::AVATAR_WEARER_SOURCE_NODE,
            value: encode_entity_ref(500).to_vec(),
            expected_value_hash: vec![],
        })],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        3,
        vec![Op::SetField(EditSetField {
            entity_id: rig.bob_root,
            component_id: 9100,
            field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
            value: format!("alch:///blob/{AVATAR_HEX_ALICE_A}").into_bytes(),
            expected_value_hash: vec![],
        })],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        4,
        vec![Op::SetField(EditSetField {
            entity_id: rig.bob_root,
            component_id: 9100,
            field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
            value: format!("alch:///blob/{AVATAR_HEX_UNVERIFIED}").into_bytes(),
            expected_value_hash: vec![],
        })],
    )?);

    // Neither Privileged Alice nor CoEditor Bob may mutate the other's user_root AvatarWearer.
    assert_auth_reject(send_ops(
        &rig,
        &rig.alice_key,
        1,
        vec![Op::AttachComponent(EditAttachComponent {
            entity_id: rig.bob_root,
            component_id: 9101,
            component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
        })],
    )?);
    assert_auth_reject(send_ops(
        &rig,
        &rig.bob_key,
        5,
        vec![Op::AttachComponent(EditAttachComponent {
            entity_id: rig.alice_root,
            component_id: 9102,
            component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
        })],
    )?);

    // Unauthenticated & view-only guest rejected.
    for key in [&rig.unauth_key, &rig.guest_key] {
        assert_auth_reject(send_ops(
            &rig,
            key,
            1,
            vec![Op::AttachComponent(EditAttachComponent {
                entity_id: rig.alice_root,
                component_id: 9103,
                component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
            })],
        )?);
    }
    Ok(())
}

#[test]
fn s1148_allows_owner_wear_atomic_batch_swaps_and_excludes_wearer_from_save() -> Result<()> {
    let rig = setup_rig();
    let set_src = |src: u32| {
        Op::SetField(EditSetField {
            entity_id: rig.alice_root,
            component_id: 9000,
            field_id: edit_field_id::AVATAR_WEARER_SOURCE_NODE,
            value: encode_entity_ref(src).to_vec(),
            expected_value_hash: vec![],
        })
    };
    let set_uri = |hex_b3: &str| {
        Op::SetField(EditSetField {
            entity_id: rig.alice_root,
            component_id: 9000,
            field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
            value: format!("alch:///blob/{hex_b3}").into_bytes(),
            expected_value_hash: vec![],
        })
    };

    // 1. Atomic Batch: attach AvatarWearer + wear Alice Avatar A (500).
    let (Some(c1), _) = send_ops(
        &rig,
        &rig.alice_key,
        1,
        vec![
            Op::AttachComponent(EditAttachComponent {
                entity_id: rig.alice_root,
                component_id: 9000,
                component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
            }),
            set_src(500),
            set_uri(AVATAR_HEX_ALICE_A),
        ],
    )?
    else {
        panic!("expected accept for initial wear batch");
    };
    assert!(c1.accepted);

    // 2. Atomic 1-Batch swap A (500) -> B (501) in order [SOURCE_NODE, ASSET_URI].
    let (Some(c2), _) = send_ops(
        &rig,
        &rig.alice_key,
        2,
        vec![set_src(501), set_uri(AVATAR_HEX_ALICE_B)],
    )?
    else {
        panic!("expected accept for A->B batch swap");
    };
    assert!(c2.accepted);

    // 3. Atomic 1-Batch swap B (501) -> A (500) in reverse order [ASSET_URI, SOURCE_NODE].
    let (Some(c3), _) = send_ops(
        &rig,
        &rig.alice_key,
        3,
        vec![set_uri(AVATAR_HEX_ALICE_A), set_src(500)],
    )?
    else {
        panic!("expected accept for B->A reverse batch swap");
    };
    assert!(c3.accepted);

    // 4. Atomic 1-Batch switch to direct wear [SOURCE_NODE = 0, ASSET_URI = B].
    let (Some(c4), _) = send_ops(
        &rig,
        &rig.alice_key,
        4,
        vec![set_src(0), set_uri(AVATAR_HEX_ALICE_B)],
    )?
    else {
        panic!("expected accept for SOURCE_NODE=0 batch switch");
    };
    assert!(c4.accepted);

    // 5. Mismatched final batch [SOURCE_NODE = 500 (A), ASSET_URI = B] is rejected fail-closed.
    assert_auth_reject(send_ops(
        &rig,
        &rig.alice_key,
        5,
        vec![set_src(500), set_uri(AVATAR_HEX_ALICE_B)],
    )?);
    // Split 2-step mismatch (clear URI, set SOURCE_NODE = 500 (A), then set ASSET_URI = B) is also rejected.
    let (Some(c5), _) = send_ops(
        &rig,
        &rig.alice_key,
        6,
        vec![
            Op::SetField(EditSetField {
                entity_id: rig.alice_root,
                component_id: 9000,
                field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
                value: vec![],
                expected_value_hash: vec![],
            }),
            set_src(500),
        ],
    )?
    else {
        panic!("expected accept for clearing URI + setting source_node=500");
    };
    assert!(c5.accepted);
    assert_auth_reject(send_ops(
        &rig,
        &rig.alice_key,
        7,
        vec![set_uri(AVATAR_HEX_ALICE_B)],
    )?);
    // Restore valid wearing state (SOURCE_NODE = 0, ASSET_URI = B) for view check below.
    let (Some(c6), _) = send_ops(
        &rig,
        &rig.alice_key,
        8,
        vec![set_src(0), set_uri(AVATAR_HEX_ALICE_B)],
    )?
    else {
        panic!("expected accept restoring valid state");
    };
    assert!(c6.accepted);

    // 6. Live view & Room Save exclusion of volatile AvatarWearer while preserving AvatarRoot.
    let led = rig
        .live_edit
        .lock()
        .map_err(|_| anyhow::anyhow!("ledger poisoned"))?;
    let Some(view) = entity_avatar_wearer_view(led.store(), rig.alice_root) else {
        panic!("expected live AvatarWearerView on Alice user_root");
    };
    assert_eq!(view.source_node, 0);

    let scene = rig
        .shared_scene
        .read()
        .map_err(|_| anyhow::anyhow!("scene poisoned"))?;
    let patches = save_patches_from_ledger(&led, &scene, &HashMap::new());
    let Some(comps) = patches.components.as_ref() else {
        panic!("expected Room Save components");
    };
    assert!(comps
        .iter()
        .any(|c| c.kind == ComponentKind::AvatarRoot.as_u16()));
    assert!(!comps
        .iter()
        .any(|c| c.kind == ComponentKind::AvatarWearer.as_u16()));
    Ok(())
}
