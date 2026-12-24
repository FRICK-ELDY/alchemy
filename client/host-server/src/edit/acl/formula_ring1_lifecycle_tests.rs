//! Regression tests for s-940 Formula Ring 1 ACL boundary hardening and author lifecycle:
//! - Unrecorded S22 zone FormulaRoot cannot inherit zone owner to write into `ContextRadialRoot`
//! - Co-Editor `Despawn` / `Reparent` extraction of child `FormulaNode` downgrades `FormulaRoot`
//! - `Batch` and `SpawnPrefab` record `logic_author` on created/mutated `FormulaRoot`s
//! - `apply_logic_ring1_effect` boundary rejects `ComponentRole::Logic` & `FLAGS`/`EDIT_SCOPE_OWNER_SUB`

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};

use alchemy_protocol::edit_field_id as fid;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::sim_capability::intent_caps_for_role;
use alchemy_protocol::wire_crypto::{sign_edit_proposal, SigningKey};
use alchemy_protocol::{
    encode_f32, EditAttachComponent, EditDespawn, EditOp, EditProposal, EditReparent, EditSetField,
    EditSpawnPrefab, InputEvent, Message, PrefabSpawnComponent, PrefabSpawnNode, RenderFrame,
    SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, LogicEffect, OpTimestamp, PropValue, FORMULA_ROOT_SCHEMA_VERSION_V1,
};
use anyhow::{anyhow, Result};

use super::super::commit::ReadyEdit;
use super::super::listener::process_proposal;
use crate::control_rate::SharedControlRate;
use crate::live_edit::{LiveEditLedger, ReadyLiveEdit};
use crate::room_token::{RoomScene, SharedHostHttpAuth};
use crate::session::{PendingBind, SessionTable};

fn bind_session(table: &mut SessionTable, pub_bytes: &[u8], sub: &str, role: &str) {
    let ev = InputEvent {
        session_pub: pub_bytes.to_vec(),
        intent_seq: 1,
        ..Default::default()
    };
    let pending = PendingBind {
        sub: sub.to_string(),
        jti: format!("jti-{sub}"),
        caps: intent_caps_for_role(role),
        role: role.to_string(),
    };
    let _ = table.commit_bind(&ev, pending);
}

fn make_signed_proposal(
    sk: &SigningKey,
    room_id: &str,
    control_seq: u64,
    op_id: u64,
    ops: Vec<Op>,
) -> Vec<u8> {
    let mut prop = EditProposal {
        room_id: room_id.to_string(),
        op_id,
        base_scene_rev: 0,
        session_pub: sk.verifying_key().to_bytes().to_vec(),
        control_seq,
        sig: vec![],
        ops: ops.into_iter().map(|op| EditOp { op: Some(op) }).collect(),
    };
    sign_edit_proposal(sk, &mut prop);
    prop.encode_to_vec()
}

#[test]
fn unrecorded_s22_formula_root_cannot_cross_into_same_owners_context_radial() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(30, 0, 0, [1.0; 4], "AliceZone".into()));
    assert!(led.note_spawn_with_parent(31, 30, 0, [1.0; 4], "AliceZoneFormula".into()));
    assert!(led.note_spawn_with_parent(40, 0, 0, [1.0; 4], "AliceRadial".into()));
    assert!(led.note_spawn_with_parent(41, 40, 0, [1.0; 4], "AliceRadialItem".into()));

    let mut lamport = 10u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };
    for (eid, sub) in [(30u32, "alice"), (40, "alice")] {
        led.store_mut().apply_sparse(CrdtOp::SetProperty {
            ts: next_ts(),
            node: eid,
            prop_key: fid::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(sub.as_bytes().to_vec()),
        });
    }
    for (eid, cid, kind) in [
        (31u32, 310u64, ComponentKind::FormulaRoot),
        (40, 400, ComponentKind::ContextRadialRoot),
        (41, 411, ComponentKind::Light),
    ] {
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(),
            component_id: cid,
            owner: eid,
            kind,
        });
    }

    // After handover (`logic_authors` cleared), FormulaRoot 31 sits in `alice`'s S22 zone
    // (NOT inside `alice`'s ContextRadialRoot 40). It must NOT inherit `alice` as s-888 radial owner.
    let eff = LogicEffect::SetComponentProp {
        component_id: 411,
        field_id: fid::LIGHT_RANGE,
        value: PropValue::F32(99.0),
    };
    assert!(
        led.apply_logic_ring1_effect(&eff, 31).is_none(),
        "Unrecorded S22 FormulaRoot must not cross into ContextRadialRoot"
    );

    // By contrast, a FormulaRoot actually living INSIDE `alice`'s ContextRadialRoot 40
    // (source 41) has `effective_context_radial_owner == Some("alice")` and is permitted.
    assert!(led.apply_logic_ring1_effect(&eff, 41).is_some());
}

#[test]
fn apply_logic_ring1_effect_rejects_logic_role_and_privileged_fields_at_boundary() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "FormulaRoot".into()));
    assert!(led.note_spawn_with_parent(11, 10, 0, [1.0; 4], "FormulaNode".into()));
    assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "Lamp".into()));
    let mut lamport = 10u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };
    for (eid, cid, kind) in [
        (10u32, 100u64, ComponentKind::FormulaRoot),
        (11, 101, ComponentKind::FormulaNode),
        (20, 201, ComponentKind::Light),
    ] {
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(),
            component_id: cid,
            owner: eid,
            kind,
        });
    }
    led.set_logic_author(10, "host-sub".into(), true);

    // Even Privileged Ring 1 effects must fail-closed on ComponentRole::Logic targets.
    for cid in [100u64, 101] {
        let eff = LogicEffect::SetComponentEnabled {
            component_id: cid,
            enabled: false,
        };
        assert!(led.apply_logic_ring1_effect(&eff, 10).is_none());
    }
    for (field_id, value) in [
        (fid::FLAGS, PropValue::U32(SCENE_FLAG_LOCKED)),
        (fid::EDIT_SCOPE_OWNER_SUB, PropValue::Bytes(b"bob".to_vec())),
    ] {
        let eff = LogicEffect::SetComponentProp {
            component_id: 201,
            field_id,
            value,
        };
        assert!(led.apply_logic_ring1_effect(&eff, 10).is_none());
    }
}

#[test]
fn coeditor_despawn_reparent_batch_and_spawn_prefab_update_logic_authors() -> Result<()> {
    let room_id = "room-s940-lifecycle";
    let co_sk = SigningKey::from_bytes(&[44u8; 32]);
    let pop_key = SigningKey::from_bytes(&[55u8; 32]);

    let sessions = Arc::new(Mutex::new(SessionTable::default()));
    {
        let mut t = sessions
            .lock()
            .map_err(|_| anyhow!("SessionTable poisoned"))?;
        bind_session(&mut t, &co_sk.verifying_key().to_bytes(), "bob", "editor");
    }
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key, "host-sub".into());
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: Some("host-sub".into()),
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let control_rate = SharedControlRate::new_shared();
    let force_reseal = Arc::new(AtomicBool::new(false));
    let snapshot_cache = Arc::new(Mutex::new(RenderFrame::default()));

    let mut led = LiveEditLedger::default();
    for (eid, parent, name) in [
        (10u32, 0u32, "RootA"),
        (11, 10, "NodeA1"),
        (12, 10, "NodeA2"),
        (20, 0, "RootB"),
        (21, 20, "NodeB1"),
        (30, 0, "LockedLamp"),
    ] {
        let flags = if eid == 30 { SCENE_FLAG_LOCKED } else { 0 };
        assert!(led.note_spawn_with_parent(eid, parent, flags, [1.0; 4], name.into()));
    }
    let mut lamport = 100u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };
    for (eid, cid, kind) in [
        (10u32, 100u64, ComponentKind::FormulaRoot),
        (11, 101, ComponentKind::FormulaNode),
        (12, 102, ComponentKind::FormulaNode),
        (20, 200, ComponentKind::FormulaRoot),
        (21, 201, ComponentKind::FormulaNode),
        (30, 301, ComponentKind::Light),
    ] {
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(),
            component_id: cid,
            owner: eid,
            kind,
        });
    }
    led.set_logic_author(10, "host-sub".into(), true);
    led.set_logic_author(20, "host-sub".into(), true);
    led.session_created_nodes.insert(21);
    let live_edit = Arc::new(Mutex::new(led));

    // 1) CoEditor `Reparent` extracting child 11 out of Privileged FormulaRoot 10 downgrades root 10.
    let reparent_bytes = make_signed_proposal(
        &co_sk,
        room_id,
        1,
        1,
        vec![Op::Reparent(EditReparent {
            child_entity_id: 11,
            new_parent_entity_id: 0,
            expected_parent_entity_id: 10,
        })],
    );
    let (_, ready_rep) = process_proposal(
        &reparent_bytes,
        room_id,
        "http://127.0.0.1:0",
        &sessions,
        &http_auth,
        &shared_scene,
        &live_edit,
        &control_rate,
        &force_reseal,
        &snapshot_cache,
    )?;
    assert!(matches!(ready_rep, Some(ReadyEdit::Live(_))));
    {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        assert!(led
            .logic_author(10)
            .is_some_and(|a| a.editor_sub == "bob" && !a.is_privileged));
        assert!(led
            .apply_logic_ring1_effect(
                &LogicEffect::SetComponentProp {
                    component_id: 301,
                    field_id: fid::LIGHT_RANGE,
                    value: PropValue::F32(12.0),
                },
                10,
            )
            .is_none());
    }

    // 2) CoEditor `Despawn` of child 21 under Privileged FormulaRoot 20 defers author update
    //    until despawn actually commits (so inbox/despawn failure cannot corrupt logic_authors).
    let despawn_bytes = make_signed_proposal(
        &co_sk,
        room_id,
        2,
        2,
        vec![Op::Despawn(EditDespawn { entity_id: 21 })],
    );
    let (_, ready_desp) = process_proposal(
        &despawn_bytes,
        room_id,
        "http://127.0.0.1:0",
        &sessions,
        &http_auth,
        &shared_scene,
        &live_edit,
        &control_rate,
        &force_reseal,
        &snapshot_cache,
    )?;
    let ready_desp = match ready_desp {
        Some(ReadyEdit::Despawn { ready, .. }) => ready,
        _ => anyhow::bail!("expected ReadyEdit::Despawn"),
    };
    assert_eq!(
        ready_desp
            .despawn_author
            .as_ref()
            .map(|a| (a.editor_sub.as_str(), a.is_privileged)),
        Some(("bob", false))
    );
    {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        // Before HostLoop commits the despawn, root 20 is still untouched.
        assert!(led
            .logic_author(20)
            .is_some_and(|a| a.editor_sub == "host-sub" && a.is_privileged));
        // Simulate HostLoop canonical despawn commit under the same lock.
        let root = crate::edit::despawn_logic_author_root(&led, ready_desp.entity_id);
        assert!(!matches!(
            led.note_live_despawn(ready_desp.entity_id),
            crate::live_edit::NoteLiveDespawn::Failed
        ));
        if let (Some(root_eid), Some(author)) = (root, ready_desp.despawn_author.as_ref()) {
            led.set_logic_author(root_eid, author.editor_sub.clone(), author.is_privileged);
        }
        assert!(led
            .logic_author(20)
            .is_some_and(|a| a.editor_sub == "bob" && !a.is_privileged));
    }

    // 3) CoEditor `Batch` (AttachComponent + SetField) on FormulaRoot 10 records `bob`.
    {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        led.set_logic_author(10, "host-sub".into(), true);
        led.clear_soft_lease_for_test(12);
    }
    let batch_bytes = make_signed_proposal(
        &co_sk,
        room_id,
        3,
        2,
        vec![
            Op::AttachComponent(EditAttachComponent {
                entity_id: 12,
                component_id: 199,
                component_kind: ComponentKind::Light as u32,
            }),
            Op::SetField(EditSetField {
                entity_id: 12,
                component_id: 199,
                field_id: fid::LIGHT_RANGE,
                value: encode_f32(8.0).to_vec(),
                expected_value_hash: vec![],
            }),
            Op::SetField(EditSetField {
                entity_id: 12,
                component_id: 102,
                field_id: fid::FORMULA_NODE_OP,
                value: alchemy_protocol::encode_flags(alchemy_shared_sim::FormulaOp::Const as u32)
                    .to_vec(),
                expected_value_hash: vec![],
            }),
        ],
    );
    let (ack_batch, _) = process_proposal(
        &batch_bytes,
        room_id,
        "http://127.0.0.1:0",
        &sessions,
        &http_auth,
        &shared_scene,
        &live_edit,
        &control_rate,
        &force_reseal,
        &snapshot_cache,
    )?;
    assert!(
        ack_batch.as_ref().is_some_and(|c| c.accepted),
        "batch rejected: {ack_batch:?}"
    );
    {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        assert!(led
            .logic_author(10)
            .is_some_and(|a| a.editor_sub == "bob" && !a.is_privileged));
    }

    // 4) CoEditor `SpawnPrefab` creating a new FormulaRoot records `bob` on the new root entity.
    let prefab_bytes = make_signed_proposal(
        &co_sk,
        room_id,
        4,
        3,
        vec![Op::SpawnPrefab(EditSpawnPrefab {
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
                local_component_id: 1,
                owner_local_id: 1,
                component_kind: ComponentKind::FormulaRoot as u32,
                enabled: true,
                props: vec![alchemy_protocol::PrefabSpawnProp {
                    prop_key: fid::FORMULA_ROOT_SCHEMA_VERSION,
                    value: Some(alchemy_protocol::prefab_spawn_prop::Value::U32Val(
                        FORMULA_ROOT_SCHEMA_VERSION_V1,
                    )),
                }],
            }],
            ..Default::default()
        })],
    );
    let (_, ready_prefab) = process_proposal(
        &prefab_bytes,
        room_id,
        "http://127.0.0.1:0",
        &sessions,
        &http_auth,
        &shared_scene,
        &live_edit,
        &control_rate,
        &force_reseal,
        &snapshot_cache,
    )?;
    let ready_prefab_live = match ready_prefab {
        Some(ReadyEdit::Live(live)) => live,
        _ => anyhow::bail!("expected ReadyLiveEdit::SpawnPrefab"),
    };
    let new_root_eid = match &ready_prefab_live {
        ReadyLiveEdit::SpawnPrefab { plan, .. } => plan
            .remap
            .entity_map
            .iter()
            .find(|&&(local, _)| local == 1)
            .map(|&(_, eid)| eid)
            .ok_or_else(|| anyhow!("missing remapped FormulaRoot entity_id"))?,
        _ => anyhow::bail!("expected ReadyLiveEdit::SpawnPrefab"),
    };
    {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        assert!(led
            .logic_author(new_root_eid)
            .is_some_and(|a| a.editor_sub == "bob" && !a.is_privileged));
        // 5) Barrier failure (`rollback_mirrors`) must undo staged `logic_authors` so deleted
        //    SpawnPrefab roots leave no stale author entry.
        assert!(led.rollback_mirrors(&ready_prefab_live));
        assert!(led.logic_author(new_root_eid).is_none());

        // 6) Client-chosen `op_id` collision: rolling back an unrelated SetField sharing the
        //    same `op_id` as an in-flight Reparent must never undo the Reparent's downgrade.
        let fake_colliding_set_field = ReadyLiveEdit::SetField {
            proposal: ready_prefab_live.proposal().clone(),
            ops: vec![],
            prev_values: vec![],
            lease_holder_actor_id: 0,
        };
        assert!(led.rollback_mirrors(&fake_colliding_set_field));
        assert!(led
            .logic_author(10)
            .is_some_and(|a| a.editor_sub == "bob" && !a.is_privileged));

        // 7) Cleanup & liveness: non-live source fails closed; SessionRecycled &
        //    forget_world_absent_entity evict `logic_authors`.
        led.set_logic_author(999, "host-sub".into(), true);
        assert!(!crate::edit::logic_ring1_target_allowed(
            &led,
            999,
            30,
            Some(ComponentKind::Light),
            None
        ));
        assert!(led.note_spawn_with_parent(40, 0, 0, [1.0; 4], String::new()));
        led.set_logic_author(40, "host-sub".into(), true);
        led.forget_world_absent_entity(40);
        assert!(led.logic_author(40).is_none());
        // Failed despawn on missing entity leaves existing FormulaRoot author untouched.
        assert_eq!(
            led.note_live_despawn(999),
            crate::live_edit::NoteLiveDespawn::Failed
        );
        assert!(led
            .logic_author(20)
            .is_some_and(|a| a.editor_sub == "bob" && !a.is_privileged));
    }

    Ok(())
}
