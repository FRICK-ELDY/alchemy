use super::state::{hit_zone, Zone};
use super::*;
use crate::spatial_lens::prim::{unpack_kind, UiPrimKind};
use glam::Mat4;

fn open_state(canvas_w: f32, canvas_h: f32) -> ContextRadialState {
    ContextRadialState {
        canvas_w,
        canvas_h,
        open: true,
        ..Default::default()
    }
}

#[test]
fn inner_zone_at_center() {
    assert_eq!(hit_zone(640.0, 360.0, 1280.0, 720.0, 1), Zone::Inner);
}

#[test]
fn save_arc_near_top() {
    let z = hit_zone(640.0, 360.0 - 120.0, 1280.0, 720.0, 1);
    assert_eq!(z, Zone::Arc(0));
}

#[test]
fn click_fires_on_arc_release() {
    let mut s = open_state(1280.0, 720.0);
    s.set_items(build_items(Some(true)));
    s.set_pointer(640.0, 360.0 - 120.0);
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(
        s.tick_interaction(),
        ContextEvent::Fired(ContextItemId::Save)
    );
    assert!(s.open);
}

#[test]
fn click_disabled_sets_status() {
    let mut s = open_state(1280.0, 720.0);
    s.set_items(build_items(Some(false)));
    s.set_pointer(640.0, 360.0 - 120.0);
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert!(s.status.contains("blake3"));
    assert!(s.open);
}

#[test]
fn grab_hold_then_release_on_save_fires() {
    // LMB already down (Grab) when menu opens — only release over Save fires.
    let mut s = open_state(1280.0, 720.0);
    s.set_items(build_items(Some(true)));
    s.primary_down = true;
    s.was_primary_down = true;
    s.set_pointer(640.0, 360.0);
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.set_pointer(640.0, 360.0 - 120.0);
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(
        s.tick_interaction(),
        ContextEvent::Fired(ContextItemId::Save)
    );
}

#[test]
fn pointer_left_menu_beyond_leave_pad() {
    assert!(!pointer_left_menu(640.0, 360.0, 1280.0, 720.0));
    assert!(!pointer_left_menu(640.0, 360.0 - 180.0, 1280.0, 720.0));
    assert!(pointer_left_menu(640.0, 360.0 - 280.0, 1280.0, 720.0));
}

#[test]
fn hand_reanchor_keeps_open() {
    let mut s = ContextRadialState::default();
    assert!(s.toggle_or_reanchor(HandSide::Right));
    assert_eq!(s.owner, Some(HandSide::Right));
    assert!(s.toggle_or_reanchor(HandSide::Left));
    assert!(s.open);
    assert_eq!(s.owner, Some(HandSide::Left));
    assert!(!s.toggle_or_reanchor(HandSide::Left));
    assert!(!s.open);
}

#[test]
fn hand_reanchor_clears_status() {
    let mut s = ContextRadialState::default();
    assert!(s.toggle_or_reanchor(HandSide::Right));
    s.set_status("put_back failed");
    assert!(s.toggle_or_reanchor(HandSide::Left));
    assert!(s.status.is_empty());
    assert!(s.open);
}

#[test]
fn desktop_toggle() {
    let mut s = ContextRadialState::default();
    s.toggle_desktop();
    assert!(s.open);
    s.toggle_desktop();
    assert!(!s.open);
}

#[test]
fn close_clears_status() {
    let mut s = ContextRadialState::default();
    s.toggle_desktop();
    s.set_status("put-back ok");
    s.close();
    assert!(s.status.is_empty());
}

#[test]
fn miss_clear_pointer_suppresses_release_fire_and_hover() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items(Some(true)));
    s.set_pointer(480.0, 270.0 - 120.0);
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert_eq!(s.hover, Some(0));
    // Board Miss: clear UV + hover, then release must not fire.
    s.clear_pointer();
    assert!(s.pointer.is_none());
    assert!(s.hover.is_none());
    s.primary_down = false;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert!(s.hover.is_none());
}

#[test]
fn uix_sync_emits_outlined_arc_sectors_hub_status_and_crosshair() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items(Some(false)));
    s.set_status("Saving");
    s.set_pointer(480.0, 270.0);

    let mut uix = ContextRadialUix::new();
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    uix.sync_and_append(&s, Mat4::IDENTITY, false, None, &mut headers, &mut prims);

    assert_eq!(headers.len(), 1, "1 local UIX Canvas = 1 GpuPanelHeader");
    assert_eq!(headers[0].lod_level, 0, "Context Radial stays on LOD0");
    assert!((headers[0].dimensions[0] - 960.0).abs() < 0.01);
    assert!((headers[0].dimensions[1] - 540.0).abs() < 0.01);

    let arc_count = prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .count();
    let box_count = prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox)
        .count();
    let glyph_count = prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::MsdfGlyph)
        .count();
    // 1 backdrop OutlinedArc + 1 Save OutlinedArc
    assert_eq!(arc_count, 2);
    // 1 center hub + 3 crosshair parts
    assert_eq!(box_count, 4);
    // "Save" (4) + "Saving" (6)
    assert_eq!(glyph_count, 10);

    // Crosshair tip is the last RoundedBox prim, centered at (480, 270) in Y-up board space.
    let Some(tip) = prims
        .iter()
        .rev()
        .find(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox)
    else {
        panic!("expected crosshair tip prim");
    };
    assert!((tip.rect[0] - (480.0 - 3.0)).abs() < 0.1);
    assert!((tip.rect[1] - (270.0 - 3.0)).abs() < 0.1);

    // Clearing pointer hides all 3 crosshair prims, leaving only the center hub RoundedBox.
    s.clear_pointer();
    headers.clear();
    prims.clear();
    uix.sync_and_append(&s, Mat4::IDENTITY, false, None, &mut headers, &mut prims);
    let box_count_after = prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::RoundedBox)
        .count();
    assert_eq!(box_count_after, 1, "only center hub remains after Miss");
}

#[test]
fn uix_hover_patches_outlined_arc_color_without_layout_rebuild() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items_with_history(
        None,
        None,
        true,
        false,
        false,
        true,
        Some(false),
    ));
    s.set_pointer(480.0, 270.0);

    let mut uix = ContextRadialUix::new();
    uix.sync(&s, Mat4::IDENTITY, false, None);
    let layout_before = uix.engine().layout_rebuild_count();
    let Some(canvas) = uix.engine().canvases().first() else {
        panic!("expected baked local radial canvas");
    };
    let before_colors: Vec<u32> = canvas
        .prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .map(|p| p.color_rgba)
        .collect();
    // 1 backdrop + 5 sectors (Dev Tool unequipped)
    assert_eq!(before_colors.len(), 6);

    // Hover sector 0 without moving pointer -> pure O(1) hover patch, 0 layout rebuilds.
    s.hover = Some(0);
    uix.sync(&s, Mat4::IDENTITY, false, None);
    assert_eq!(
        uix.engine().layout_rebuild_count(),
        layout_before,
        "hover-only change must not re-run layout"
    );
    let Some(canvas_after) = uix.engine().canvases().first() else {
        panic!("expected baked local radial canvas after hover");
    };
    let after_colors: Vec<u32> = canvas_after
        .prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .map(|p| p.color_rgba)
        .collect();
    assert_eq!(before_colors[0], after_colors[0], "backdrop unchanged");
    assert_ne!(
        before_colors[1], after_colors[1],
        "hovered sector OutlinedArc fill color must update"
    );
}

#[test]
fn uix_arc_layout_sectors_align_with_hit_zone_for_multi_item_rings() {
    for (grab_save, grab_dup, expected_n) in [(None, None, 5usize), (Some(true), Some(true), 7)] {
        let mut s = open_state(960.0, 540.0);
        s.set_items(build_items_with_history(
            grab_save,
            grab_dup,
            true,
            true,
            false,
            true,
            Some(false),
        ));
        assert_eq!(s.items.len(), expected_n);

        let mut uix = ContextRadialUix::new();
        uix.sync(&s, Mat4::IDENTITY, false, None);
        let Some(canvas) = uix.engine().canvases().first() else {
            panic!("expected baked local radial canvas");
        };
        assert_eq!(canvas.widgets.len(), expected_n);

        let step_deg = 360.0 / (expected_n as f32);
        for i in 0..expected_n {
            // Center of sector i in screen Y-down coords (matches hit_zone).
            let angle = (-90.0_f32 + (i as f32 + 0.5) * step_deg).to_radians();
            let px = 480.0 + 120.0 * angle.cos();
            let py = 270.0 + 120.0 * angle.sin();
            assert_eq!(hit_zone(px, py, 960.0, 540.0, expected_n), Zone::Arc(i));
            let Some(arc) = canvas.widgets[i].polar_arc else {
                panic!("expected polar_arc on sector widget {i}");
            };
            assert!(
                arc.contains(px, py),
                "sector {i}/{expected_n} polar_arc must contain hit_zone center ({px}, {py})"
            );
        }
    }
}

#[test]
fn save_button_hidden_when_not_grabbing() {
    assert!(build_items(None).is_empty());

    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items(None));
    s.set_pointer(480.0, 270.0 - 120.0);
    assert!(s.hit_item_with_rect(480.0, 270.0 - 120.0).is_none());
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert!(s.hover.is_none());
    assert!(s.status.is_empty());

    let mut uix = ContextRadialUix::new();
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    uix.sync_and_append(&s, Mat4::IDENTITY, false, None, &mut headers, &mut prims);
    // Only backdrop OutlinedArc (no Save sector), 1 hub + 3 crosshair RoundedBox, 0 glyphs.
    let arc_count = prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::OutlinedArc)
        .count();
    let glyph_count = prims
        .iter()
        .filter(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::MsdfGlyph)
        .count();
    assert_eq!(arc_count, 1);
    assert_eq!(glyph_count, 0);
}

#[test]
fn hover_cleared_when_items_removed_while_hovering() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items(Some(true)));
    s.set_pointer(480.0, 270.0 - 120.0);
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert_eq!(s.hover, Some(0));

    // Grab released while hovering Save: items become empty, hover must not dangle.
    s.set_items(build_items(None));
    assert!(s.hover.is_none());
    s.primary_down = false;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert!(s.hover.is_none());
}

#[test]
fn hover_cleared_when_item_becomes_disabled_while_hovering() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items(Some(true)));
    s.set_pointer(480.0, 270.0 - 120.0);
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert_eq!(s.hover, Some(0));

    // Same item count, but Save becomes disabled: hover must not point at a disabled item.
    s.set_items(build_items(Some(false)));
    assert!(s.hover.is_none());
}

#[test]
fn radial_menu_exposes_undo_and_redo_items_and_fires_when_enabled() {
    let mut s = open_state(960.0, 540.0);
    // Not grabbing, Dev Tool unequipped: 5 sectors (Save/Duplicate/New Entity hidden; Undo, Redo, Inspector, Scale, Dev Tool).
    s.set_items(build_items_with_history(
        None,
        None,
        true,
        false,
        false,
        true,
        Some(false),
    ));
    assert_eq!(s.items.len(), 5);
    assert!(s.items.iter().all(|it| it.id != ContextItemId::Save));
    assert!(s.items.iter().all(|it| it.id != ContextItemId::Duplicate));
    assert!(s
        .items
        .iter()
        .all(|it| it.id != ContextItemId::CreateEntity));
    assert_eq!(s.items[0].id, ContextItemId::Undo);
    assert!(s.items[0].enabled);
    assert_eq!(s.items[1].id, ContextItemId::Redo);
    assert!(!s.items[1].enabled);
    assert_eq!(s.items[2].id, ContextItemId::Inspector);
    assert!(s.items[2].enabled);
    assert_eq!(s.items[3].id, ContextItemId::Scale);
    assert_eq!(s.items[3].label, "Scale OFF");
    assert_eq!(s.items[4].id, ContextItemId::DevTool);
    assert_eq!(s.items[4].label, "Dev Tool");

    // Press & release on sector 0 (Undo) fires Undo and keeps radial open for repeated steps.
    // With 5 items: sector i center ≈ -90° + i*72° + 36°.
    let undo_angle = (-90.0_f32 + 36.0).to_radians();
    s.set_pointer(
        480.0 + 120.0 * undo_angle.cos(),
        270.0 + 120.0 * undo_angle.sin(),
    );
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(
        s.tick_interaction(),
        ContextEvent::Fired(ContextItemId::Undo)
    );
    assert!(s.open, "Undo must keep context radial open");

    // Press & release on sector 2 (Inspector) fires Inspector and closes radial.
    let angle = (-90.0_f32 + 2.0 * 72.0 + 36.0).to_radians();
    s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(
        s.tick_interaction(),
        ContextEvent::Fired(ContextItemId::Inspector)
    );
    assert!(!s.open, "Inspector toggle must close context radial");
}

#[test]
fn radial_menu_scale_toggle_label_reflects_mode() {
    let off = build_items_with_history(None, None, false, false, false, true, Some(false));
    let on = build_items_with_history(None, None, false, false, true, true, Some(true));
    let xr = build_items_with_history(None, None, false, false, false, true, None);
    let Some(scale_off) = off.iter().find(|it| it.id == ContextItemId::Scale) else {
        panic!("Scale item missing (off)");
    };
    let Some(scale_on) = on.iter().find(|it| it.id == ContextItemId::Scale) else {
        panic!("Scale item missing (on)");
    };
    assert_eq!(scale_off.label, "Scale OFF");
    assert_eq!(scale_on.label, "Scale ON");
    assert!(!scale_off.close_on_press);
    let Some(dev_off) = off.iter().find(|it| it.id == ContextItemId::DevTool) else {
        panic!("DevTool item missing (off)");
    };
    let Some(dev_on) = on.iter().find(|it| it.id == ContextItemId::DevTool) else {
        panic!("DevTool item missing (on)");
    };
    let Some(dev_xr) = xr.iter().find(|it| it.id == ContextItemId::DevTool) else {
        panic!("DevTool item missing (xr)");
    };
    assert_eq!(dev_off.label, "Dev Tool");
    assert!(dev_off.enabled);
    assert_eq!(dev_on.label, "Dev Tool ON");
    assert!(dev_on.enabled);
    assert!(!dev_xr.enabled);
    let Some(insp_off) = off.iter().find(|it| it.id == ContextItemId::Inspector) else {
        panic!("Inspector item missing (off)");
    };
    let Some(insp_on) = on.iter().find(|it| it.id == ContextItemId::Inspector) else {
        panic!("Inspector item missing (on)");
    };
    assert_eq!(insp_off.label, "Inspector");
    assert_eq!(insp_on.label, "Open Inspector");
}

#[test]
fn radial_menu_create_entity_hidden_without_dev_tool_and_fires_when_equipped() {
    let unequipped = build_items_with_history(None, None, false, false, false, true, Some(false));
    assert!(unequipped
        .iter()
        .all(|it| it.id != ContextItemId::CreateEntity));
    let xr = build_items_with_history(None, None, false, false, false, true, None);
    assert!(xr.iter().all(|it| it.id != ContextItemId::CreateEntity));

    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items_with_history(
        None,
        None,
        false,
        false,
        false,
        true,
        Some(true),
    ));
    assert_eq!(s.items.len(), 6);
    assert_eq!(s.items[0].id, ContextItemId::CreateEntity);
    // Sector 0 of 6: center ≈ -60°.
    let angle = (-90.0_f32 + 30.0).to_radians();
    s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(
        s.tick_interaction(),
        ContextEvent::Fired(ContextItemId::CreateEntity)
    );
    assert!(!s.open, "CreateEntity closes radial (close_on_press)");
}

#[test]
fn radial_menu_create_entity_disabled_when_not_live_while_dev_tool_equipped() {
    let items = build_items_with_history(None, None, false, false, false, false, Some(true));
    let Some(create) = items.iter().find(|it| it.id == ContextItemId::CreateEntity) else {
        panic!("CreateEntity listed when Dev Tool is equipped");
    };
    assert!(!create.enabled);
}

#[test]
fn radial_menu_scale_fires_toggle_and_stays_open() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items_with_history(
        None,
        None,
        false,
        false,
        false,
        true,
        Some(false),
    ));
    assert_eq!(s.items[3].id, ContextItemId::Scale);
    // Sector 3 of 5: center ≈ -90 + 3*72 + 36 = 162°.
    let angle = (-90.0_f32 + 3.0 * 72.0 + 36.0).to_radians();
    s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(
        s.tick_interaction(),
        ContextEvent::Fired(ContextItemId::Scale)
    );
    assert!(s.open, "Scale toggle must keep context radial open");
}

#[test]
fn radial_menu_shows_duplicate_only_while_grabbing_and_fires_when_enabled() {
    let mut s = open_state(960.0, 540.0);

    // While grabbing a box in Live without Dev Tool: Save disabled, Duplicate enabled (7 sectors).
    s.set_items(build_items_with_history(
        Some(false),
        Some(true),
        false,
        false,
        false,
        true,
        Some(false),
    ));
    assert_eq!(s.items.len(), 7);
    assert_eq!(s.items[0].id, ContextItemId::Save);
    assert!(!s.items[0].enabled);
    assert_eq!(s.items[1].id, ContextItemId::Duplicate);
    assert!(s.items[1].enabled);
    assert_eq!(s.items[2].id, ContextItemId::Undo);

    // Sector 1 of 7: center ≈ -90 + step + half_step.
    let step = 360.0_f32 / 7.0;
    let angle = (-90.0 + step + step * 0.5).to_radians();
    s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(
        s.tick_interaction(),
        ContextEvent::Fired(ContextItemId::Duplicate)
    );
    assert!(!s.open, "Duplicate must close context radial after firing");
}

fn apply_prefab_to_scene_store(
    store: &mut alchemy_shared_sim::SceneStore,
    prefab: &alchemy_protocol::EditSpawnPrefab,
    entity_base: u32,
    comp_base: u64,
    lamport: u64,
) -> u32 {
    let Some(doc) = alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(prefab) else {
        panic!("shared context radial prefab must pass fail-closed wire validation");
    };
    let entity_map: Vec<(u32, u32)> = prefab
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.local_entity_id, entity_base + i as u32))
        .collect();
    let component_map: Vec<(u64, u64)> = prefab
        .components
        .iter()
        .enumerate()
        .map(|(i, c)| (c.local_component_id, comp_base + i as u64))
        .collect();
    let Some(plan) = alchemy_shared_sim::remap_subtree_with_fixed_map(
        &doc.prefab,
        Some(None),
        &entity_map,
        &component_map,
        alchemy_shared_sim::ExternalRefPolicy::Clear,
        alchemy_shared_sim::OpTimestamp::new(lamport, 1),
    ) else {
        panic!("remap_subtree_with_fixed_map must succeed");
    };
    assert!(alchemy_shared_sim::apply_duplicate_plan_sparse(
        store, &plan
    ));
    plan.remap.root_entity_id
}

#[test]
fn s888_shared_context_radial_prefab_renders_and_blocks_non_owner_pointer() {
    use crate::world_hit::Ray;
    use crate::world_ui::{
        can_interact_with_canvas, pick_nearest_world_ui_canvas_for_user,
        pick_world_ui_widget_for_user, UixEngine, UixPoseSource, WorldUiHoverState,
    };
    use alchemy_shared_sim::SceneStore;
    use glam::{Quat, Vec3};

    let items = build_items_with_history(
        Some(true),
        Some(true),
        true,
        false,
        false,
        true,
        Some(false),
    );
    let center = Vec3::new(0.0, 1.5, -1.0);
    let orient = Quat::IDENTITY;
    let Some(prefab) =
        build_shared_context_radial_prefab(center, orient, 960.0, 540.0, &items, "Ready", "alice")
    else {
        panic!("build_shared_context_radial_prefab must succeed for valid owner_sub");
    };

    // Fail-closed on empty/padded/control owner_sub.
    assert!(
        build_shared_context_radial_prefab(center, orient, 960.0, 540.0, &items, "", "").is_none()
    );
    assert!(build_shared_context_radial_prefab(
        center, orient, 960.0, 540.0, &items, "", " alice "
    )
    .is_none());

    let mut store = SceneStore::new();
    let root_eid = apply_prefab_to_scene_store(&mut store, &prefab, 100, 1000, 1);

    assert!(store.has_context_radial_root(root_eid));
    assert_eq!(
        store.effective_context_radial_owner(root_eid),
        Ok(Some("alice"))
    );
    assert!(has_live_shared_context_radial(&store, Some("alice")));
    assert!(!has_live_shared_context_radial(&store, Some("bob")));
    assert!(!has_live_shared_context_radial(&store, None));

    // Both owner ("alice") and non-owner ("bob" / host) render the exact same shared Canvas.
    let mut peer_engine = UixEngine::new();
    let board_mat = Mat4::from_rotation_translation(orient, center);
    peer_engine.sync(
        &store,
        UixPoseSource::Fixed(board_mat),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(peer_engine.canvases().len(), 1);
    assert_eq!(peer_engine.canvases()[0].entity_id, root_eid);

    // Ray aimed at the center of the first enabled arc sector (item 0).
    let slot_arc_deg = 360.0 / (items.len() as f32);
    let mid_rad = (90.0 - 0.5 * slot_arc_deg).to_radians();
    let mid_r_m = 0.098;
    let aim_target = center + Vec3::new(mid_r_m * mid_rad.cos(), mid_r_m * mid_rad.sin(), 0.0);
    let ray = Ray {
        origin: Vec3::new(0.0, 1.5, 0.0),
        dir: (aim_target - Vec3::new(0.0, 1.5, 0.0)).normalize(),
    };

    // Owner ("alice") can interact and resolves her hover Button component ID.
    assert!(can_interact_with_canvas(&store, root_eid, Some("alice")));
    assert!(
        pick_world_ui_widget_for_user(ray, peer_engine.canvases(), &store, Some("alice")).is_some()
    );
    assert!(pick_nearest_world_ui_canvas_for_user(
        ray,
        peer_engine.canvases(),
        &store,
        Some("alice")
    )
    .is_some());
    assert!(resolve_owned_hover_button_cid(&store, Some("alice"), Some(0)).is_some());

    // Non-owner ("bob", including Privileged host with different sub) and unauthenticated (None)
    // cannot hover or click Alice's shared Context Radial.
    for foreign in [Some("bob"), Some("host_owner"), None] {
        assert!(!can_interact_with_canvas(&store, root_eid, foreign));
        assert!(
            pick_world_ui_widget_for_user(ray, peer_engine.canvases(), &store, foreign).is_none()
        );
        assert!(pick_nearest_world_ui_canvas_for_user(
            ray,
            peer_engine.canvases(),
            &store,
            foreign
        )
        .is_none());
    }
}

#[test]
fn s888_sync_tracker_and_leave_cleanup_leave_no_ghost_radials() {
    use alchemy_shared_sim::{CrdtOp, OpTimestamp, SceneStore, TRASH_ENTITY_ID};
    use glam::{Quat, Vec3};

    let mut tracker = ContextRadialSyncTracker::new();
    let mut state = open_state(960.0, 540.0);
    state.set_items(build_items_with_history(
        None,
        None,
        false,
        false,
        false,
        true,
        Some(false),
    ));
    let pose = (Vec3::new(0.0, 1.4, -0.8), Quat::IDENTITY);

    // Offline / disconnected -> no shared command emitted (local fallback).
    assert!(tracker
        .poll_command(true, false, Some(pose), &state)
        .is_none());

    // Connected + open -> OpenOrRebuild.
    assert!(matches!(
        tracker.poll_command(true, true, Some(pose), &state),
        Some(SharedContextRadialCommand::OpenOrRebuild { .. })
    ));
    // Unchanged frame -> no-op.
    assert!(tracker
        .poll_command(true, true, Some(pose), &state)
        .is_none());

    // Status-only change -> lightweight UpdateStatus.
    state.set_status("Undo applied");
    assert!(matches!(
        tracker.poll_command(true, true, Some(pose), &state),
        Some(SharedContextRadialCommand::UpdateStatus(ref s)) if s == "Undo applied"
    ));

    // Close (or session disconnect) -> Close.
    assert!(matches!(
        tracker.poll_command(false, true, None, &state),
        Some(SharedContextRadialCommand::Close)
    ));
    assert!(tracker.poll_command(false, true, None, &state).is_none());

    // Open -> disconnect resets tracker without emitting Close; reconnect re-emits OpenOrRebuild.
    assert!(matches!(
        tracker.poll_command(true, true, Some(pose), &state),
        Some(SharedContextRadialCommand::OpenOrRebuild { .. })
    ));
    assert!(tracker
        .poll_command(true, false, Some(pose), &state)
        .is_none());
    assert!(matches!(
        tracker.poll_command(true, true, Some(pose), &state),
        Some(SharedContextRadialCommand::OpenOrRebuild { .. })
    ));

    // Cleanup on leave/despawn removes only the leaving user's ContextRadialRoot with zero ghosts.
    let Some(alice_prefab) =
        build_shared_context_radial_prefab(pose.0, pose.1, 960.0, 540.0, &state.items, "", "alice")
    else {
        panic!("alice prefab must build");
    };
    let Some(bob_prefab) =
        build_shared_context_radial_prefab(pose.0, pose.1, 960.0, 540.0, &state.items, "", "bob")
    else {
        panic!("bob prefab must build");
    };
    let mut store = SceneStore::new();
    let alice_root = apply_prefab_to_scene_store(&mut store, &alice_prefab, 100, 1000, 1);
    let bob_root = apply_prefab_to_scene_store(&mut store, &bob_prefab, 300, 3000, 2);

    assert_eq!(
        store.context_radial_roots_for_owner("alice"),
        vec![alice_root]
    );
    assert_eq!(store.context_radial_roots_for_owner("bob"), vec![bob_root]);

    // Simulate leave_room despawn (MoveNode to TRASH_ENTITY_ID) for Alice.
    for eid in store.context_radial_roots_for_owner("alice") {
        assert!(store
            .apply_sparse(CrdtOp::MoveNode {
                ts: OpTimestamp::new(10, 1),
                node: eid,
                new_parent: Some(TRASH_ENTITY_ID),
            })
            .is_success());
    }
    assert!(store.context_radial_roots_for_owner("alice").is_empty());
    assert!(!has_live_shared_context_radial(&store, Some("alice")));
    assert_eq!(store.context_radial_roots_for_owner("bob"), vec![bob_root]);
}
