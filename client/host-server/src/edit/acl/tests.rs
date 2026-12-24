use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};

use alchemy_protocol::edit_field_id as fid;
use alchemy_protocol::edit_op::Op;
use alchemy_protocol::sim_capability::{intent_caps_for_role, EDIT_SCENE, OPERATE_INSPECTOR};
use alchemy_protocol::wire_crypto::{sign_edit_proposal, SigningKey};
use alchemy_protocol::{
    edit_reject, encode_entity_ref, EditAttachComponent, EditDespawn, EditDetachComponent,
    EditDuplicate, EditOp, EditProposal, EditReparent, EditRestoreFromTrash,
    EditSetComponentEnabled, EditSetField, EditSpawnPrefab, InputEvent, Message,
    PrefabSpawnComponent, PrefabSpawnNode, RenderFrame,
};
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue};
use anyhow::{anyhow, Result};

use super::super::commit::{BatchSubOp, OpKind};
use super::super::listener::process_proposal;
use super::super::SharedLiveEdit;
use super::{edit_caps_allow_op_locked, op_requires_inspector_capability_locked};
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

fn seed_inspector_and_plain_entities() -> LiveEditLedger {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Plain".into()));
    assert!(led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "SceneInspectorA".into()));
    assert!(led.note_spawn_with_parent(21, 0, 0, [1.0; 4], "SceneInspectorB".into()));
    assert!(led.note_spawn_with_parent(30, 0, 0, [1.0; 4], "InspectorParent".into()));
    assert!(led.note_spawn_with_parent(31, 30, 0, [1.0; 4], "NestedInspector".into()));
    let mut lamport = 10u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };
    for (eid, cid) in [(20u32, 201u64), (21u32, 202u64), (31u32, 301u64)] {
        led.store_mut().apply_sparse(CrdtOp::AttachComponent {
            ts: next_ts(),
            component_id: cid,
            owner: eid,
            kind: ComponentKind::SceneInspector,
        });
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(),
            component_id: cid,
            prop_key: fid::SCENE_INSPECTOR_ROOT_ENTITY,
            value: PropValue::EntityRef(0),
        });
        led.store_mut().apply_sparse(CrdtOp::SetComponentProperty {
            ts: next_ts(),
            component_id: cid,
            prop_key: fid::SCENE_INSPECTOR_SELECTED_ENTITY,
            value: PropValue::EntityRef(0),
        });
    }
    led
}

fn make_signed_proposal(
    sk: &SigningKey,
    room_id: &str,
    control_seq: u64,
    op_id: u64,
    ops: Vec<Op>,
) -> Result<Vec<u8>> {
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
    Ok(prop.encode_to_vec())
}

#[test]
fn edit_caps_gate_requires_inspector_capability_for_scene_inspector_ops() {
    let led = seed_inspector_and_plain_entities();

    let plain_set = OpKind::SetField(EditSetField {
        entity_id: 10,
        field_id: fid::NODE_NAME,
        value: b"Plain".to_vec(),
        expected_value_hash: vec![],
        component_id: 0,
    });
    assert!(!op_requires_inspector_capability_locked(&plain_set, &led));
    assert!(!edit_caps_allow_op_locked(0, &plain_set, &led));
    assert!(edit_caps_allow_op_locked(EDIT_SCENE, &plain_set, &led));
    assert!(edit_caps_allow_op_locked(
        EDIT_SCENE | OPERATE_INSPECTOR,
        &plain_set,
        &led
    ));

    let inspector_ops = vec![
        OpKind::SetField(EditSetField {
            entity_id: 20,
            field_id: fid::SCENE_INSPECTOR_SELECTED_ENTITY,
            value: encode_entity_ref(10).to_vec(),
            expected_value_hash: vec![],
            component_id: 201,
        }),
        OpKind::SetField(EditSetField {
            entity_id: 20,
            field_id: fid::SCENE_INSPECTOR_ROOT_ENTITY,
            value: encode_entity_ref(10).to_vec(),
            expected_value_hash: vec![],
            component_id: 201,
        }),
        OpKind::Despawn(20),
        // Subtree-level bypass check: plain parent 30 owns nested SceneInspector child 31.
        OpKind::Despawn(30),
        OpKind::Duplicate(EditDuplicate {
            source_entity_id: 30,
            new_root_entity_id: 40,
            ..Default::default()
        }),
        OpKind::RestoreFromTrash(EditRestoreFromTrash {
            entity_id: 30,
            restore_parent_entity_id: 0,
        }),
        OpKind::Reparent(EditReparent {
            child_entity_id: 30,
            new_parent_entity_id: 10,
            expected_parent_entity_id: 0,
        }),
        OpKind::AttachComponent(EditAttachComponent {
            entity_id: 10,
            component_id: 999,
            component_kind: ComponentKind::SceneInspector.as_u16() as u32,
        }),
        OpKind::DetachComponent(EditDetachComponent { component_id: 201 }),
        OpKind::SetComponentEnabled(EditSetComponentEnabled {
            component_id: 201,
            enabled: false,
        }),
        OpKind::SpawnPrefab(EditSpawnPrefab {
            parent_entity_id: 0,
            root_local_entity_id: 1,
            nodes: vec![PrefabSpawnNode {
                local_entity_id: 1,
                ..Default::default()
            }],
            components: vec![PrefabSpawnComponent {
                local_component_id: 1,
                owner_local_id: 1,
                component_kind: ComponentKind::SceneInspector.as_u16() as u32,
                enabled: true,
                props: vec![],
            }],
            ..Default::default()
        }),
        OpKind::Batch(vec![
            BatchSubOp::SetField(EditSetField {
                entity_id: 10,
                field_id: fid::NODE_NAME,
                value: b"Ok".to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            }),
            BatchSubOp::SetField(EditSetField {
                entity_id: 20,
                field_id: fid::SCENE_INSPECTOR_SELECTED_ENTITY,
                value: encode_entity_ref(10).to_vec(),
                expected_value_hash: vec![],
                component_id: 201,
            }),
        ]),
    ];

    for op in inspector_ops {
        assert!(op_requires_inspector_capability_locked(&op, &led));
        assert!(!edit_caps_allow_op_locked(0, &op, &led));
        assert!(
            !edit_caps_allow_op_locked(EDIT_SCENE, &op, &led),
            "EDIT_SCENE without OPERATE_INSPECTOR must fail closed for SceneInspector ops"
        );
        assert!(
            !edit_caps_allow_op_locked(OPERATE_INSPECTOR, &op, &led),
            "OPERATE_INSPECTOR without EDIT_SCENE must fail closed"
        );
        assert!(edit_caps_allow_op_locked(
            EDIT_SCENE | OPERATE_INSPECTOR,
            &op,
            &led
        ));
    }
}

#[test]
fn process_proposal_denies_view_only_guest_on_scene_inspector_ops_and_allows_co_editor(
) -> Result<()> {
    let room_id = "room-s887";
    let host_sk = SigningKey::from_bytes(&[0x11; 32]);
    let guest_sk = SigningKey::from_bytes(&[0x22; 32]);
    let co_editor_sk = SigningKey::from_bytes(&[0x33; 32]);

    let mut table = SessionTable::default();
    bind_session(
        &mut table,
        host_sk.verifying_key().as_bytes(),
        "sub-host",
        "host",
    );
    bind_session(
        &mut table,
        guest_sk.verifying_key().as_bytes(),
        "sub-viewer",
        "guest",
    );
    bind_session(
        &mut table,
        co_editor_sk.verifying_key().as_bytes(),
        "sub-co",
        "guest",
    );
    table.grant_co_editor("sub-co");

    let sessions = Arc::new(Mutex::new(table));
    let http_auth = SharedHostHttpAuth::new(
        "tok-host".to_string(),
        SigningKey::from_bytes(&[0x44; 32]),
        "sub-host".to_string(),
    );
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        owner_sub: Some("sub-owner".to_string()),
        locomotion: Default::default(),
        components: vec![],
        entry_meta: Default::default(),
    }));
    let live_edit: SharedLiveEdit = Arc::new(Mutex::new(seed_inspector_and_plain_entities()));
    let control_rate = SharedControlRate::new_shared();
    let force_reseal = Arc::new(AtomicBool::new(false));
    let snapshot_cache = Arc::new(Mutex::new(RenderFrame::default()));

    // View-only guest: SpawnPrefab(SceneInspector), SetField(SelectedEntity / RootEntity),
    // Despawn(SceneInspector Slot), and regular SetField are all fail-closed rejected with AUTH.
    let guest_ops = vec![
        Op::SpawnPrefab(EditSpawnPrefab {
            parent_entity_id: 0,
            root_local_entity_id: 1,
            nodes: vec![PrefabSpawnNode {
                local_entity_id: 1,
                ..Default::default()
            }],
            components: vec![PrefabSpawnComponent {
                local_component_id: 1,
                owner_local_id: 1,
                component_kind: ComponentKind::SceneInspector.as_u16() as u32,
                enabled: true,
                props: vec![],
            }],
            ..Default::default()
        }),
        Op::SetField(EditSetField {
            entity_id: 20,
            field_id: fid::SCENE_INSPECTOR_SELECTED_ENTITY,
            value: encode_entity_ref(10).to_vec(),
            expected_value_hash: vec![],
            component_id: 201,
        }),
        Op::SetField(EditSetField {
            entity_id: 20,
            field_id: fid::SCENE_INSPECTOR_ROOT_ENTITY,
            value: encode_entity_ref(10).to_vec(),
            expected_value_hash: vec![],
            component_id: 201,
        }),
        Op::Despawn(EditDespawn { entity_id: 20 }),
        Op::SetField(EditSetField {
            entity_id: 10,
            field_id: fid::NODE_NAME,
            value: b"Hijack".to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }),
    ];

    for (idx, op) in guest_ops.into_iter().enumerate() {
        let seq = (idx as u64) + 1;
        let bytes = make_signed_proposal(&guest_sk, room_id, seq, seq, vec![op])?;
        let (commit_opt, ready_opt) = process_proposal(
            &bytes,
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
        assert!(ready_opt.is_none());
        let commit = commit_opt.ok_or_else(|| anyhow!("expected AUTH reject commit"))?;
        assert!(!commit.accepted);
        assert_eq!(commit.reject_reason, edit_reject::AUTH);
    }

    // Co-Editor session is authorized through the same permission gate to mutate SelectedEntity.
    let co_bytes = make_signed_proposal(
        &co_editor_sk,
        room_id,
        1,
        100,
        vec![Op::SetField(EditSetField {
            entity_id: 20,
            field_id: fid::SCENE_INSPECTOR_SELECTED_ENTITY,
            value: encode_entity_ref(10).to_vec(),
            expected_value_hash: vec![],
            component_id: 201,
        })],
    )?;
    let (co_commit, _co_ready) = process_proposal(
        &co_bytes,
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
    if let Some(c) = co_commit {
        assert!(
            c.accepted && c.reject_reason == edit_reject::NONE,
            "CoEditor SceneInspector edit should be accepted, got reject_reason={}",
            c.reject_reason
        );
    }

    // Privileged host session is also authorized to mutate RootEntity on a second Slot (avoiding CoEditor's SoftLease on 20).
    let host_bytes = make_signed_proposal(
        &host_sk,
        room_id,
        1,
        101,
        vec![Op::SetField(EditSetField {
            entity_id: 21,
            field_id: fid::SCENE_INSPECTOR_ROOT_ENTITY,
            value: encode_entity_ref(10).to_vec(),
            expected_value_hash: vec![],
            component_id: 202,
        })],
    )?;
    let (host_commit, _host_ready) = process_proposal(
        &host_bytes,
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
    if let Some(c) = host_commit {
        assert!(
            c.accepted && c.reject_reason == edit_reject::NONE,
            "Privileged SceneInspector edit should be accepted, got reject_reason={}",
            c.reject_reason
        );
    }

    {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        assert_eq!(
            led.component_property_of(201, fid::SCENE_INSPECTOR_SELECTED_ENTITY),
            Some(&PropValue::EntityRef(10))
        );
        assert_eq!(
            led.component_property_of(202, fid::SCENE_INSPECTOR_ROOT_ENTITY),
            Some(&PropValue::EntityRef(10))
        );
    }

    Ok(())
}

#[test]
fn node_browser_ops_require_operate_inspector_capability() {
    let led = seed_inspector_and_plain_entities();
    let nb_kind = ComponentKind::NodeBrowser.as_u16() as u32;
    let ops = [
        OpKind::AttachComponent(EditAttachComponent {
            entity_id: 10,
            component_kind: nb_kind,
            component_id: 0,
        }),
        OpKind::SetField(EditSetField {
            entity_id: 10,
            component_id: 0,
            field_id: fid::NODE_BROWSER_DOMAIN,
            value: 0u32.to_le_bytes().to_vec(),
            expected_value_hash: vec![],
        }),
        OpKind::SetField(EditSetField {
            entity_id: 10,
            component_id: 0,
            field_id: fid::NODE_BROWSER_CATEGORY_HASH,
            value: 0x1234_5678u32.to_le_bytes().to_vec(),
            expected_value_hash: vec![],
        }),
        OpKind::SpawnPrefab(EditSpawnPrefab {
            parent_entity_id: 0,
            nodes: vec![],
            components: vec![PrefabSpawnComponent {
                local_component_id: 1,
                owner_local_id: 1,
                component_kind: nb_kind,
                enabled: true,
                props: vec![],
            }],
            ..Default::default()
        }),
    ];
    for op in ops {
        assert!(
            op_requires_inspector_capability_locked(&op, &led),
            "NodeBrowser op must require OPERATE_INSPECTOR"
        );
        assert!(
            !edit_caps_allow_op_locked(EDIT_SCENE, &op, &led),
            "EDIT_SCENE alone must fail closed for NodeBrowser"
        );
        assert!(
            !edit_caps_allow_op_locked(OPERATE_INSPECTOR, &op, &led),
            "OPERATE_INSPECTOR alone without EDIT_SCENE must fail closed"
        );
        assert!(edit_caps_allow_op_locked(
            EDIT_SCENE | OPERATE_INSPECTOR,
            &op,
            &led
        ));
    }

    // Batch wrapping NodeBrowser AttachComponent also requires OPERATE_INSPECTOR.
    let batch_op = OpKind::Batch(vec![BatchSubOp::AttachComponent(EditAttachComponent {
        entity_id: 10,
        component_kind: nb_kind,
        component_id: 0,
    })]);
    assert!(op_requires_inspector_capability_locked(&batch_op, &led));
    assert!(!edit_caps_allow_op_locked(EDIT_SCENE, &batch_op, &led));
    assert!(edit_caps_allow_op_locked(
        EDIT_SCENE | OPERATE_INSPECTOR,
        &batch_op,
        &led
    ));
}
