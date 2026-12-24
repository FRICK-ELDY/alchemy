//! Negative and positive ACL tests for Formula / Dual-AST Ring 1 writes (s-940).
//!
//! Covers protection lock (`SCENE_FLAG_LOCKED` on target & ancestor), subtree partial ACL
//! (`EDIT_SCOPE_OWNER_SUB`), `ContextRadialRoot` owner-only ACL (including `Privileged`
//! rejection and marker protection), SoftLease mutual exclusion, and author downgrade when
//! a `CoEditor` mutates a `Privileged`-authored `FormulaRoot`.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};

use alchemy_protocol::edit_field_id as fid;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::sim_capability::intent_caps_for_role;
use alchemy_protocol::wire_crypto::{sign_edit_proposal, SigningKey};
use alchemy_protocol::{
    edit_reject, encode_component_ref, EditAttachComponent, EditOp, EditProposal, EditSetField,
    InputEvent, Message, RenderFrame, SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::{
    actor_id_from_sub, ComponentKind, CrdtOp, DualAstKernel, FormulaFieldChannel, FormulaOp,
    FormulaValueType, LogicEffect, OpTimestamp, PropValue, FORMULA_ROOT_SCHEMA_VERSION_V1,
};
use anyhow::{anyhow, Result};

use super::super::listener::process_proposal;
use crate::control_rate::SharedControlRate;
use crate::live_edit::LiveEditLedger;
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

fn light_range_effect(component_id: u64, range: f32) -> LogicEffect {
    LogicEffect::SetComponentProp {
        component_id,
        field_id: fid::LIGHT_RANGE,
        value: PropValue::F32(range),
    }
}

/// Seed a scene with:
/// - 10 (comp 101): shared unlocked Light
/// - 20 (comp 201): `SCENE_FLAG_LOCKED` parent Light; 21 (comp 211): child under 20
/// - 30 (comp 301): `alice` S22 subtree root; 31 (comp 311): child under 30
/// - 40 (comp 400): `alice` `ContextRadialRoot`; 41 (comp 411): child Light under 40
/// - 50 (comp 501): `bob` S22 subtree root
/// - 60 (comp 600): `FormulaRoot` in shared area
fn seed_acl_scene() -> LiveEditLedger {
    let mut led = LiveEditLedger::default();
    for (eid, parent, flags, name) in [
        (10u32, 0u32, 0u32, "SharedLamp"),
        (20, 0, SCENE_FLAG_LOCKED, "LockedLamp"),
        (21, 20, 0, "ChildOfLocked"),
        (30, 0, 0, "AliceZone"),
        (31, 30, 0, "AliceChild"),
        (40, 0, 0, "AliceRadial"),
        (41, 40, 0, "AliceRadialItem"),
        (50, 0, 0, "BobZone"),
        (60, 0, 0, "FormulaHost"),
    ] {
        assert!(led.note_spawn_with_parent(eid, parent, flags, [1.0; 4], name.into()));
    }

    let mut lamport = 100u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };

    for (eid, cid) in [
        (10u32, 101u64),
        (20, 201),
        (21, 211),
        (30, 301),
        (31, 311),
        (41, 411),
        (50, 501),
    ] {
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(),
            component_id: cid,
            owner: eid,
            kind: ComponentKind::Light,
        });
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(),
            component_id: cid,
            prop_key: fid::LIGHT_RANGE,
            value: PropValue::F32(10.0),
        });
    }

    for (eid, sub) in [(30u32, "alice"), (40, "alice"), (50, "bob")] {
        led.store_mut().apply_sparse(CrdtOp::SetProperty {
            ts: next_ts(),
            node: eid,
            prop_key: fid::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(sub.as_bytes().to_vec()),
        });
    }
    for (eid, cid, kind) in [
        (40u32, 400u64, ComponentKind::ContextRadialRoot),
        (60, 600, ComponentKind::FormulaRoot),
    ] {
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(),
            component_id: cid,
            owner: eid,
            kind,
        });
    }
    led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(),
        component_id: 600,
        prop_key: fid::FORMULA_ROOT_SCHEMA_VERSION,
        value: PropValue::U32(FORMULA_ROOT_SCHEMA_VERSION_V1),
    });

    led
}

#[test]
fn formula_ring1_blocks_locked_foreign_zone_and_foreign_context_radial() {
    let mut led = seed_acl_scene();
    led.set_logic_author(60, "bob".into(), false);

    // 1) SCENE_FLAG_LOCKED direct target (20/201) and descendant under locked parent (21/211).
    for (cid, eid) in [(201u64, 20u32), (211, 21)] {
        assert!(led
            .apply_logic_ring1_effect(&light_range_effect(cid, 25.0), 60)
            .is_none());
        assert_eq!(
            led.component_property_of(cid, fid::LIGHT_RANGE),
            Some(&PropValue::F32(10.0))
        );
        assert!(led
            .apply_logic_ring1_effect(
                &LogicEffect::SetComponentEnabled {
                    component_id: cid,
                    enabled: false,
                },
                60,
            )
            .is_none());
        assert!(led
            .apply_logic_ring1_effect(
                &LogicEffect::SetNodeActive {
                    entity_id: eid,
                    active: false,
                },
                60,
            )
            .is_none());
    }

    // 2) Foreign S22 subtree (`alice`: 30/301 and child 31/311).
    for (cid, eid) in [(301u64, 30u32), (311, 31)] {
        assert!(led
            .apply_logic_ring1_effect(&light_range_effect(cid, 33.0), 60)
            .is_none());
        assert!(led
            .apply_logic_ring1_effect(
                &LogicEffect::SetNodeActive {
                    entity_id: eid,
                    active: false,
                },
                60,
            )
            .is_none());
    }

    // 3) Foreign ContextRadialRoot (`alice`: 40/400 marker and child 41/411).
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(411, 44.0), 60)
        .is_none());
    assert!(led
        .apply_logic_ring1_effect(
            &LogicEffect::SetComponentEnabled {
                component_id: 400,
                enabled: false,
            },
            60,
        )
        .is_none());

    // 4) Own zone (`bob`: 50/501) and shared unlocked target (10/101) succeed.
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(501, 55.0), 60)
        .is_some());
    assert_eq!(
        led.component_property_of(501, fid::LIGHT_RANGE),
        Some(&PropValue::F32(55.0))
    );
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(101, 15.0), 60)
        .is_some());
}

#[test]
fn formula_ring1_privileged_still_blocked_from_foreign_context_radial_and_soft_lease() {
    let mut led = seed_acl_scene();
    led.set_logic_author(60, "owner-sub".into(), true);

    // Privileged Formula CAN drive SCENE_FLAG_LOCKED (matching EditProposal).
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(201, 22.0), 60)
        .is_some());

    // Privileged Formula MUST still be blocked from another user's ContextRadialRoot (s-888).
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(411, 99.0), 60)
        .is_none());
    assert!(led
        .apply_logic_ring1_effect(
            &LogicEffect::SetNodeActive {
                entity_id: 41,
                active: false,
            },
            60,
        )
        .is_none());

    // Owner of the ContextRadialRoot (`alice`) CAN drive her own radial subtree,
    // but still cannot disable the ContextRadialRoot marker itself.
    led.set_logic_author(60, "alice".into(), false);
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(411, 42.0), 60)
        .is_some());
    assert!(led
        .apply_logic_ring1_effect(
            &LogicEffect::SetComponentEnabled {
                component_id: 400,
                enabled: false,
            },
            60,
        )
        .is_none());

    // SoftLease held by `bob` on shared entity 10 blocks `alice`'s Formula Ring 1 write.
    let bob_actor = actor_id_from_sub("bob");
    assert!(led.try_acquire_soft_lease(10, bob_actor).is_ok());
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(101, 77.0), 60)
        .is_none());
    // Same actor as lease holder (`bob`) succeeds.
    led.set_logic_author(60, "bob".into(), false);
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(101, 77.0), 60)
        .is_some());
}

#[test]
fn formula_ring1_unrecorded_source_fails_closed_and_falls_back_to_scope_owner() {
    let mut led = seed_acl_scene();
    // Unrecorded source 60 in shared area -> fail-closed non-privileged, empty sub.
    for cid in [201u64, 301, 411] {
        assert!(led
            .apply_logic_ring1_effect(&light_range_effect(cid, 19.0), 60)
            .is_none());
    }
    // Unrecorded source inside `alice`'s zone (30) falls back to `alice` as non-privileged:
    // allowed in `alice`'s zone (311), denied in `bob`'s zone (501).
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(311, 31.0), 30)
        .is_some());
    assert!(led
        .apply_logic_ring1_effect(&light_range_effect(501, 31.0), 30)
        .is_none());
}

#[test]
fn coeditor_editing_privileged_formula_downgrades_ring1_acl_end_to_end() -> Result<()> {
    let room_id = "room-s940-e2e";
    let host_sk = SigningKey::from_bytes(&[11u8; 32]);
    let co_sk = SigningKey::from_bytes(&[22u8; 32]);
    let pop_key = SigningKey::from_bytes(&[33u8; 32]);

    let sessions = Arc::new(Mutex::new(SessionTable::default()));
    {
        let mut t = sessions
            .lock()
            .map_err(|_| anyhow!("SessionTable poisoned"))?;
        bind_session(
            &mut t,
            &host_sk.verifying_key().to_bytes(),
            "host-sub",
            "host",
        );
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

    let mut led = seed_acl_scene();
    assert!(led.note_spawn_with_parent(61, 60, 0, [1.0; 4], "ConstNode".into()));
    assert!(led.note_spawn_with_parent(62, 60, 0, [1.0; 4], "DriveNode".into()));
    let mut lamport = 500u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };
    led.store_mut().apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(),
        component_id: 601,
        owner: 61,
        kind: ComponentKind::FormulaNode,
    });
    for (k, v) in [
        (
            fid::FORMULA_NODE_OP,
            PropValue::U32(FormulaOp::Const as u32),
        ),
        (
            fid::FORMULA_NODE_VALUE_TYPE,
            PropValue::U32(FormulaValueType::F32 as u32),
        ),
        (
            fid::FORMULA_NODE_CONST_F32X4,
            PropValue::F32x4([42.0, 0.0, 0.0, 0.0]),
        ),
    ] {
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(),
            component_id: 601,
            prop_key: k,
            value: v,
        });
    }
    let live_edit = Arc::new(Mutex::new(led));

    // Step 1: Privileged host attaches DriveField FormulaNode 602 under FormulaRoot 60.
    let attach_bytes = make_signed_proposal(
        &host_sk,
        room_id,
        1,
        1,
        vec![Op::AttachComponent(EditAttachComponent {
            entity_id: 62,
            component_id: 602,
            component_kind: ComponentKind::FormulaNode as u32,
        })],
    );
    let (c_attach, _) = process_proposal(
        &attach_bytes,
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
    assert!(c_attach.is_some_and(|c| c.accepted && c.reject_reason == edit_reject::NONE));

    {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        assert!(led.logic_author(60).is_some_and(|a| a.is_privileged));
        for (k, v) in [
            (
                fid::FORMULA_NODE_OP,
                PropValue::U32(FormulaOp::DriveField as u32),
            ),
            (fid::FORMULA_NODE_IN_A, PropValue::ComponentRef(601)),
            (
                fid::FORMULA_NODE_TARGET_COMPONENT,
                PropValue::ComponentRef(201),
            ),
            (
                fid::FORMULA_NODE_TARGET_FIELD_ID,
                PropValue::U32(fid::LIGHT_RANGE),
            ),
            (
                fid::FORMULA_NODE_FIELD_CHANNEL,
                PropValue::U32(FormulaFieldChannel::Whole as u32),
            ),
        ] {
            led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
                ts: next_ts(),
                component_id: 602,
                prop_key: k,
                value: v,
            });
        }
        led.clear_soft_lease_for_test(62);
    }

    // Step 2: CoEditor `bob` retargets FormulaNode 602 to `alice`'s Light 301 -> downgrades root 60.
    let retarget_bytes = make_signed_proposal(
        &co_sk,
        room_id,
        1,
        2,
        vec![Op::SetField(EditSetField {
            entity_id: 62,
            component_id: 602,
            field_id: fid::FORMULA_NODE_TARGET_COMPONENT,
            value: encode_component_ref(301).to_vec(),
            expected_value_hash: vec![],
        })],
    );
    let (c_retarget, _) = process_proposal(
        &retarget_bytes,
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
    assert!(c_retarget.is_some_and(|c| c.accepted && c.reject_reason == edit_reject::NONE));

    // Step 3: DualAstKernel::step_split -> apply_logic_ring1_effect must reject write to 301.
    let mut kernel = DualAstKernel::new();
    {
        let mut led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        let author = led
            .logic_author(60)
            .ok_or_else(|| anyhow!("expected logic_author for FormulaRoot 60"))?;
        assert_eq!(author.editor_sub, "bob");
        assert!(!author.is_privileged);

        let split = kernel.step_split(led.store(), 1.0 / 60.0);
        assert_eq!(split.ring1.len(), 1);
        assert_eq!(split.ring1_sources, &[60]);
        let eff = split.ring1[0].to_logic_effect();
        let src = split.ring1_sources[0];
        assert!(led.apply_logic_ring1_effect(&eff, src).is_none());
        assert_eq!(
            led.component_property_of(301, fid::LIGHT_RANGE),
            Some(&PropValue::F32(10.0))
        );
    }

    Ok(())
}
