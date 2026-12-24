use super::*;
use crate::ids::TRASH_ENTITY_ID;
use crate::scene_store::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};

const PROP_TARGET_ENTITY: u32 = 9001;
const PROP_TARGET_COMP: u32 = 9002;
const PROP_EXT_ENTITY: u32 = 9003;
const PROP_EXT_COMP: u32 = 9004;
const PROP_LABEL_F32: u32 = 9005;

fn ts(lamport: u64) -> OpTimestamp {
    OpTimestamp {
        lamport,
        actor_id: 1,
    }
}

/// Build a multi-level subtree with mutual EntityRef / ComponentRef references
/// plus an external entity + component outside the subtree.
fn build_sample_store() -> SceneStore {
    let mut store = SceneStore::new();
    let t1 = ts(1);

    // External entity 99 + component 900 (outside duplicated subtree)
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: t1,
            node: 99,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: t1,
            component_id: 900,
            owner: 99,
            kind: ComponentKind::Material,
        })
        .is_success());

    // Subtree: root 10 -> children 20, 30; child 20 -> grandchild 40
    for (node, parent) in [(10, None), (30, Some(10)), (20, Some(10)), (40, Some(20))] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: t1,
                node,
                parent,
            })
            .is_success());
    }

    // Components: 100 on 10, 200 on 20 (disabled), 300 on 30, 400 on 40
    for (cid, owner, kind) in [
        (100, 10, ComponentKind::Material),
        (200, 20, ComponentKind::Light),
        (300, 30, ComponentKind::Material),
        (400, 40, ComponentKind::Light),
    ] {
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: t1,
                component_id: cid,
                owner,
                kind,
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentEnabled {
            ts: ts(2),
            component_id: 200,
            enabled: false,
        })
        .is_success());

    // Mutual & cross-level node/component references inside subtree + external refs
    let prop_ops = [
        // Root 10 points to grandchild 40 and component 400 + external 99 / 900
        CrdtOp::SetProperty {
            ts: t1,
            node: 10,
            prop_key: PROP_TARGET_ENTITY,
            value: PropValue::EntityRef(40),
        },
        CrdtOp::SetProperty {
            ts: t1,
            node: 10,
            prop_key: PROP_TARGET_COMP,
            value: PropValue::ComponentRef(400),
        },
        CrdtOp::SetProperty {
            ts: t1,
            node: 10,
            prop_key: PROP_EXT_ENTITY,
            value: PropValue::EntityRef(99),
        },
        CrdtOp::SetProperty {
            ts: t1,
            node: 10,
            prop_key: PROP_EXT_COMP,
            value: PropValue::ComponentRef(900),
        },
        CrdtOp::SetProperty {
            ts: t1,
            node: 10,
            prop_key: PROP_LABEL_F32,
            value: PropValue::F32(42.5),
        },
        // Grandchild 40 points back to root 10 and sibling-branch component 300
        CrdtOp::SetProperty {
            ts: t1,
            node: 40,
            prop_key: PROP_TARGET_ENTITY,
            value: PropValue::EntityRef(10),
        },
        CrdtOp::SetProperty {
            ts: t1,
            node: 40,
            prop_key: PROP_TARGET_COMP,
            value: PropValue::ComponentRef(300),
        },
        // Component 100 points to child 20 and component 200 (mutual with 200 -> 100)
        CrdtOp::SetComponentProperty {
            ts: t1,
            component_id: 100,
            prop_key: PROP_TARGET_ENTITY,
            value: PropValue::EntityRef(20),
        },
        CrdtOp::SetComponentProperty {
            ts: t1,
            component_id: 100,
            prop_key: PROP_TARGET_COMP,
            value: PropValue::ComponentRef(200),
        },
        CrdtOp::SetComponentProperty {
            ts: t1,
            component_id: 200,
            prop_key: PROP_TARGET_COMP,
            value: PropValue::ComponentRef(100),
        },
        CrdtOp::SetComponentProperty {
            ts: t1,
            component_id: 200,
            prop_key: PROP_EXT_COMP,
            value: PropValue::ComponentRef(900),
        },
        // Unset ref (0) stays 0
        CrdtOp::SetComponentProperty {
            ts: t1,
            component_id: 300,
            prop_key: PROP_TARGET_ENTITY,
            value: PropValue::EntityRef(0),
        },
    ];
    for op in prop_ops {
        assert!(store.apply(op).is_success());
    }
    store
}

#[test]
fn duplicate_subtree_remaps_internal_mutual_refs_and_preserves_source() {
    let mut store = build_sample_store();
    let mut next_e = 1000u32;
    let mut next_c = 5000u64;

    let remap = duplicate_subtree_in_store(
        &mut store,
        10,
        None,
        || {
            let id = next_e;
            next_e += 1;
            Some(id)
        },
        || {
            let cid = next_c;
            next_c += 1;
            Some(cid)
        },
        ExternalRefPolicy::Keep,
        ts(10),
    )
    .expect("duplicate succeeds");

    // Deterministic topological order: 10 -> (20, 30) -> 40
    assert_eq!(
        remap.entity_map,
        vec![(10, 1000), (20, 1001), (30, 1002), (40, 1003)]
    );
    assert_eq!(remap.root_entity_id, 1000);
    assert_eq!(
        remap.component_map,
        vec![(100, 5000), (200, 5001), (300, 5002), (400, 5003)]
    );

    // Hierarchy in duplicate is self-contained
    assert_eq!(store.parent(1000), None);
    assert_eq!(store.parent(1001), Some(1000));
    assert_eq!(store.parent(1002), Some(1000));
    assert_eq!(store.parent(1003), Some(1001));

    // Internal refs point to new IDs; external refs kept under Keep policy
    assert_eq!(
        store.property(1000, PROP_TARGET_ENTITY),
        Some(&PropValue::EntityRef(1003))
    );
    assert_eq!(
        store.property(1000, PROP_TARGET_COMP),
        Some(&PropValue::ComponentRef(5003))
    );
    assert_eq!(
        store.property(1000, PROP_EXT_ENTITY),
        Some(&PropValue::EntityRef(99))
    );
    assert_eq!(
        store.property(1000, PROP_EXT_COMP),
        Some(&PropValue::ComponentRef(900))
    );
    assert_eq!(
        store.property(1000, PROP_LABEL_F32),
        Some(&PropValue::F32(42.5))
    );

    // Mutual back-references inside duplicate resolve to duplicate IDs
    assert_eq!(
        store.property(1003, PROP_TARGET_ENTITY),
        Some(&PropValue::EntityRef(1000))
    );
    assert_eq!(
        store.property(1003, PROP_TARGET_COMP),
        Some(&PropValue::ComponentRef(5002))
    );

    // Component ownership, enabled flag, and mutual component refs preserved/remapped
    assert_eq!(store.component(5001).map(|c| c.enabled), Some(false));
    assert_eq!(store.component(5001).map(|c| c.owner), Some(1001));
    assert_eq!(
        store.component_property(5000, PROP_TARGET_ENTITY),
        Some(&PropValue::EntityRef(1001))
    );
    assert_eq!(
        store.component_property(5000, PROP_TARGET_COMP),
        Some(&PropValue::ComponentRef(5001))
    );
    assert_eq!(
        store.component_property(5001, PROP_TARGET_COMP),
        Some(&PropValue::ComponentRef(5000))
    );
    assert_eq!(
        store.component_property(5001, PROP_EXT_COMP),
        Some(&PropValue::ComponentRef(900))
    );
    assert_eq!(
        store.component_property(5002, PROP_TARGET_ENTITY),
        Some(&PropValue::EntityRef(0))
    );

    // Source subtree remains completely untouched
    assert_eq!(store.parent(40), Some(20));
    assert_eq!(
        store.property(10, PROP_TARGET_ENTITY),
        Some(&PropValue::EntityRef(40))
    );
    assert_eq!(
        store.property(40, PROP_TARGET_ENTITY),
        Some(&PropValue::EntityRef(10))
    );
    assert_eq!(
        store.component_property(100, PROP_TARGET_COMP),
        Some(&PropValue::ComponentRef(200))
    );
    assert_eq!(
        store.component_property(200, PROP_TARGET_COMP),
        Some(&PropValue::ComponentRef(100))
    );
}

#[test]
fn external_ref_clear_policy_zeroes_only_external_refs() {
    let mut store = build_sample_store();
    let mut next_e = 2000u32;
    let mut next_c = 6000u64;

    let remap = duplicate_subtree_in_store(
        &mut store,
        10,
        Some(Some(99)),
        || {
            let id = next_e;
            next_e += 1;
            Some(id)
        },
        || {
            let cid = next_c;
            next_c += 1;
            Some(cid)
        },
        ExternalRefPolicy::Clear,
        ts(10),
    )
    .expect("duplicate succeeds");

    assert_eq!(store.parent(remap.root_entity_id), Some(99));
    // Internal refs still remapped
    assert_eq!(
        store.property(2000, PROP_TARGET_ENTITY),
        Some(&PropValue::EntityRef(2003))
    );
    assert_eq!(
        store.component_property(6000, PROP_TARGET_COMP),
        Some(&PropValue::ComponentRef(6001))
    );
    // External refs cleared to 0
    assert_eq!(
        store.property(2000, PROP_EXT_ENTITY),
        Some(&PropValue::EntityRef(0))
    );
    assert_eq!(
        store.property(2000, PROP_EXT_COMP),
        Some(&PropValue::ComponentRef(0))
    );
    assert_eq!(
        store.component_property(6001, PROP_EXT_COMP),
        Some(&PropValue::ComponentRef(0))
    );
}

#[test]
fn fixed_map_replays_identically_and_rejects_invalid_tables() {
    let store = build_sample_store();
    let prefab = export_subtree_prefab(&store, 10).expect("export");
    let mut next_e = 3000u32;
    let mut next_c = 7000u64;
    let plan_a = remap_subtree_prefab(
        &prefab,
        None,
        || {
            let id = next_e;
            next_e += 1;
            Some(id)
        },
        || {
            let cid = next_c;
            next_c += 1;
            Some(cid)
        },
        ExternalRefPolicy::Keep,
        ts(15),
    )
    .expect("plan_a");

    // Reversed input order in fixed map must produce the exact same canonical plan
    let mut rev_e = plan_a.remap.entity_map.clone();
    rev_e.reverse();
    let mut rev_c = plan_a.remap.component_map.clone();
    rev_c.reverse();
    let plan_b = remap_subtree_with_fixed_map(
        &prefab,
        None,
        &rev_e,
        &rev_c,
        ExternalRefPolicy::Keep,
        ts(15),
    )
    .expect("plan_b");
    assert_eq!(plan_a, plan_b);

    // Duplicate target ID rejected
    let mut dup_e = plan_a.remap.entity_map.clone();
    dup_e[1].1 = dup_e[0].1;
    assert!(remap_subtree_with_fixed_map(
        &prefab,
        None,
        &dup_e,
        &plan_a.remap.component_map,
        ExternalRefPolicy::Keep,
        ts(15),
    )
    .is_none());

    // TRASH target ID rejected
    let mut trash_e = plan_a.remap.entity_map.clone();
    trash_e[0].1 = TRASH_ENTITY_ID;
    assert!(remap_subtree_with_fixed_map(
        &prefab,
        None,
        &trash_e,
        &plan_a.remap.component_map,
        ExternalRefPolicy::Keep,
        ts(15),
    )
    .is_none());
}

#[test]
fn export_rejects_missing_and_trashed_subtrees() {
    let mut store = build_sample_store();
    assert!(export_subtree_prefab(&store, 0).is_none());
    assert!(export_subtree_prefab(&store, 7777).is_none());
    assert!(export_subtree_prefab(&store, TRASH_ENTITY_ID).is_none());

    // Move root 10 to trash -> both 10 and descendant 40 must be rejected
    assert!(store
        .apply(CrdtOp::MoveNode {
            ts: ts(5),
            node: 10,
            new_parent: Some(TRASH_ENTITY_ID),
        })
        .is_success());
    assert!(export_subtree_prefab(&store, 10).is_none());
    assert!(export_subtree_prefab(&store, 40).is_none());
}

#[test]
fn duplicate_remaps_mesh_renderer_materials_array_elements_for_keep_and_clear() {
    let mut store = SceneStore::new();
    // External entity 99 with external Material component 990.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(1),
            node: 99,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(2),
            component_id: 990,
            owner: 99,
            kind: ComponentKind::Material,
        })
        .is_success());

    // Subtree root 10 with internal Material 101, LilToonMaterial 102, MeshRenderer 103.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            ts: ts(3),
            node: 10,
            parent: None,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(4),
            component_id: 101,
            owner: 10,
            kind: ComponentKind::Material,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(5),
            component_id: 102,
            owner: 10,
            kind: ComponentKind::LilToonMaterial,
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            ts: ts(6),
            component_id: 103,
            owner: 10,
            kind: ComponentKind::MeshRenderer,
        })
        .is_success());
    let encoded_slots = match alchemy_protocol::encode_component_ref_list(&[101, 0, 990, 102]) {
        Some(b) => b,
        None => panic!("valid 4-slot material ref list must encode"),
    };
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            ts: ts(7),
            component_id: 103,
            prop_key: alchemy_protocol::edit_field_id::MESH_RENDERER_MATERIALS,
            value: PropValue::Bytes(encoded_slots),
        })
        .is_success());

    let prefab = match export_subtree_prefab(&store, 10) {
        Some(p) => p,
        None => panic!("subtree 10 must export"),
    };

    // Policy Keep: internal 101/102 remapped, 0 preserved, external 990 kept.
    let mut next_e = 500u32;
    let mut next_c = 5000u64;
    let plan_keep = match remap_subtree_prefab(
        &prefab,
        None,
        || {
            let e = next_e;
            next_e += 1;
            Some(e)
        },
        || {
            let c = next_c;
            next_c += 1;
            Some(c)
        },
        ExternalRefPolicy::Keep,
        ts(20),
    ) {
        Some(p) => p,
        None => panic!("plan_keep must succeed"),
    };
    let cid_map: std::collections::HashMap<u64, u64> =
        plan_keep.remap.component_map.iter().copied().collect();
    let new_101 = cid_map[&101];
    let new_102 = cid_map[&102];
    let new_103 = cid_map[&103];
    let mr_keep = match plan_keep
        .components
        .iter()
        .find(|c| c.component_id == new_103)
    {
        Some(c) => c,
        None => panic!("remapped MeshRenderer must exist"),
    };
    let keep_bytes = match mr_keep
        .props
        .iter()
        .find(|(k, _)| *k == alchemy_protocol::edit_field_id::MESH_RENDERER_MATERIALS)
    {
        Some((_, PropValue::Bytes(b))) => b.as_slice(),
        other => panic!("expected Bytes for MESH_RENDERER_MATERIALS, got {other:?}"),
    };
    assert_eq!(
        alchemy_protocol::decode_component_ref_list(keep_bytes),
        Some(vec![new_101, 0, 990, new_102])
    );

    // Policy Clear: internal 101/102 remapped, 0 preserved, external 990 cleared to 0.
    let mut next_e2 = 600u32;
    let mut next_c2 = 6000u64;
    let plan_clear = match remap_subtree_prefab(
        &prefab,
        None,
        || {
            let e = next_e2;
            next_e2 += 1;
            Some(e)
        },
        || {
            let c = next_c2;
            next_c2 += 1;
            Some(c)
        },
        ExternalRefPolicy::Clear,
        ts(21),
    ) {
        Some(p) => p,
        None => panic!("plan_clear must succeed"),
    };
    let cid_map2: std::collections::HashMap<u64, u64> =
        plan_clear.remap.component_map.iter().copied().collect();
    let new2_101 = cid_map2[&101];
    let new2_102 = cid_map2[&102];
    let new2_103 = cid_map2[&103];
    let mr_clear = match plan_clear
        .components
        .iter()
        .find(|c| c.component_id == new2_103)
    {
        Some(c) => c,
        None => panic!("remapped MeshRenderer must exist"),
    };
    let clear_bytes = match mr_clear
        .props
        .iter()
        .find(|(k, _)| *k == alchemy_protocol::edit_field_id::MESH_RENDERER_MATERIALS)
    {
        Some((_, PropValue::Bytes(b))) => b.as_slice(),
        other => panic!("expected Bytes for MESH_RENDERER_MATERIALS, got {other:?}"),
    };
    assert_eq!(
        alchemy_protocol::decode_component_ref_list(clear_bytes),
        Some(vec![new2_101, 0, 0, new2_102])
    );
}
