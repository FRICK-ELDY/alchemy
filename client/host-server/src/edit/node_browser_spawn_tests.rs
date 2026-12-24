//! Host `EditSpawnPrefab` integration tests for `NodeBrowser` spatial `FormulaNode` spawning (s-1059).

use std::sync::{Arc, RwLock};

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{
    edit_field_id, EditOp, EditProposal, EditSpawnPrefab, PrefabSpawnComponent, PrefabSpawnNode,
    PrefabSpawnProp,
};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, extract_formula_root_graph, prop_value_to_spawn_proto,
    ComponentKind, FormulaOp, FormulaValueType, PropValue, SceneStore,
    FORMULA_ROOT_SCHEMA_VERSION_V1,
};

use super::commit::ReadyEdit;
use super::prefab::apply_spawn_prefab;
use crate::live_edit::{new_shared_live_edit, ReadyLiveEdit};
use crate::room_token::{RoomScene, SharedHostHttpAuth};

fn make_proposal(seq: u64, op: Op) -> EditProposal {
    EditProposal {
        room_id: "r-s1059".into(),
        op_id: seq,
        control_seq: seq,
        ops: vec![EditOp { op: Some(op) }],
        ..Default::default()
    }
}

#[test]
fn node_browser_formula_spawn_prefab_accepted_by_host_and_visible_in_scene_store(
) -> anyhow::Result<()> {
    let live = new_shared_live_edit();
    let shared_scene = Arc::new(RwLock::new(RoomScene {
        revision: 1,
        entries: vec![],
        components: vec![],
        owner_sub: Some("owner-sub".into()),
        locomotion: None,
        entry_meta: Default::default(),
    }));
    let pop_key = SigningKey::from_bytes(&[7u8; 32]);
    let http_auth = SharedHostHttpAuth::new("tok".into(), pop_key.clone(), "owner-sub".into());
    let mut scene = SceneStore::new();
    let prop =
        |key: u32, val: PropValue| -> PrefabSpawnProp { prop_value_to_spawn_proto(key, &val) };

    // 1) Packing Root unspecified: atomic Unpacked FormulaRoot + initial FormulaNode(Add).
    let auto_prefab = EditSpawnPrefab {
        parent_entity_id: 0,
        root_local_entity_id: 1,
        nodes: vec![
            PrefabSpawnNode {
                local_entity_id: 1,
                parent_local_id: 0,
                x: 1.0,
                y: 1.5,
                z: -2.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                props: vec![
                    prop(
                        edit_field_id::NODE_NAME,
                        PropValue::Bytes(b"FormulaRoot".to_vec()),
                    ),
                    prop(edit_field_id::NODE_ACTIVE, PropValue::Bool(true)),
                ],
                ..Default::default()
            },
            PrefabSpawnNode {
                local_entity_id: 2,
                parent_local_id: 1,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                props: vec![
                    prop(edit_field_id::NODE_NAME, PropValue::Bytes(b"Add".to_vec())),
                    prop(edit_field_id::NODE_ACTIVE, PropValue::Bool(true)),
                ],
                ..Default::default()
            },
        ],
        components: vec![
            PrefabSpawnComponent {
                local_component_id: 1,
                owner_local_id: 1,
                component_kind: ComponentKind::FormulaRoot as u32,
                enabled: true,
                props: vec![
                    prop(
                        edit_field_id::FORMULA_ROOT_SCHEMA_VERSION,
                        PropValue::U32(FORMULA_ROOT_SCHEMA_VERSION_V1),
                    ),
                    prop(edit_field_id::FORMULA_ROOT_UNPACKED, PropValue::Bool(true)),
                    prop(edit_field_id::FORMULA_ROOT_ENABLED, PropValue::Bool(true)),
                ],
            },
            PrefabSpawnComponent {
                local_component_id: 2,
                owner_local_id: 2,
                component_kind: ComponentKind::FormulaNode as u32,
                enabled: true,
                props: vec![
                    prop(
                        edit_field_id::FORMULA_NODE_OP,
                        PropValue::U32(FormulaOp::Add as u32),
                    ),
                    prop(
                        edit_field_id::FORMULA_NODE_VALUE_TYPE,
                        PropValue::U32(FormulaValueType::F32 as u32),
                    ),
                ],
            },
        ],
        ..Default::default()
    };
    let (commit1, ready1) = apply_spawn_prefab(
        &make_proposal(1, Op::SpawnPrefab(auto_prefab.clone())),
        auto_prefab,
        "r-s1059",
        "http://127.0.0.1:0",
        "",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        1,
    )?;
    assert!(commit1.is_none());
    let plan1 = match ready1 {
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { plan, .. })) => plan,
        _ => anyhow::bail!("expected ReadyLiveEdit::SpawnPrefab for auto FormulaRoot"),
    };
    let root_eid = plan1
        .remap
        .entity_map
        .iter()
        .find(|&&(local, _)| local == 1)
        .map(|&(_, eid)| eid)
        .ok_or_else(|| anyhow::anyhow!("missing remapped FormulaRoot entity_id"))?;
    assert!(apply_duplicate_plan_sparse(&mut scene, &plan1));
    let graph1 = extract_formula_root_graph(&scene, root_eid)
        .ok_or_else(|| anyhow::anyhow!("FormulaRoot must be extractable after auto spawn"))?;
    assert_eq!(graph1.nodes.len(), 1);

    // 2) Packing Root bound to live `root_eid`: append 1 child FormulaNode(Sin) under `root_eid`.
    let child_prefab = EditSpawnPrefab {
        parent_entity_id: root_eid,
        root_local_entity_id: 1,
        nodes: vec![PrefabSpawnNode {
            local_entity_id: 1,
            parent_local_id: 0,
            x: 0.6,
            y: 0.25,
            z: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            props: vec![
                prop(edit_field_id::NODE_NAME, PropValue::Bytes(b"Sin".to_vec())),
                prop(edit_field_id::NODE_ACTIVE, PropValue::Bool(true)),
            ],
            ..Default::default()
        }],
        components: vec![PrefabSpawnComponent {
            local_component_id: 1,
            owner_local_id: 1,
            component_kind: ComponentKind::FormulaNode as u32,
            enabled: true,
            props: vec![
                prop(
                    edit_field_id::FORMULA_NODE_OP,
                    PropValue::U32(FormulaOp::Sin as u32),
                ),
                prop(
                    edit_field_id::FORMULA_NODE_VALUE_TYPE,
                    PropValue::U32(FormulaValueType::F32 as u32),
                ),
            ],
        }],
        ..Default::default()
    };
    let (commit2, ready2) = apply_spawn_prefab(
        &make_proposal(2, Op::SpawnPrefab(child_prefab.clone())),
        child_prefab,
        "r-s1059",
        "http://127.0.0.1:0",
        "",
        &pop_key,
        &http_auth,
        &shared_scene,
        &live,
        1,
    )?;
    assert!(commit2.is_none());
    let plan2 = match ready2 {
        Some(ReadyEdit::Live(ReadyLiveEdit::SpawnPrefab { plan, .. })) => plan,
        _ => anyhow::bail!("expected ReadyLiveEdit::SpawnPrefab for child FormulaNode"),
    };
    assert!(apply_duplicate_plan_sparse(&mut scene, &plan2));
    let graph2 = extract_formula_root_graph(&scene, root_eid)
        .ok_or_else(|| anyhow::anyhow!("FormulaRoot must be extractable after child spawn"))?;
    assert_eq!(graph2.nodes.len(), 2);

    Ok(())
}
