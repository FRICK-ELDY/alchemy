use super::*;
use crate::system_ui::paint::AdaptedLayout;

fn focused_kb() -> VirtualKeyboardState {
    let mut kb = VirtualKeyboardState::default();
    kb.set_visible(true);
    kb.ensure_layout();
    kb
}

fn key_rect(kb: &VirtualKeyboardState, id: KeyId) -> [f32; 4] {
    kb.hits
        .iter()
        .find(|k| k.id == id)
        .map(|k| k.rect)
        .expect("key")
}

#[test]
fn press_a_emits_lowercase() {
    let mut kb = focused_kb();
    let [x, y, w, h] = key_rect(&kb, KeyId::Char('a'));
    assert_eq!(
        kb.press(x + w * 0.5, y + h * 0.5),
        PressResult::Consumed(Some(KeyboardEvent::Text("a".into())))
    );
}

#[test]
fn shift_then_a_emits_uppercase_and_clears_shift() {
    let mut kb = focused_kb();
    let shift = key_rect(&kb, KeyId::Shift);
    let a = key_rect(&kb, KeyId::Char('a'));
    assert_eq!(
        kb.press(shift[0] + 1.0, shift[1] + 1.0),
        PressResult::Consumed(None)
    );
    assert!(kb.shift);
    assert_eq!(
        kb.press(a[0] + 1.0, a[1] + 1.0),
        PressResult::Consumed(Some(KeyboardEvent::Text("A".into())))
    );
    assert!(!kb.shift);
}

#[test]
fn set_pointer_stable_hover_does_not_rebuild_hits() {
    let mut kb = focused_kb();
    let hits_ptr = kb.hits.as_ptr();
    let len = kb.hits.len();
    let [x, y, w, h] = key_rect(&kb, KeyId::Char('a'));
    assert!(kb.set_pointer(x + w * 0.5, y + h * 0.5));
    assert!(!kb.set_pointer(x + w * 0.5, y + h * 0.5));
    assert_eq!(kb.hits.as_ptr(), hits_ptr);
    assert_eq!(kb.hits.len(), len);
}

#[test]
fn hover_dirty_updates_colors_without_relabel() {
    let mut kb = focused_kb();
    let mut layout = AdaptedLayout::default();
    build_keyboard_view(&mut layout, &mut kb);
    let _ = kb.take_paint_dirty(); // bake consumed Full (as SystemUi sync does)
    let label_before = layout.meta[2]
        .label
        .as_ref()
        .map(|l| l.text.as_str().to_owned())
        .expect("first key label");
    let [x, y, w, h] = key_rect(&kb, KeyId::Char('a'));
    assert!(kb.set_pointer(x + w * 0.5, y + h * 0.5));
    assert_eq!(kb.take_paint_dirty(), PaintDirty::Hover);
    apply_keyboard_hover_colors(&mut layout, &kb);
    let label_after = layout.meta[2]
        .label
        .as_ref()
        .map(|l| l.text.as_str())
        .expect("first key label");
    assert_eq!(label_before, label_after);
    assert_eq!(layout.paint.prims.len(), 1 + kb.hits.len() * 2);
}

#[test]
fn key_faces_match_paint_rects() {
    let mut kb = focused_kb();
    let mut layout = AdaptedLayout::default();
    build_keyboard_view(&mut layout, &mut kb);
    let faces = key_face_rects(&mut kb);
    assert!(!faces.is_empty());
    for (rect, _) in &faces {
        let matched = layout.paint.prims.iter().any(|p| p.rect == *rect);
        assert!(matched, "key face {:?} missing from paint", rect);
    }
}

#[test]
fn snap_hits_match_snapped_paint() {
    let mut kb = focused_kb();
    let mut layout = AdaptedLayout::default();
    build_keyboard_view(&mut layout, &mut kb);
    crate::system_ui::paint::snap_adapted_layout_pixels(&mut layout);
    kb.snap_hits_pixels();
    for hit in &kb.hits {
        assert!(
            layout.paint.prims.iter().any(|p| p.rect == hit.rect),
            "snapped hit {:?} missing from snapped paint",
            hit.rect
        );
    }
}

#[test]
fn hidden_builds_empty() {
    let mut kb = VirtualKeyboardState::default();
    let mut layout = AdaptedLayout::default();
    build_keyboard_view(&mut layout, &mut kb);
    assert!(layout.paint.prims.is_empty());
}

#[test]
fn ime_toggle_emits_event_and_label_tracks_chrome() {
    let mut kb = focused_kb();
    let [x, y, w, h] = key_rect(&kb, KeyId::ImeToggle);
    assert_eq!(
        kb.press(x + w * 0.5, y + h * 0.5),
        PressResult::Consumed(Some(KeyboardEvent::ImeToggle))
    );
    assert!(!kb.ime_on);
    kb.set_ime_chrome(true, "한");
    let mut layout = AdaptedLayout::default();
    build_keyboard_view(&mut layout, &mut kb);
    let has_han = layout.meta.iter().any(|m| {
        m.label
            .as_ref()
            .map(|l| l.text.as_str() == "한")
            .unwrap_or(false)
    });
    assert!(has_han, "IME-on face should follow Desktop chrome label");
}

#[test]
fn ime_lang_emits_cycle_profile() {
    let mut kb = focused_kb();
    let [x, y, w, h] = key_rect(&kb, KeyId::ImeLang);
    assert_eq!(
        kb.press(x + w * 0.5, y + h * 0.5),
        PressResult::Consumed(Some(KeyboardEvent::ImeCycleProfile))
    );
}
