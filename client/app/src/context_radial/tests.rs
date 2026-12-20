use super::state::{hit_zone, Zone};
use super::*;
use crate::system_ui::paint::AdaptedLayout;
use alchemy_ui_core::PaintKind;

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
    let mut s = ContextRadialState::default();
    s.canvas_w = 1280.0;
    s.canvas_h = 720.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 1280.0;
    s.canvas_h = 720.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 1280.0;
    s.canvas_h = 720.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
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
fn build_context_view_snapshot_shapes_and_labels() {
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
    s.set_items(build_items(Some(false)));
    s.set_status("Saving…");
    s.set_pointer(480.0, 270.0);
    let mut view = AdaptedLayout::default();
    build_context_view(&mut view, &s);

    // backdrop + Save rect/label + hub + status + 3 crosshair rects
    assert_eq!(view.paint.prims.len(), 8);
    assert_eq!(view.meta.len(), 8);
    assert_eq!(view.paint.ranges.len(), 8);
    assert!(
        view.hits.is_empty(),
        "radial keeps polar hit, not AdaptedHit"
    );

    let kinds: Vec<_> = view.paint.prims.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        vec![
            PaintKind::Rect,
            PaintKind::Rect,
            PaintKind::GlyphRun,
            PaintKind::Rect,
            PaintKind::GlyphRun,
            PaintKind::Rect,
            PaintKind::Rect,
            PaintKind::Rect,
        ]
    );
    assert_eq!(
        view.meta[2].label.as_ref().map(|l| l.text.as_str()),
        Some("Save")
    );
    assert_eq!(
        view.meta[4].label.as_ref().map(|l| l.text.as_str()),
        Some("Saving…")
    );
    let tip = &view.paint.prims[7];
    assert!((tip.rect[0] - (480.0 - 3.0)).abs() < 0.1);
    assert!((tip.color.rgba[2] - 1.0).abs() < 0.01, "cyan tip");
}

#[test]
fn save_button_hidden_when_not_grabbing() {
    assert!(build_items(None).is_empty());

    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
    s.set_items(build_items(None));
    s.set_pointer(480.0, 270.0 - 120.0);
    assert!(s.hit_item_with_rect(480.0, 270.0 - 120.0).is_none());
    s.primary_down = true;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    s.primary_down = false;
    assert_eq!(s.tick_interaction(), ContextEvent::None);
    assert!(s.hover.is_none());
    assert!(s.status.is_empty());

    let mut view = AdaptedLayout::default();
    build_context_view(&mut view, &s);
    // backdrop + hub + 3 crosshair rects (no Save rect/label)
    assert_eq!(view.paint.prims.len(), 5);
    assert!(view
        .meta
        .iter()
        .all(|m| m.label.as_ref().map(|l| l.text.as_str()) != Some("Save")));
}

#[test]
fn hover_cleared_when_items_removed_while_hovering() {
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;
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
    let mut s = ContextRadialState::default();
    s.canvas_w = 960.0;
    s.canvas_h = 540.0;
    s.open = true;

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
