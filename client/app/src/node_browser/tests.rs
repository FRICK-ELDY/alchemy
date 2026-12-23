//! Unit and fail-closed tests for `node_browser` (s-1059).

use alchemy_protocol::{sim_capability::EDIT_SCENE, EditSpawnPrefab, SCENE_FLAG_LOCKED};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, extract_formula_root_graph, lookup_node_entry,
    remap_subtree_with_fixed_map, subtree_prefab_from_edit_spawn_prefab, ComponentKind,
    ExternalRefPolicy, FormulaOp, FormulaValueType, NodeCatalogEntry, NodeDomain, NodePayloadSpec,
    OpTimestamp, SceneStore,
};
use glam::{Quat, Vec3};

use crate::system_ui::paint::AdaptedLayout;

use super::{
    build_formula_node_spawn_prefab, build_node_browser_view, build_shared_node_browser_prefab,
    hit_test_node_browser, NodeBrowserHitAction, NodeBrowserListing, NodeBrowserState,
    NodeSpawnAuthContext, NODE_BROWSER_DEFAULT_HEIGHT_M, NODE_BROWSER_DEFAULT_RES_X,
    NODE_BROWSER_DEFAULT_RES_Y, NODE_BROWSER_DEFAULT_WIDTH_M,
};

#[test]
fn category_navigation_search_domain_switch_and_selection_state() {
    let mut state = NodeBrowserState::new();
    assert_eq!(state.domain(), NodeDomain::Formula);
    assert!(state.category_path().is_empty());
    assert_eq!(state.category_path_hash(), 0);

    // Root -> Math -> Trig -> Back -> Root.
    assert!(state.enter_category("Math"));
    assert_eq!(state.category_path(), &["Math"]);
    let math_hash = state.category_path_hash();
    assert_ne!(math_hash, 0);

    assert!(state.enter_category("Trig"));
    assert_eq!(state.category_path(), &["Math", "Trig"]);
    assert_ne!(state.category_path_hash(), math_hash);

    // Non-existent or empty category fails closed.
    assert!(!state.enter_category(""));
    assert!(!state.enter_category("DoesNotExist"));

    // Select a node in Math/Trig and verify retention across navigation.
    let sin_entry = match state.visible_listing() {
        NodeBrowserListing::Browse { entries, .. } => {
            match entries.iter().copied().find(|e| e.display_name == "Sin") {
                Some(e) => e,
                None => panic!("Math/Trig must contain Sin"),
            }
        }
        NodeBrowserListing::Search { .. } => panic!("expected Browse listing"),
    };
    assert!(state.select_node(sin_entry.key));
    assert_eq!(state.selected_key(), Some(sin_entry.key));
    assert!(!state.select_node("formula.unknown.nope"));

    // Navigate back to Math, then Root; selection is preserved within Formula domain.
    assert!(state.navigate_up());
    assert_eq!(state.category_path(), &["Math"]);
    assert_eq!(state.selected_key(), Some(sin_entry.key));
    assert!(state.navigate_up());
    assert!(state.category_path().is_empty());
    assert!(!state.navigate_up());

    // Incremental search finds Sin regardless of case.
    state.set_search_query("sin");
    match state.visible_listing() {
        NodeBrowserListing::Search { entries } => {
            assert!(entries.iter().any(|e| e.key == sin_entry.key));
        }
        NodeBrowserListing::Browse { .. } => panic!("expected Search listing"),
    }

    // Switching to Shader resets navigation, search, and cross-domain selection.
    state.set_domain(NodeDomain::Shader);
    assert_eq!(state.domain(), NodeDomain::Shader);
    assert!(state.category_path().is_empty());
    assert!(state.search_query().is_empty());
    assert_eq!(state.selected_key(), None);
    match state.visible_listing() {
        NodeBrowserListing::Browse {
            subcategories,
            entries,
        } => {
            assert!(subcategories.is_empty());
            assert!(entries.is_empty());
        }
        NodeBrowserListing::Search { .. } => panic!("expected empty Browse for Shader"),
    }

    // Open/close, navigate_to_depth, navigate_root, clear_search, clear_selection.
    assert!(!state.is_open());
    state.set_open(true);
    assert!(state.is_open());
    state.set_domain(NodeDomain::Formula);
    assert!(state.enter_category("Math"));
    assert!(state.enter_category("Trig"));
    state.navigate_to_depth(1);
    assert_eq!(state.category_path(), &["Math"]);
    state.navigate_root();
    assert!(state.category_path().is_empty());
    state.set_search_query("add");
    state.clear_search();
    assert!(state.search_query().is_empty());
    assert!(state.select_node("formula.math.add"));
    state.clear_selection();
    assert_eq!(state.selected_key(), None);
}

#[test]
fn layout_paints_tabs_empty_shader_state_and_hit_tests() {
    let mut state = NodeBrowserState::new();
    let mut layout = AdaptedLayout::default();
    let hits = build_node_browser_view(&state, &mut layout);
    assert!(!layout.paint.prims.is_empty());
    assert!(!hits.is_empty());

    // Click Shader tab via hit test.
    let shader_tab = match hits
        .iter()
        .find(|h| h.action == NodeBrowserHitAction::SelectDomain(NodeDomain::Shader))
    {
        Some(h) => h.rect,
        None => panic!("Shader tab hit region must exist"),
    };
    let hit = hit_test_node_browser(
        &hits,
        shader_tab.x + shader_tab.w * 0.5,
        shader_tab.y + shader_tab.h * 0.5,
    );
    assert_eq!(
        hit,
        Some(&NodeBrowserHitAction::SelectDomain(NodeDomain::Shader))
    );
    assert_eq!(hit_test_node_browser(&hits, f32::NAN, 10.0), None);

    // Shader empty state renders without panicking.
    state.set_domain(NodeDomain::Shader);
    let shader_hits = build_node_browser_view(&state, &mut layout);
    assert!(!shader_hits.is_empty());
}

#[test]
fn shared_node_browser_prefab_attaches_required_components_and_fails_closed() {
    let prefab = match build_shared_node_browser_prefab(
        Vec3::new(0.0, 1.4, -1.2),
        Quat::IDENTITY,
        NODE_BROWSER_DEFAULT_WIDTH_M,
        NODE_BROWSER_DEFAULT_HEIGHT_M,
        NODE_BROWSER_DEFAULT_RES_X,
        NODE_BROWSER_DEFAULT_RES_Y,
        NodeDomain::Formula,
        0x1234_5678,
    ) {
        Some(p) => p,
        None => panic!("valid pose must produce NodeBrowser prefab"),
    };
    assert_eq!(prefab.nodes.len(), 1);
    assert_eq!(prefab.components.len(), 5);
    assert!(prefab
        .components
        .iter()
        .any(|c| c.component_kind == ComponentKind::NodeBrowser.as_u16() as u32));

    // Non-finite pose fails closed.
    assert!(build_shared_node_browser_prefab(
        Vec3::new(f32::NAN, 1.0, 0.0),
        Quat::IDENTITY,
        NODE_BROWSER_DEFAULT_WIDTH_M,
        NODE_BROWSER_DEFAULT_HEIGHT_M,
        NODE_BROWSER_DEFAULT_RES_X,
        NODE_BROWSER_DEFAULT_RES_Y,
        NodeDomain::Formula,
        0,
    )
    .is_none());
}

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
}

#[test]
fn formula_node_spawn_prefab_existing_root_auto_root_and_fail_closed() {
    let mut scene = SceneStore::new();
    let entry = match lookup_node_entry("formula.math.add") {
        Some(e) => e,
        None => panic!("formula.math.add must exist in catalog"),
    };
    let ok_auth = NodeSpawnAuthContext {
        read_only: false,
        edit_caps: EDIT_SCENE,
        scene_flags: 0,
    };

    // 1. Without packing root: atomically creates Unpacked FormulaRoot + child FormulaNode.
    let auto_prefab = match build_formula_node_spawn_prefab(
        &scene,
        entry,
        Vec3::new(1.0, 1.5, -2.0),
        None,
        ok_auth,
    ) {
        Some(p) => p,
        None => panic!("auto FormulaRoot spawn must succeed"),
    };
    assert_eq!(auto_prefab.parent_entity_id, 0);
    assert_eq!(auto_prefab.nodes.len(), 2);
    assert_eq!(auto_prefab.components.len(), 2);
    assert_eq!(
        auto_prefab.components[0].component_kind,
        ComponentKind::FormulaRoot.as_u16() as u32
    );
    assert_eq!(
        auto_prefab.components[1].component_kind,
        ComponentKind::FormulaNode.as_u16() as u32
    );

    // Materialize into SceneStore and verify FormulaGraph extraction sees the Unpacked root + node.
    materialize_prefab_into_scene(&mut scene, &auto_prefab, None, 100, 1000, 10);
    let root_eid = 101;
    let graph = match extract_formula_root_graph(&scene, root_eid) {
        Some(g) => g,
        None => panic!("extract_formula_root_graph must find auto-created FormulaRoot"),
    };
    assert_eq!(graph.nodes.len(), 1);

    // 2. With live FormulaRoot packing root: spawns 1 child node under that root.
    let child_prefab = match build_formula_node_spawn_prefab(
        &scene,
        entry,
        Vec3::new(1.5, 1.75, -2.0),
        Some(root_eid),
        ok_auth,
    ) {
        Some(p) => p,
        None => panic!("child FormulaNode spawn under FormulaRoot must succeed"),
    };
    assert_eq!(child_prefab.parent_entity_id, root_eid);
    assert_eq!(child_prefab.nodes.len(), 1);
    assert_eq!(child_prefab.components.len(), 1);
    assert!(child_prefab.nodes[0].x.is_finite());
    assert!(child_prefab.nodes[0].y.is_finite());

    materialize_prefab_into_scene(&mut scene, &child_prefab, Some(root_eid), 200, 2000, 20);
    let graph_after = match extract_formula_root_graph(&scene, root_eid) {
        Some(g) => g,
        None => panic!("extract_formula_root_graph must find FormulaRoot after child spawn"),
    };
    assert_eq!(graph_after.nodes.len(), 2);

    // 3. Fail-closed checks: read_only, missing EDIT_SCENE, SCENE_FLAG_LOCKED, NaN pos, Shader.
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
        assert!(build_formula_node_spawn_prefab(
            &scene,
            entry,
            Vec3::new(0.0, 1.0, 0.0),
            Some(root_eid),
            denied,
        )
        .is_none());
    }
    assert!(build_formula_node_spawn_prefab(
        &scene,
        entry,
        Vec3::new(f32::INFINITY, 1.0, 0.0),
        Some(root_eid),
        ok_auth,
    )
    .is_none());

    // Locked FormulaRoot in SceneStore fails closed even when auth.scene_flags == 0.
    let _ = scene.apply_sparse(alchemy_shared_sim::CrdtOp::SetProperty {
        node: root_eid,
        prop_key: alchemy_protocol::edit_field_id::FLAGS,
        value: alchemy_shared_sim::PropValue::U32(SCENE_FLAG_LOCKED),
        ts: OpTimestamp::new(30, 1),
    });
    assert!(build_formula_node_spawn_prefab(
        &scene,
        entry,
        Vec3::new(0.0, 1.0, 0.0),
        Some(root_eid),
        ok_auth,
    )
    .is_none());

    let fake_shader_entry = NodeCatalogEntry {
        key: "shader.test.stub",
        domain: NodeDomain::Shader,
        display_name: "Stub",
        category_path: &["Test"],
        inputs: &[],
        outputs: &[],
        aliases: &[],
        dsl_symbol: None,
        summary: "stub",
        payload: NodePayloadSpec::Shader { op_discriminant: 0 },
    };
    assert!(
        build_formula_node_spawn_prefab(&scene, &fake_shader_entry, Vec3::ZERO, None, ok_auth,)
            .is_none()
    );

    // Sanity check FormulaOp payload discriminant.
    assert_eq!(
        entry.payload,
        NodePayloadSpec::Formula {
            op: FormulaOp::Add,
            default_value_type: FormulaValueType::F32,
        }
    );
}
