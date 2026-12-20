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
        None, None, true, false, false, true,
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
    // 1 backdrop + 5 sectors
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
            grab_save, grab_dup, true, true, false, true,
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
    // Not grabbing: 5 sectors (Save/Duplicate hidden; New Entity, Undo, Redo, Inspector, Scale).
    s.set_items(build_items_with_history(
        None, None, true, false, false, true,
    ));
    assert_eq!(s.items.len(), 5);
    assert!(s.items.iter().all(|it| it.id != ContextItemId::Save));
    assert!(s.items.iter().all(|it| it.id != ContextItemId::Duplicate));
    assert_eq!(s.items[0].id, ContextItemId::CreateEntity);
    assert!(s.items[0].enabled);
    assert_eq!(s.items[1].id, ContextItemId::Undo);
    assert!(s.items[1].enabled);
    assert_eq!(s.items[2].id, ContextItemId::Redo);
    assert!(!s.items[2].enabled);
    assert_eq!(s.items[3].id, ContextItemId::Inspector);
    assert!(s.items[3].enabled);
    assert_eq!(s.items[4].id, ContextItemId::Scale);
    assert_eq!(s.items[4].label, "Scale OFF");

    // Press & release on sector 1 (Undo) fires Undo and keeps radial open for repeated steps.
    // With 5 items: sector i center ≈ -90° + i*72° + 36°.
    let undo_angle = (-90.0_f32 + 1.0 * 72.0 + 36.0).to_radians();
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

    // Press & release on sector 3 (Inspector) fires Inspector and closes radial.
    let angle = (-90.0_f32 + 3.0 * 72.0 + 36.0).to_radians();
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
    let off = build_items_with_history(None, None, false, false, false, true);
    let on = build_items_with_history(None, None, false, false, true, true);
    let scale_off = off.iter().find(|it| it.id == ContextItemId::Scale).unwrap();
    let scale_on = on.iter().find(|it| it.id == ContextItemId::Scale).unwrap();
    assert_eq!(scale_off.label, "Scale OFF");
    assert_eq!(scale_on.label, "Scale ON");
    assert!(!scale_off.close_on_press);
}

#[test]
fn radial_menu_create_entity_fires_when_enabled() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items_with_history(
        None, None, false, false, false, true,
    ));
    assert_eq!(s.items[0].id, ContextItemId::CreateEntity);
    // Sector 0 of 5: center ≈ -54°.
    let angle = (-90.0_f32 + 36.0).to_radians();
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
fn radial_menu_create_entity_disabled_when_not_live() {
    let items = build_items_with_history(None, None, false, false, false, false);
    let create = items
        .iter()
        .find(|it| it.id == ContextItemId::CreateEntity)
        .expect("CreateEntity always listed");
    assert!(!create.enabled);
}

#[test]
fn radial_menu_scale_fires_toggle_and_stays_open() {
    let mut s = open_state(960.0, 540.0);
    s.set_items(build_items_with_history(
        None, None, false, false, false, true,
    ));
    assert_eq!(s.items[4].id, ContextItemId::Scale);
    // Sector 4 of 5: center ≈ -90 + 4*72 + 36 = 234°.
    let angle = (-90.0_f32 + 4.0 * 72.0 + 36.0).to_radians();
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

    // While grabbing a box in Live: Save disabled, Duplicate enabled (+ New Entity · 7 sectors).
    s.set_items(build_items_with_history(
        Some(false),
        Some(true),
        false,
        false,
        false,
        true,
    ));
    assert_eq!(s.items.len(), 7);
    assert_eq!(s.items[0].id, ContextItemId::Save);
    assert!(!s.items[0].enabled);
    assert_eq!(s.items[1].id, ContextItemId::Duplicate);
    assert!(s.items[1].enabled);
    assert_eq!(s.items[2].id, ContextItemId::CreateEntity);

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
