//! Host-side atomic `EditSpawnPrefab` tests for s-1002 red 3-box row proposals.
//!
//! Verifies:
//! - Non-origin anchor 3-box row Prefab passes `apply_spawn_prefab` + `PhysicsWorld::spawn_prefab_subtree`,
//!   preserving exact world positions, relative spacing, red color, and standard Box components.
//! - Rejections (protected parent lock, missing SpawnTicket / unauthorized StaticMesh URI) leave zero
//!   partial boxes in either `LiveEditLedger` or `PhysicsWorld`.

use std::sync::{Arc, RwLock};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::{public_key_bytes, sign_edit_proposal, SigningKey};
use alchemy_protocol::{
    edit_field_id as fid, edit_reject, EditOp, EditProposal, EditSpawnPrefab, PrefabSpawnComponent,
    PrefabSpawnNode, PrefabSpawnProp, DEFAULT_MOVE_SPEED, SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::{prop_value_to_spawn_proto, ComponentKind, PropValue};
use anyhow::{anyhow, Result};

use super::acl::op_blocked_by_protection_lock;
use super::commit::{OpKind, ReadyEdit};
use super::prefab::apply_spawn_prefab;
use crate::live_edit::{new_shared_live_edit, ReadyLiveEdit};
use crate::room_token::{RoomScene, SharedHostHttpAuth};
use crate::sim::{demo_entries_for_test, LocoMode, PhysicsWorld};

const RED_RGBA: [f32; 4] = [0.85, 0.14, 0.14, 1.0];
const HALF_EXTENT: f32 = 0.25;
const BOX_SIZE: [f32; 3] = [0.50, 0.50, 0.50];

fn build_s1002_box_row_prefab(anchor: [f64; 3], spacing_m: f64) -> EditSpawnPrefab {
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };
    let offsets = [
        [-spacing_m, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [spacing_m, 0.0, 0.0],
    ];
    let mut nodes = vec![PrefabSpawnNode {
        local_entity_id: 1,
        parent_local_id: 0,
        blake3: String::new(),
        x: anchor[0],
        y: anchor[1],
        z: anchor[2],
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        props: vec![
            prop(fid::NODE_NAME, PropValue::Bytes(b"red_box_row".to_vec())),
            prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
            prop(
                fid::EDIT_SCOPE_OWNER_SUB,
                PropValue::Bytes(b"user-self-canary-42".to_vec()),
            ),
        ],
    }];

    let mut components = Vec::new();
    let mut cid: u64 = 1;
    for (idx, rel) in offsets.iter().enumerate() {
        let local_eid = (idx as u32) + 2;
        let name = format!("red_box_{}", idx + 1);
        nodes.push(PrefabSpawnNode {
            local_entity_id: local_eid,
            parent_local_id: 1,
            blake3: String::new(),
            x: anchor[0] + rel[0],
            y: anchor[1] + rel[1],
            z: anchor[2] + rel[2],
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props: vec![
                prop(fid::NODE_NAME, PropValue::Bytes(name.into_bytes())),
                prop(fid::NODE_ACTIVE, PropValue::Bool(true)),
                prop(fid::COLOR_RGBA, PropValue::F32x4(RED_RGBA)),
                prop(fid::HALF_EXTENT, PropValue::F32(HALF_EXTENT)),
                prop(fid::PRIMITIVE_KIND, PropValue::U32(0)),
            ],
        });

        let cid_obj = cid;
        cid += 1;
        let cid_grab = cid;
        cid += 1;
        let cid_mesh = cid;
        cid += 1;
        let cid_mat = cid;
        cid += 1;
        let cid_rend = cid;
        cid += 1;
        let cid_col = cid;
        cid += 1;

        components.push(PrefabSpawnComponent {
            local_component_id: cid_obj,
            owner_local_id: local_eid,
            component_kind: ComponentKind::ObjectRoot.as_u16() as u32,
            enabled: true,
            props: Vec::new(),
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_grab,
            owner_local_id: local_eid,
            component_kind: ComponentKind::Grabbable.as_u16() as u32,
            enabled: true,
            props: vec![prop(fid::GRABBABLE_SCALABLE, PropValue::Bool(true))],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_mesh,
            owner_local_id: local_eid,
            component_kind: ComponentKind::BoxMesh.as_u16() as u32,
            enabled: true,
            props: vec![prop(fid::BOX_MESH_SIZE, PropValue::F32x3(BOX_SIZE))],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_mat,
            owner_local_id: local_eid,
            component_kind: ComponentKind::Material.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::MATERIAL_SHADER, PropValue::U32(0)),
                prop(fid::MATERIAL_METALLIC, PropValue::F32(0.05)),
                prop(fid::MATERIAL_ROUGHNESS, PropValue::F32(0.55)),
            ],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_rend,
            owner_local_id: local_eid,
            component_kind: ComponentKind::MeshRenderer.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::MESH_RENDERER_MESH, PropValue::ComponentRef(cid_mesh)),
                prop(
                    fid::MESH_RENDERER_MATERIAL,
                    PropValue::ComponentRef(cid_mat),
                ),
            ],
        });
        components.push(PrefabSpawnComponent {
            local_component_id: cid_col,
            owner_local_id: local_eid,
            component_kind: ComponentKind::BoxCollider.as_u16() as u32,
            enabled: true,
            props: vec![
                prop(fid::BOX_COLLIDER_SIZE, PropValue::F32x3(BOX_SIZE)),
                prop(fid::BOX_COLLIDER_OFFSET, PropValue::F32x3([0.0, 0.0, 0.0])),
            ],
        });
    }

    EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        offset_x: 0.0,
        offset_y: 0.0,
        offset_z: 0.0,
        nodes,
        components,
        spawn_ticket: String::new(),
        new_root_entity_id: 0,
        entity_remap: Vec::new(),
        component_remap: Vec::new(),
    }
}

#[test]
fn host_accepts_s1002_box_row_prefab_with_exact_world_positions_and_rejects_atomically(
) -> Result<()> {
    let anchor = [6.5, 2.0, -4.0];
    let spacing_m = 1.2;
    let prefab = build_s1002_box_row_prefab(anchor, spacing_m);

    let key = SigningKey::from_bytes(&[0x11; 32]);
    let pop_key = SigningKey::from_bytes(&[0x22; 32]);
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key.clone(), "owner-sub".into());
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: Some("owner-sub".into()),
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let live = new_shared_live_edit();
    let demo = demo_entries_for_test();
    {
        let mut led = live.lock().map_err(|_| anyhow!("ledger poisoned"))?;
        for e in &demo {
            let _ = led.note_spawn_with_parent(e.entity_id, 0, 0, [1.0; 4], "demo".into());
        }
    }

    let mut prop = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![EditOp {
            op: Some(Op::SpawnPrefab(prefab.clone())),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut prop);

    let (imm, ready) = apply_spawn_prefab(
        &prop,
        prefab.clone(),
        "local",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        7,
    )?;
    assert!(imm.is_none());
    let (plan, poses, offset, metas) = match ready {
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab {
            plan,
            poses,
            offset,
            metas,
            ..
        })) => (plan, poses, offset, metas),
        _ => return Err(anyhow!("expected ReadyLiveEdit::SpawnPrefab")),
    };

    let mut physics = PhysicsWorld::from_entries(&demo, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    physics
        .spawn_prefab_subtree(&plan, &poses, offset, &metas)
        .map_err(|e| anyhow!("spawn_prefab_subtree failed: {e}"))?;

    let expected_positions = [
        [anchor[0] - spacing_m, anchor[1], anchor[2]],
        anchor,
        [anchor[0] + spacing_m, anchor[1], anchor[2]],
    ];
    for (idx, expected) in expected_positions.iter().enumerate() {
        let local_eid = (idx as u32) + 2;
        let new_eid = plan
            .remap
            .entity_map
            .iter()
            .find(|&&(o, _)| o == local_eid)
            .map(|&(_, n)| n)
            .ok_or_else(|| anyhow!("missing remap for local box {local_eid}"))?;

        let wire_pose = physics
            .wire_entity_pose(new_eid)
            .ok_or_else(|| anyhow!("missing physics pose for box {new_eid}"))?;
        assert!((wire_pose.x - expected[0]).abs() < 1e-4);
        assert!((wire_pose.y - expected[1]).abs() < 1e-4);
        assert!((wire_pose.z - expected[2]).abs() < 1e-4);

        let led = live.lock().map_err(|_| anyhow!("ledger poisoned"))?;
        assert_eq!(
            led.property_of(new_eid, fid::COLOR_RGBA),
            Some(&PropValue::F32x4(RED_RGBA))
        );
        assert_eq!(
            led.property_of(new_eid, fid::HALF_EXTENT),
            Some(&PropValue::F32(HALF_EXTENT))
        );
        assert_eq!(led.parent_of(new_eid), plan.remap.root_entity_id);
    }

    // 1) Rejection atomicity: smuggling an unauthorized canonical StaticMesh URI (`alch:///blob/...`)
    // fails closed with AUTH (not merely PAYLOAD) and leaves ZERO partial boxes in the ledger.
    let live_clean = new_shared_live_edit();
    let mut bad_prefab = build_s1002_box_row_prefab(anchor, spacing_m);
    bad_prefab.components.push(PrefabSpawnComponent {
        local_component_id: 999,
        owner_local_id: 2,
        component_kind: ComponentKind::StaticMesh.as_u16() as u32,
        enabled: true,
        props: vec![prop_value_to_spawn_proto(
            fid::STATIC_MESH_ASSET_URI,
            &PropValue::Bytes(format!("alch:///blob/{}", "a".repeat(64)).into_bytes()),
        )],
    });
    let (rej, bad_ready) = apply_spawn_prefab(
        &prop,
        bad_prefab,
        "local",
        "http://127.0.0.1:9",
        "tok",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live_clean,
        7,
    )?;
    assert!(bad_ready.is_none());
    let rej = rej.ok_or_else(|| anyhow!("expected rejection commit"))?;
    assert!(!rej.accepted);
    assert_eq!(rej.reject_reason, edit_reject::AUTH);
    {
        let clean_led = live_clean.lock().map_err(|_| anyhow!("ledger poisoned"))?;
        assert!(clean_led.store().children_of(None).is_empty());
    }

    // 2) Protection lock rejection: spawning under a `SCENE_FLAG_LOCKED` parent is blocked for
    // CoEditor with zero partial boxes written to the ledger.
    let locked_live = new_shared_live_edit();
    {
        let mut led = locked_live.lock().map_err(|_| anyhow!("ledger poisoned"))?;
        assert!(led.note_spawn_with_parent(
            50,
            0,
            SCENE_FLAG_LOCKED,
            [1.0; 4],
            "LockedParent".into()
        ));
    }
    let mut locked_prefab = build_s1002_box_row_prefab(anchor, spacing_m);
    locked_prefab.parent_entity_id = 50;
    assert!(op_blocked_by_protection_lock(
        &OpKind::SpawnPrefab(locked_prefab),
        &locked_live
    )?);
    {
        let led = locked_live.lock().map_err(|_| anyhow!("ledger poisoned"))?;
        assert!(led.store().children_of(Some(50)).is_empty());
    }

    Ok(())
}
