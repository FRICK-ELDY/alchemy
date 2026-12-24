//! Shader tab & `ShaderNode` spawn / domain-mismatch fail-closed tests for `node_browser` (s-1063).

use alchemy_protocol::{
    edit_field_id as fid, sim_capability::EDIT_SCENE, EditSpawnPrefab, SCENE_FLAG_LOCKED,
};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, extract_shader_root_graph, lookup_node_entry,
    remap_subtree_with_fixed_map, subtree_prefab_from_edit_spawn_prefab, ComponentKind, CrdtOp,
    ExternalRefPolicy, NodeDomain, OpTimestamp, PropValue, SceneStore, ShaderOp,
};
use glam::Vec3;

use super::{build_node_spawn_prefab, NodeBrowserListing, NodeBrowserState, NodeSpawnAuthContext};

fn materialize_prefab_into_scene(
    scene: &mut SceneStore,
    prefab: &EditSpawnPrefab,
    parent_override: Option<u32>,
    eid_base: u32,
    cid_base: u64,
    ts_tick: u64,
) {
    let Some(subtree) = subtree_prefab_from_edit_spawn_prefab(prefab) else {
        panic!("EditSpawnPrefab must pass fail-closed wire validation");
    };
    let entity_map: Vec<(u32, u32)> = prefab
        .nodes
        .iter()
        .map(|n| (n.local_entity_id, eid_base + n.local_entity_id))
        .collect();
    let component_map: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .map(|c| (c.local_component_id, cid_base + c.local_component_id))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &subtree.prefab,
        Some(parent_override),
        &entity_map,
        &component_map,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(ts_tick, 1),
    ) else {
        panic!("remap_subtree_with_fixed_map must succeed");
    };
    assert!(apply_duplicate_plan_sparse(scene, &plan));
    for n in &prefab.nodes {
        let eid = eid_base + n.local_entity_id;
        for (key, val) in [
            (fid::POS_X, PropValue::F32(n.x as f32)),
            (fid::POS_Y, PropValue::F32(n.y as f32)),
            (fid::POS_Z, PropValue::F32(n.z as f32)),
        ] {
            let _ = scene.apply_sparse(CrdtOp::SetProperty {
                node: eid,
                prop_key: key,
                value: val,
                ts: OpTimestamp::new(ts_tick + 1, 1),
            });
        }
    }
}

fn seed_shader_root(scene: &mut SceneStore, root_eid: u32, root_cid: u64, pos: Vec3) {
    let ts = OpTimestamp::new(1, 1);
    let _ = scene.apply_sparse(CrdtOp::SpawnNode {
        node: root_eid,
        parent: None,
        ts,
    });
    let _ = scene.apply_sparse(CrdtOp::AttachComponent {
        component_id: root_cid,
        owner: root_eid,
        kind: ComponentKind::ShaderRoot,
        ts,
    });
    for (k, v) in [
        (fid::POS_X, PropValue::F32(pos.x)),
        (fid::POS_Y, PropValue::F32(pos.y)),
        (fid::POS_Z, PropValue::F32(pos.z)),
    ] {
        let _ = scene.apply_sparse(CrdtOp::SetProperty {
            node: root_eid,
            prop_key: k,
            value: v,
            ts,
        });
    }
    let _ = scene.apply_sparse(CrdtOp::SetComponentProperty {
        component_id: root_cid,
        prop_key: fid::SHADER_ROOT_UNPACKED,
        value: PropValue::Bool(true),
        ts,
    });
}

fn seed_formula_root(scene: &mut SceneStore, root_eid: u32, root_cid: u64) {
    let ts = OpTimestamp::new(1, 1);
    let _ = scene.apply_sparse(CrdtOp::SpawnNode {
        node: root_eid,
        parent: None,
        ts,
    });
    let _ = scene.apply_sparse(CrdtOp::AttachComponent {
        component_id: root_cid,
        owner: root_eid,
        kind: ComponentKind::FormulaRoot,
        ts,
    });
}

#[test]
fn shader_tab_navigation_and_flux_spawn_under_shader_root() {
    let mut browser = NodeBrowserState::new();
    browser.set_domain(NodeDomain::Shader);
    assert!(browser.enter_category("Lighting"));
    let toon_entry = match browser.visible_listing() {
        NodeBrowserListing::Browse { entries, .. } => {
            match entries
                .iter()
                .copied()
                .find(|e| e.key == "shader.lighting.toon_ramp")
            {
                Some(e) => e,
                None => panic!("Lighting must contain shader.lighting.toon_ramp"),
            }
        }
        NodeBrowserListing::Search { .. } => panic!("expected Browse listing"),
    };
    assert!(browser.select_node(toon_entry.key));

    let mut scene = SceneStore::new();
    seed_shader_root(&mut scene, 10, 100, Vec3::new(1.0, 2.0, -1.0));
    let ok_auth = NodeSpawnAuthContext {
        read_only: false,
        edit_caps: EDIT_SCENE,
        scene_flags: 0,
    };

    let Some(prefab) = build_node_spawn_prefab(
        &scene,
        toon_entry,
        Vec3::new(1.5, 2.25, -1.0),
        Some(10),
        ok_auth,
    ) else {
        panic!("ShaderNode spawn under live ShaderRoot must succeed");
    };
    assert_eq!(prefab.parent_entity_id, 10);
    assert_eq!(prefab.nodes.len(), 1);
    assert_eq!(prefab.components.len(), 1);
    assert_eq!(
        prefab.components[0].component_kind,
        ComponentKind::ShaderNode.as_u16() as u32
    );

    materialize_prefab_into_scene(&mut scene, &prefab, Some(10), 200, 2000, 10);
    let spawned_eid = 201;
    assert_eq!(
        crate::tools::resolve_flux_root_for_entity(&scene, spawned_eid),
        Some(10)
    );
    assert!(crate::tools::is_live_deletable_flux_node(
        &scene,
        spawned_eid
    ));
    let Some(graph) = extract_shader_root_graph(&scene, 10) else {
        panic!("extract_shader_root_graph must find ShaderRoot");
    };
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].op, ShaderOp::ToonRamp);
}

#[test]
fn shader_spawn_fails_closed_without_root_on_formula_root_and_when_locked() {
    let mut scene = SceneStore::new();
    seed_shader_root(&mut scene, 10, 100, Vec3::ZERO);
    seed_formula_root(&mut scene, 20, 200);
    let Some(shader_entry) = lookup_node_entry("shader.math.add") else {
        panic!("shader.math.add must exist");
    };
    let Some(formula_entry) = lookup_node_entry("formula.math.add") else {
        panic!("formula.math.add must exist");
    };
    let ok_auth = NodeSpawnAuthContext {
        read_only: false,
        edit_caps: EDIT_SCENE,
        scene_flags: 0,
    };

    // 1. Packing Root = None -> never auto-creates ShaderRoot (fail-closed).
    assert!(build_node_spawn_prefab(&scene, shader_entry, Vec3::ZERO, None, ok_auth).is_none());

    // 2. Shader entry into FormulaRoot -> domain mismatch fail-closed.
    assert!(build_node_spawn_prefab(&scene, shader_entry, Vec3::ZERO, Some(20), ok_auth).is_none());

    // 3. Formula entry into ShaderRoot -> domain mismatch fail-closed.
    assert!(
        build_node_spawn_prefab(&scene, formula_entry, Vec3::ZERO, Some(10), ok_auth).is_none()
    );

    // 4. Locked ShaderRoot -> fail-closed.
    let _ = scene.apply_sparse(CrdtOp::SetProperty {
        node: 10,
        prop_key: fid::FLAGS,
        value: PropValue::U32(SCENE_FLAG_LOCKED),
        ts: OpTimestamp::new(5, 1),
    });
    assert!(build_node_spawn_prefab(&scene, shader_entry, Vec3::ZERO, Some(10), ok_auth).is_none());

    // 5. read_only / missing EDIT_SCENE / SCENE_FLAG_LOCKED -> fail-closed.
    for denied in [
        NodeSpawnAuthContext {
            read_only: true,
            edit_caps: EDIT_SCENE,
            scene_flags: 0,
        },
        NodeSpawnAuthContext {
            read_only: false,
            edit_caps: 0,
            scene_flags: 0,
        },
        NodeSpawnAuthContext {
            read_only: false,
            edit_caps: EDIT_SCENE,
            scene_flags: SCENE_FLAG_LOCKED,
        },
    ] {
        assert!(
            build_node_spawn_prefab(&scene, shader_entry, Vec3::ZERO, Some(10), denied).is_none()
        );
    }
}
