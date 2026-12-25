//! Integration tests for s-1154 summoned-avatar wear commit + post-commit preview despawn
//! and non-owner fail-closed rejection preserving prior avatar & preview entity.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::sim_capability::intent_caps_for_role;
use alchemy_protocol::wire_crypto::{sign_edit_proposal, SigningKey};
use alchemy_protocol::{
    edit_field_id, edit_reject, encode_blake3_hex_32, encode_entity_ref, EditAttachComponent,
    EditCommit, EditDespawn, EditOp, EditProposal, EditSetField, InputEvent, Message, RenderFrame,
    USER_ROOT_ENTITY_FIRST,
};
use alchemy_shared_sim::{entity_avatar_wearer_view, ComponentKind, PropValue};
use anyhow::{anyhow, Result};

use super::super::super::commit::ReadyEdit;
use super::super::super::listener::process_proposal_with_presence;
use super::super::super::SharedLiveEdit;
use crate::control_rate::SharedControlRate;
use crate::live_edit::LiveEditLedger;
use crate::presence::PresenceIntents;
use crate::room_token::{RoomScene, SharedHostHttpAuth};
use crate::session::{PendingBind, SessionTable};

const ROOM_ID: &str = "room-s1154";
const HEX_ALICE_PREVIEW: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const HEX_BOB_PRIOR: &str = "2222222222222222222222222222222222222222222222222222222222222222";

struct WearFlowRig {
    alice_key: SigningKey,
    bob_key: SigningKey,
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
    led.session_created_nodes.insert(eid);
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

fn build_rig() -> Result<WearFlowRig> {
    let alice_key = SigningKey::from_bytes(&[0x41; 32]);
    let bob_key = SigningKey::from_bytes(&[0x42; 32]);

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

    let mut presence = PresenceIntents::with_slots(4);
    let Some(alice_slot) = presence.assign_or_lookup("alice", "jti-alice", now) else {
        return Err(anyhow!("expected alice presence slot"));
    };
    let Some(bob_slot) = presence.assign_or_lookup("bob", "jti-bob", now) else {
        return Err(anyhow!("expected bob presence slot"));
    };
    let alice_root = USER_ROOT_ENTITY_FIRST + alice_slot as u32;
    let bob_root = USER_ROOT_ENTITY_FIRST + bob_slot as u32;

    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(alice_root, 0, 0, [1.0; 4], "User_alice".into()));
    assert!(led.note_spawn_with_parent(bob_root, 0, 0, [1.0; 4], "User_bob".into()));

    // Alice's summoned preview avatar (500) and Bob's own avatar (501).
    seed_avatar_root(&mut led, 500, 5000, "alice", HEX_ALICE_PREVIEW);
    seed_avatar_root(&mut led, 501, 5001, "bob", HEX_BOB_PRIOR);

    let scene = RoomScene {
        revision: 1,
        owner_sub: Some("alice".to_string()),
        ..Default::default()
    };
    let http_auth = SharedHostHttpAuth::new(
        "tok".into(),
        SigningKey::from_bytes(&[0x49; 32]),
        "alice".into(),
    );

    Ok(WearFlowRig {
        alice_key,
        bob_key,
        alice_root,
        bob_root,
        sessions: Arc::new(Mutex::new(sessions)),
        presence: Arc::new(Mutex::new(presence)),
        http_auth,
        shared_scene: Arc::new(RwLock::new(scene)),
        live_edit: Arc::new(Mutex::new(led)),
        force_reseal: AtomicBool::new(false),
        snapshot_cache: Arc::new(Mutex::new(RenderFrame::default())),
    })
}

fn send_ops(
    rig: &WearFlowRig,
    key: &SigningKey,
    seq: u64,
    ops: Vec<Op>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let mut prop = EditProposal {
        room_id: ROOM_ID.to_string(),
        op_id: seq,
        base_scene_rev: 0,
        session_pub: key.verifying_key().to_bytes().to_vec(),
        control_seq: seq,
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
        sig: vec![],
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

#[test]
fn s1154_owner_wear_batch_then_preview_despawn_and_non_owner_reject_preserves_state() -> Result<()>
{
    let rig = build_rig()?;

    // 1. Bob first equips his own avatar (501) so we can verify his prior avatar survives rejection.
    let (Some(bob_init), _) = send_ops(
        &rig,
        &rig.bob_key,
        1,
        vec![
            Op::AttachComponent(EditAttachComponent {
                entity_id: rig.bob_root,
                component_id: 9100,
                component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
            }),
            Op::SetField(EditSetField {
                entity_id: rig.bob_root,
                component_id: 9100,
                field_id: edit_field_id::AVATAR_WEARER_SOURCE_NODE,
                value: encode_entity_ref(0).to_vec(),
                expected_value_hash: vec![],
            }),
            Op::SetField(EditSetField {
                entity_id: rig.bob_root,
                component_id: 9100,
                field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
                value: format!("alch:///blob/{HEX_BOB_PRIOR}").into_bytes(),
                expected_value_hash: vec![],
            }),
        ],
    )?
    else {
        return Err(anyhow!("expected EditCommit for Bob's initial wear"));
    };
    assert!(bob_init.accepted);

    // 2. Tampered client: Bob sends a direct EditProposal attempting to wear Alice's preview (500).
    // host-server MUST reject fail-closed with AUTH, keeping Bob's prior avatar AND Alice's preview.
    let (Some(bob_hijack), _) = send_ops(
        &rig,
        &rig.bob_key,
        2,
        vec![
            Op::SetField(EditSetField {
                entity_id: rig.bob_root,
                component_id: 9100,
                field_id: edit_field_id::AVATAR_WEARER_SOURCE_NODE,
                value: encode_entity_ref(0).to_vec(),
                expected_value_hash: vec![],
            }),
            Op::SetField(EditSetField {
                entity_id: rig.bob_root,
                component_id: 9100,
                field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
                value: format!("alch:///blob/{HEX_ALICE_PREVIEW}").into_bytes(),
                expected_value_hash: vec![],
            }),
        ],
    )?
    else {
        return Err(anyhow!("expected reject EditCommit for Bob hijack attempt"));
    };
    assert!(!bob_hijack.accepted);
    assert_eq!(bob_hijack.reject_reason, edit_reject::AUTH);

    {
        let led = rig
            .live_edit
            .lock()
            .map_err(|_| anyhow!("live_edit poisoned"))?;
        let Some(bob_view) = entity_avatar_wearer_view(led.store(), rig.bob_root) else {
            return Err(anyhow!("Bob's prior AvatarWearer must remain intact"));
        };
        assert_eq!(encode_blake3_hex_32(&bob_view.blake3), HEX_BOB_PRIOR);
        assert!(
            led.store().is_live(500),
            "Alice's summoned preview must remain live after Bob's rejected wear"
        );
    }

    // 3. Owner Alice sends the exact s-1154 wear batch (Attach + SOURCE_NODE=0 + ASSET_URI),
    // then after EditCommit(accepted=true) despawns her summoned preview (500).
    let (Some(alice_wear), _) = send_ops(
        &rig,
        &rig.alice_key,
        1,
        vec![
            Op::AttachComponent(EditAttachComponent {
                entity_id: rig.alice_root,
                component_id: 9200,
                component_kind: ComponentKind::AvatarWearer.as_u16() as u32,
            }),
            Op::SetField(EditSetField {
                entity_id: rig.alice_root,
                component_id: 9200,
                field_id: edit_field_id::AVATAR_WEARER_SOURCE_NODE,
                value: encode_entity_ref(0).to_vec(),
                expected_value_hash: vec![],
            }),
            Op::SetField(EditSetField {
                entity_id: rig.alice_root,
                component_id: 9200,
                field_id: edit_field_id::AVATAR_WEARER_ASSET_URI,
                value: format!("alch:///blob/{HEX_ALICE_PREVIEW}").into_bytes(),
                expected_value_hash: vec![],
            }),
        ],
    )?
    else {
        return Err(anyhow!("expected EditCommit for Alice's wear batch"));
    };
    assert!(alice_wear.accepted);

    let (None, Some(ReadyEdit::Despawn { ready, .. })) = send_ops(
        &rig,
        &rig.alice_key,
        2,
        vec![Op::Despawn(EditDespawn { entity_id: 500 })],
    )?
    else {
        return Err(anyhow!("expected ReadyEdit::Despawn for preview despawn"));
    };
    assert_eq!(ready.entity_id, 500);

    // Simulate HostLoop committing the live despawn and verify Alice remains wearing
    // HEX_ALICE_PREVIEW with source_node=0 while preview 500 is despawned.
    let mut led = rig
        .live_edit
        .lock()
        .map_err(|_| anyhow!("live_edit poisoned"))?;
    assert!(!matches!(
        led.note_live_despawn(ready.entity_id),
        crate::live_edit::NoteLiveDespawn::Failed
    ));
    let Some(alice_view) = entity_avatar_wearer_view(led.store(), rig.alice_root) else {
        return Err(anyhow!(
            "expected Alice AvatarWearerView after preview despawn"
        ));
    };
    assert_eq!(encode_blake3_hex_32(&alice_view.blake3), HEX_ALICE_PREVIEW);
    assert_eq!(alice_view.source_node, 0);
    assert!(!led.store().is_live(500));

    Ok(())
}
