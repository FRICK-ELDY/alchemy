//! Runtime controller tests for `NodeBrowserController` click actions and room reset (s-1059).

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, remap_subtree_with_fixed_map,
    subtree_prefab_from_edit_spawn_prefab, CrdtOp, ExternalRefPolicy, NodeDomain, OpTimestamp,
    PropValue, SceneStore,
};
use glam::{Mat4, Quat, Vec3};

use crate::scene::SharedState;
use crate::system_ui::paint::AdaptedLayout;
use crate::world_hit::Ray;

use super::layout::{build_node_browser_view, NodeBrowserHitAction, PANEL_H, PANEL_W};
use super::{
    build_shared_node_browser_prefab, NodeBrowserClickOutcome, NodeBrowserController,
    NODE_BROWSER_DEFAULT_HEIGHT_M, NODE_BROWSER_DEFAULT_RES_X, NODE_BROWSER_DEFAULT_RES_Y,
    NODE_BROWSER_DEFAULT_WIDTH_M,
};

fn seed_panel_scene(pos: Vec3) -> SceneStore {
    let mut scene = SceneStore::new();
    let Some(prefab) = build_shared_node_browser_prefab(
        pos,
        Quat::IDENTITY,
        NODE_BROWSER_DEFAULT_WIDTH_M,
        NODE_BROWSER_DEFAULT_HEIGHT_M,
        NODE_BROWSER_DEFAULT_RES_X,
        NODE_BROWSER_DEFAULT_RES_Y,
        NodeDomain::Formula,
        0,
    ) else {
        panic!("valid NodeBrowser prefab expected");
    };
    let Some(subtree) = subtree_prefab_from_edit_spawn_prefab(&prefab) else {
        panic!("wire validation must pass");
    };
    let emap: Vec<(u32, u32)> = prefab
        .nodes
        .iter()
        .map(|n| (n.local_entity_id, 500 + n.local_entity_id))
        .collect();
    let cmap: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .map(|c| (c.local_component_id, 5000 + c.local_component_id))
        .collect();
    let Some(plan) = remap_subtree_with_fixed_map(
        &subtree.prefab,
        Some(None),
        &emap,
        &cmap,
        ExternalRefPolicy::Clear,
        OpTimestamp::new(10, 1),
    ) else {
        panic!("remap must succeed");
    };
    assert!(apply_duplicate_plan_sparse(&mut scene, &plan));
    for (key, val) in [
        (fid::POS_X, PropValue::F32(pos.x)),
        (fid::POS_Y, PropValue::F32(pos.y)),
        (fid::POS_Z, PropValue::F32(pos.z)),
        (fid::ROT_QUAT, PropValue::F32x4([0.0, 0.0, 0.0, 1.0])),
    ] {
        let _ = scene.apply_sparse(CrdtOp::SetProperty {
            node: 501,
            prop_key: key,
            value: val,
            ts: OpTimestamp::new(11, 1),
        });
    }
    scene
}

fn ray_at_panel_px(panel_center: Vec3, px: f32, py: f32) -> Ray {
    let u = px / PANEL_W;
    let v = py / PANEL_H;
    let local_x = (u - 0.5) * NODE_BROWSER_DEFAULT_WIDTH_M;
    let local_y = (0.5 - v) * NODE_BROWSER_DEFAULT_HEIGHT_M;
    let target = panel_center + Vec3::new(local_x, local_y, 0.0);
    Ray {
        origin: target + Vec3::new(0.0, 0.0, 1.2),
        dir: Vec3::NEG_Z,
    }
}

#[test]
fn node_browser_controller_handles_domain_category_select_close_and_room_reset() {
    let shared = SharedState::new_for_test();
    let center = Vec3::new(0.0, 1.4, -1.2);
    let scene = seed_panel_scene(center);

    let mut ctrl = NodeBrowserController::new();
    ctrl.sync_from_scene(&shared, &scene, None, Mat4::IDENTITY);
    assert!(ctrl.is_visible());

    let mut scratch = AdaptedLayout::default();

    // 1. Click Shader tab -> SyncFields with Shader domain.
    let hits = build_node_browser_view(&ctrl.state, &mut scratch);
    let Some(shader_rect) = hits
        .iter()
        .find(|h| h.action == NodeBrowserHitAction::SelectDomain(NodeDomain::Shader))
        .map(|h| h.rect)
    else {
        panic!("Shader tab rect must exist");
    };
    let out = ctrl.handle_primary_click(
        ray_at_panel_px(
            center,
            shader_rect.x + shader_rect.w * 0.5,
            shader_rect.y + shader_rect.h * 0.5,
        ),
        true,
    );
    assert!(matches!(
        out,
        Some(NodeBrowserClickOutcome::SyncFields {
            entity_id: 501,
            domain,
            category_hash: 0,
            ..
        }) if domain == NodeDomain::Shader as u32
    ));

    // 2. Click Formula tab -> back to Formula domain.
    let hits = build_node_browser_view(&ctrl.state, &mut scratch);
    let Some(formula_rect) = hits
        .iter()
        .find(|h| h.action == NodeBrowserHitAction::SelectDomain(NodeDomain::Formula))
        .map(|h| h.rect)
    else {
        panic!("Formula tab rect must exist");
    };
    let _ = ctrl.handle_primary_click(
        ray_at_panel_px(
            center,
            formula_rect.x + formula_rect.w * 0.5,
            formula_rect.y + formula_rect.h * 0.5,
        ),
        true,
    );
    assert_eq!(ctrl.state.domain(), NodeDomain::Formula);

    // 3. Click Math category -> EnterCategory -> SyncFields with non-zero hash.
    let hits = build_node_browser_view(&ctrl.state, &mut scratch);
    let Some(math_rect) = hits
        .iter()
        .find(|h| h.action == NodeBrowserHitAction::EnterCategory("Math"))
        .map(|h| h.rect)
    else {
        panic!("Math category rect must exist");
    };
    let out = ctrl.handle_primary_click(
        ray_at_panel_px(
            center,
            math_rect.x + math_rect.w * 0.5,
            math_rect.y + math_rect.h * 0.5,
        ),
        true,
    );
    assert!(matches!(
        out,
        Some(NodeBrowserClickOutcome::SyncFields {
            entity_id: 501,
            category_hash,
            ..
        }) if category_hash != 0
    ));

    // 4. Drill into Math/Trig, then select a node card -> Selected(key).
    let hits = build_node_browser_view(&ctrl.state, &mut scratch);
    let Some(trig_rect) = hits
        .iter()
        .find(|h| h.action == NodeBrowserHitAction::EnterCategory("Trig"))
        .map(|h| h.rect)
    else {
        panic!("Trig subcategory rect must exist under Math");
    };
    let _ = ctrl.handle_primary_click(
        ray_at_panel_px(
            center,
            trig_rect.x + trig_rect.w * 0.5,
            trig_rect.y + trig_rect.h * 0.5,
        ),
        true,
    );
    let hits = build_node_browser_view(&ctrl.state, &mut scratch);
    let Some((node_key, node_rect)) = hits.iter().find_map(|h| match h.action {
        NodeBrowserHitAction::SelectNode(k) => Some((k, h.rect)),
        _ => None,
    }) else {
        panic!("Math/Trig must expose at least one clickable node card");
    };
    let out = ctrl.handle_primary_click(
        ray_at_panel_px(
            center,
            node_rect.x + node_rect.w * 0.5,
            node_rect.y + node_rect.h * 0.5,
        ),
        true,
    );
    assert_eq!(out, Some(NodeBrowserClickOutcome::Selected(node_key)));
    assert_eq!(ctrl.state.selected_key(), Some(node_key));

    // Clicking the same node card again toggles selection off.
    let toggle_out = ctrl.handle_primary_click(
        ray_at_panel_px(
            center,
            node_rect.x + node_rect.w * 0.5,
            node_rect.y + node_rect.h * 0.5,
        ),
        true,
    );
    assert_eq!(toggle_out, Some(NodeBrowserClickOutcome::Handled));
    assert_eq!(ctrl.state.selected_key(), None);
    let _ = ctrl.state.select_node(node_key);

    // 5. Click Close button -> DespawnSlot(501), clears selection, and suppresses RTT re-bind.
    let hits = build_node_browser_view(&ctrl.state, &mut scratch);
    let Some(close_rect) = hits
        .iter()
        .find(|h| h.action == NodeBrowserHitAction::Close)
        .map(|h| h.rect)
    else {
        panic!("Close rect must exist");
    };
    let out = ctrl.handle_primary_click(
        ray_at_panel_px(
            center,
            close_rect.x + close_rect.w * 0.5,
            close_rect.y + close_rect.h * 0.5,
        ),
        true,
    );
    assert_eq!(
        out,
        Some(NodeBrowserClickOutcome::DespawnSlot { entity_id: 501 })
    );
    assert_eq!(ctrl.state.selected_key(), None);
    ctrl.sync_from_scene(&shared, &scene, None, Mat4::IDENTITY);
    assert!(!ctrl.is_visible());

    // 6. Room switch resets selected_key so previous room selection never leaks.
    let _ = ctrl.state.select_node(node_key);
    shared.set_room_id("other-room".into());
    ctrl.sync_from_scene(&shared, &scene, None, Mat4::IDENTITY);
    assert_eq!(ctrl.state.selected_key(), None);
}
