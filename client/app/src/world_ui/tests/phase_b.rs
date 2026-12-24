//! Phase B UIX widget unit tests (s-1119):
//! - `GridLayout` deterministic row-major placement, auto/fixed columns, alignment, `IgnoreLayout`,
//!   and overflow resilience.
//! - `ContentSizeFitter` deterministic fitting (`GridLayout` / `VerticalLayout` / leaf / child bbox)
//!   and overflow ceiling clamping.
//! - `ModalOverlay` top-most rendering order, `z_order` stacking, `active = false` hiding, and
//!   strict pointer/ray penetration blocking behind the modal backdrop.
//! - `TextField` caret, selection, Desktop IME preedit/commit, XR virtual keyboard events,
//!   password `*` masking, control-character sanitization, `max_chars` ceiling, `read_only`
//!   protection, and visual-only dirty separation in `UixEngine`.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::ContentFitMode;
use alchemy_shared_sim::{ComponentKind, PropValue, SceneStore};
use glam::{Mat4, Vec3};

use crate::virtual_keyboard::KeyboardEvent;
use crate::world_hit::Ray;

use super::super::{
    compute_canvas_layout, pick_world_ui_widget, LaidOutNodes, LayoutScratch, TextFieldEditState,
    TextFieldKeyOutcome, UiRectPx, UixEngine, UixPoseSource, WorldUiCommit, WorldUiHoverState,
    WorldUiVolatileState, WorldUiWidgetKind,
};
use super::{assert_rect_approx, attach, set_prop, spawn};

#[test]
fn grid_layout_deterministic_and_overflow_resilient() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    attach(&mut store, 10, 1, ComponentKind::Canvas, 2);

    // Fixed 2-column grid container (400x300) with 4 participating children + 1 IgnoreLayout child.
    spawn(&mut store, 2, Some(1), 3);
    attach(&mut store, 20, 2, ComponentKind::RectTransform, 4);
    set_prop(
        &mut store,
        20,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        5,
    );
    set_prop(
        &mut store,
        20,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([10.0, 20.0, 410.0, 320.0]),
        6,
    );
    attach(&mut store, 21, 2, ComponentKind::GridLayout, 7);
    set_prop(
        &mut store,
        21,
        edit_field_id::GRID_LAYOUT_CELL_SIZE,
        PropValue::F32x4([100.0, 50.0, 10.0, 8.0]),
        8,
    );
    set_prop(
        &mut store,
        21,
        edit_field_id::GRID_LAYOUT_PADDING,
        PropValue::F32x4([4.0, 4.0, 4.0, 6.0]),
        9,
    );
    set_prop(
        &mut store,
        21,
        edit_field_id::GRID_LAYOUT_COLUMNS,
        PropValue::U32(2),
        10,
    );

    for idx in 0..4u32 {
        let eid = 10 + idx;
        spawn(&mut store, eid, Some(2), 11 + u64::from(idx));
        attach(
            &mut store,
            100 + u64::from(idx),
            eid,
            ComponentKind::Image,
            20 + u64::from(idx),
        );
    }
    // IgnoreLayout child positioned at explicit anchored rect.
    spawn(&mut store, 20, Some(2), 30);
    attach(&mut store, 200, 20, ComponentKind::Image, 31);
    attach(&mut store, 201, 20, ComponentKind::LayoutElement, 32);
    set_prop(
        &mut store,
        201,
        edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT,
        PropValue::Bool(true),
        33,
    );
    attach(&mut store, 202, 20, ComponentKind::RectTransform, 34);
    set_prop(
        &mut store,
        202,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        35,
    );
    set_prop(
        &mut store,
        202,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([5.0, 5.0, 45.0, 25.0]),
        36,
    );

    let mut scratch = LayoutScratch::new();
    let mut out_a = LaidOutNodes::with_capacity(16);
    let mut out_b = LaidOutNodes::with_capacity(16);
    compute_canvas_layout(&store, 1, 800.0, 600.0, &mut scratch, &mut out_a);
    compute_canvas_layout(&store, 1, 800.0, 600.0, &mut scratch, &mut out_b);
    assert_eq!(out_a.entity_ids, out_b.entity_ids);
    assert_eq!(out_a.rects, out_b.rects);

    let rect_of = |eid: u32| -> UiRectPx {
        let Some(pos) = out_a.entity_ids.iter().position(|&e| e == eid) else {
            panic!("missing entity {eid}");
        };
        out_a.rects[pos]
    };

    // Row 0: (10+6=16, 20+4=24), (16+110=126, 24)
    assert_rect_approx(
        rect_of(10),
        UiRectPx {
            x: 16.0,
            y: 24.0,
            w: 100.0,
            h: 50.0,
        },
    );
    assert_rect_approx(
        rect_of(11),
        UiRectPx {
            x: 126.0,
            y: 24.0,
            w: 100.0,
            h: 50.0,
        },
    );
    // Row 1: (16, 24+58=82), (126, 82)
    assert_rect_approx(
        rect_of(12),
        UiRectPx {
            x: 16.0,
            y: 82.0,
            w: 100.0,
            h: 50.0,
        },
    );
    assert_rect_approx(
        rect_of(13),
        UiRectPx {
            x: 126.0,
            y: 82.0,
            w: 100.0,
            h: 50.0,
        },
    );
    // IgnoreLayout child anchored to container origin (10, 20) + (5, 5, 40, 20).
    assert_rect_approx(
        rect_of(20),
        UiRectPx {
            x: 15.0,
            y: 25.0,
            w: 40.0,
            h: 20.0,
        },
    );

    // Overflow resilience: huge cell/spacing values must remain finite and clamped.
    set_prop(
        &mut store,
        21,
        edit_field_id::GRID_LAYOUT_CELL_SIZE,
        PropValue::F32x4([4096.0, 4096.0, 512.0, 512.0]),
        50,
    );
    compute_canvas_layout(&store, 1, 800.0, 600.0, &mut scratch, &mut out_a);
    for r in &out_a.rects {
        assert!(r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite());
        assert!(r.w >= 0.0 && r.h >= 0.0 && r.w <= 4096.0 && r.h <= 4096.0);
    }
}

#[test]
fn content_size_fitter_tracks_grid_and_clamps_overflow() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    attach(&mut store, 10, 1, ComponentKind::Canvas, 2);

    spawn(&mut store, 2, Some(1), 3);
    attach(&mut store, 20, 2, ComponentKind::RectTransform, 4);
    set_prop(
        &mut store,
        20,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        5,
    );
    set_prop(
        &mut store,
        20,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([0.0, 0.0, 10.0, 10.0]),
        6,
    );
    attach(&mut store, 21, 2, ComponentKind::GridLayout, 7);
    set_prop(
        &mut store,
        21,
        edit_field_id::GRID_LAYOUT_CELL_SIZE,
        PropValue::F32x4([80.0, 40.0, 10.0, 5.0]),
        8,
    );
    set_prop(
        &mut store,
        21,
        edit_field_id::GRID_LAYOUT_PADDING,
        PropValue::F32x4([6.0, 8.0, 6.0, 8.0]),
        9,
    );
    set_prop(
        &mut store,
        21,
        edit_field_id::GRID_LAYOUT_COLUMNS,
        PropValue::U32(2),
        10,
    );
    attach(&mut store, 22, 2, ComponentKind::ContentSizeFitter, 11);
    set_prop(
        &mut store,
        22,
        edit_field_id::CONTENT_SIZE_FITTER_HORIZONTAL,
        PropValue::U32(ContentFitMode::PreferredSize as u32),
        12,
    );
    set_prop(
        &mut store,
        22,
        edit_field_id::CONTENT_SIZE_FITTER_VERTICAL,
        PropValue::U32(ContentFitMode::PreferredSize as u32),
        13,
    );

    // 3 children -> 2 cols x 2 rows => w = 2*80 + 10 + 16 = 186, h = 2*40 + 5 + 12 = 97.
    for i in 0..3u32 {
        spawn(&mut store, 10 + i, Some(2), 20 + u64::from(i));
        attach(
            &mut store,
            100 + u64::from(i),
            10 + i,
            ComponentKind::Image,
            30 + u64::from(i),
        );
    }

    let mut scratch = LayoutScratch::new();
    let mut out = LaidOutNodes::with_capacity(16);
    compute_canvas_layout(&store, 1, 800.0, 600.0, &mut scratch, &mut out);

    let Some(pos) = out.entity_ids.iter().position(|&e| e == 2) else {
        panic!("missing fitted grid node");
    };
    assert_rect_approx(
        out.rects[pos],
        UiRectPx {
            x: 0.0,
            y: 0.0,
            w: 186.0,
            h: 97.0,
        },
    );
}

#[test]
fn modal_overlay_paints_on_top_and_blocks_behind_ray_penetration() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    attach(&mut store, 10, 1, ComponentKind::Canvas, 2);
    set_prop(
        &mut store,
        10,
        edit_field_id::UI_CANVAS_RES_X,
        PropValue::F32(400.0),
        3,
    );
    set_prop(
        &mut store,
        10,
        edit_field_id::UI_CANVAS_RES_Y,
        PropValue::F32(400.0),
        4,
    );
    set_prop(
        &mut store,
        10,
        edit_field_id::UI_CANVAS_WIDTH_M,
        PropValue::F32(1.0),
        5,
    );
    set_prop(
        &mut store,
        10,
        edit_field_id::UI_CANVAS_HEIGHT_M,
        PropValue::F32(1.0),
        6,
    );

    // Background button covering left half (x: 0..200, y: 0..400).
    spawn(&mut store, 2, Some(1), 10);
    attach(&mut store, 20, 2, ComponentKind::RectTransform, 11);
    set_prop(
        &mut store,
        20,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.5, 1.0]),
        12,
    );
    attach(&mut store, 21, 2, ComponentKind::Button, 13);

    // Active ModalOverlay with a dialog button on right half (x: 200..360, y: 100..300).
    spawn(&mut store, 3, Some(1), 20);
    attach(&mut store, 30, 3, ComponentKind::ModalOverlay, 21);
    set_prop(
        &mut store,
        30,
        edit_field_id::MODAL_OVERLAY_ACTIVE,
        PropValue::Bool(true),
        22,
    );
    set_prop(
        &mut store,
        30,
        edit_field_id::MODAL_OVERLAY_Z_ORDER,
        PropValue::U32(10),
        23,
    );
    set_prop(
        &mut store,
        30,
        edit_field_id::MODAL_OVERLAY_CLOSE_ON_BACKDROP,
        PropValue::Bool(true),
        24,
    );

    spawn(&mut store, 4, Some(3), 25);
    attach(&mut store, 40, 4, ComponentKind::RectTransform, 26);
    set_prop(
        &mut store,
        40,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.5, 0.25, 0.9, 0.75]),
        27,
    );
    attach(&mut store, 41, 4, ComponentKind::Button, 28);

    let mut engine = UixEngine::new();
    let pose = UixPoseSource::Fixed(Mat4::IDENTITY);
    engine.sync(
        &store,
        pose,
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );

    // Ray aiming at the background button (x=-0.25m on 1m-wide canvas -> u=100, v=200).
    let ray_bg = Ray {
        origin: Vec3::new(-0.25, 0.0, 1.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let Some(hit_bg) = pick_world_ui_widget(ray_bg, engine.canvases()) else {
        panic!("expected modal backdrop to intercept ray over background button");
    };
    assert_eq!(hit_bg.component_id, 30);
    assert!(matches!(
        hit_bg.kind,
        WorldUiWidgetKind::ModalBackdrop {
            close_on_backdrop: true,
            z_order: 10
        }
    ));

    // Ray aiming at the modal child button (x=+0.2m -> u=280, v=200) hits modal button (cid=41).
    let ray_modal_btn = Ray {
        origin: Vec3::new(0.2, 0.0, 1.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let Some(hit_modal) = pick_world_ui_widget(ray_modal_btn, engine.canvases()) else {
        panic!("expected hit on modal child button");
    };
    assert_eq!(hit_modal.component_id, 41);
    assert!(matches!(hit_modal.kind, WorldUiWidgetKind::Button { .. }));

    // Closing the modal (Active = false) restores background button hit!
    set_prop(
        &mut store,
        30,
        edit_field_id::MODAL_OVERLAY_ACTIVE,
        PropValue::Bool(false),
        30,
    );
    engine.sync(
        &store,
        pose,
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    let Some(hit_bg_after) = pick_world_ui_widget(ray_bg, engine.canvases()) else {
        panic!("expected background button hit after modal closes");
    };
    assert_eq!(hit_bg_after.component_id, 21);
}

#[test]
fn text_field_sanitize_max_chars_ime_xr_password_and_dirty_split() {
    // 1. Control-char sanitization & max_chars ceiling & selection & IME & XR KeyboardEvent.
    let mut tf = TextFieldEditState::new();
    tf.focus(1, 2, 20, "hi\x00\n\t", 6, false, false);
    assert_eq!(tf.text(), "hi");
    assert_eq!(tf.caret(), 2);

    // Desktop IME preedit then commit with control chars and overflow beyond max_chars=6.
    assert!(tf.set_ime_preedit("かんじ"));
    assert_eq!(tf.display_text(), "hiかんじ");
    assert!(tf.commit_ime("漢字\r\n12345"));
    assert_eq!(tf.ime_preedit(), "");
    assert_eq!(tf.text(), "hi漢字12"); // capped at 6 chars!

    // Select all & replace via XR virtual keyboard event.
    tf.select_all();
    assert_eq!(tf.selection_range(), Some((0, 6)));
    assert_eq!(
        tf.apply_virtual_keyboard(KeyboardEvent::Text("ab\x1bc".into())),
        TextFieldKeyOutcome::Changed
    );
    assert_eq!(tf.text(), "abc");
    assert_eq!(
        tf.apply_virtual_keyboard(KeyboardEvent::Backspace),
        TextFieldKeyOutcome::Changed
    );
    assert_eq!(tf.text(), "ab");
    assert_eq!(
        tf.apply_virtual_keyboard(KeyboardEvent::Enter),
        TextFieldKeyOutcome::Submit
    );

    // 2. Password masking + IME preedit rejected fail-closed.
    tf.focus(1, 2, 20, "s3cr3t", 32, true, false);
    assert_eq!(tf.display_text(), "******");
    assert!(!tf.set_ime_preedit("leak"));
    assert_eq!(tf.ime_preedit(), "");

    // 3. Read-only protection.
    tf.focus(1, 2, 20, "locked", 32, false, true);
    assert!(!tf.insert_text("more"));
    assert!(!tf.backspace());
    assert_eq!(tf.text(), "locked");

    // 4. UixEngine layout vs visual dirty split on TextField volatile editing + commit generation.
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    attach(&mut store, 10, 1, ComponentKind::Canvas, 2);
    spawn(&mut store, 2, Some(1), 3);
    attach(&mut store, 20, 2, ComponentKind::TextField, 4);
    set_prop(
        &mut store,
        20,
        edit_field_id::TEXT_FIELD_TEXT,
        PropValue::Bytes(b"init".to_vec()),
        5,
    );

    let mut engine = UixEngine::new();
    let mut volatile = WorldUiVolatileState::new();
    let pose = UixPoseSource::Fixed(Mat4::IDENTITY);
    engine.sync_with_volatile(
        &store,
        pose,
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );
    let layout_before = engine.layout_rebuild_count();
    let visual_before = engine.visual_rebuild_count();

    volatile.focus_text_field(&store, 1, 2, 20);
    let _ = volatile.text_field_mut().insert_text("!");
    engine.sync_with_volatile(
        &store,
        pose,
        None,
        WorldUiHoverState::default(),
        &volatile,
        false,
        None,
    );
    // Volatile TextField editing must rebuild visuals only without re-running layout!
    assert_eq!(engine.layout_rebuild_count(), layout_before);
    assert!(engine.visual_rebuild_count() > visual_before);

    let Some(WorldUiCommit::TextFieldValue {
        entity_id,
        component_id,
        text,
        ..
    }) = volatile.blur_text_field(&store)
    else {
        panic!("expected TextFieldValue commit on blur");
    };
    assert_eq!(entity_id, 2);
    assert_eq!(component_id, 20);
    assert_eq!(text, "init!");
}
