//! Unit tests for SoA 2-pass layout, `LayoutElement`, `Mask`, and node ceiling enforcement.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentKind, CrdtOp, PropValue, SceneStore};
use glam::Mat4;

use super::super::*;
use super::{assert_rect_approx, attach, set_prop, spawn, ts};

#[test]
fn vertical_and_horizontal_stack_layout_positions_children_deterministically() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    spawn(&mut store, 12, Some(10), 3);

    attach(&mut store, 100, 10, ComponentKind::Canvas, 4);
    attach(&mut store, 101, 10, ComponentKind::VerticalLayout, 5);
    set_prop(
        &mut store,
        101,
        edit_field_id::VERTICAL_LAYOUT_PADDING,
        PropValue::F32x4([10.0, 10.0, 10.0, 10.0]),
        6,
    );
    set_prop(
        &mut store,
        101,
        edit_field_id::VERTICAL_LAYOUT_SPACING,
        PropValue::F32(20.0),
        7,
    );
    attach(&mut store, 102, 11, ComponentKind::Image, 8);
    attach(&mut store, 103, 12, ComponentKind::Image, 9);

    let mut scratch = LayoutScratch::new();
    let mut out = LaidOutNodes::with_capacity(16);
    compute_canvas_layout(&store, 10, 420.0, 240.0, &mut scratch, &mut out);
    assert_eq!(out.len(), 2);
    assert_rect_approx(
        out.rects[0],
        UiRectPx {
            x: 10.0,
            y: 10.0,
            w: 400.0,
            h: 100.0,
        },
    );
    assert_rect_approx(
        out.rects[1],
        UiRectPx {
            x: 10.0,
            y: 130.0,
            w: 400.0,
            h: 100.0,
        },
    );

    assert!(store
        .apply_sparse(CrdtOp::SetComponentEnabled {
            ts: ts(10),
            component_id: 101,
            enabled: false,
        })
        .is_success());
    attach(&mut store, 104, 10, ComponentKind::HorizontalLayout, 11);
    set_prop(
        &mut store,
        104,
        edit_field_id::HORIZONTAL_LAYOUT_PADDING,
        PropValue::F32x4([10.0, 10.0, 10.0, 10.0]),
        12,
    );
    set_prop(
        &mut store,
        104,
        edit_field_id::HORIZONTAL_LAYOUT_SPACING,
        PropValue::F32(20.0),
        13,
    );
    compute_canvas_layout(&store, 10, 420.0, 240.0, &mut scratch, &mut out);
    assert_eq!(out.len(), 2);
    assert_rect_approx(
        out.rects[0],
        UiRectPx {
            x: 10.0,
            y: 10.0,
            w: 190.0,
            h: 220.0,
        },
    );
    assert_rect_approx(
        out.rects[1],
        UiRectPx {
            x: 220.0,
            y: 10.0,
            w: 190.0,
            h: 220.0,
        },
    );
}

#[test]
fn layout_element_min_preferred_flexible_and_ignore_layout() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    spawn(&mut store, 2, Some(1), 2);
    spawn(&mut store, 3, Some(1), 3);
    spawn(&mut store, 4, Some(1), 4);
    spawn(&mut store, 5, Some(1), 5);

    attach(&mut store, 10, 1, ComponentKind::Canvas, 6);
    attach(&mut store, 11, 1, ComponentKind::HorizontalLayout, 7);
    set_prop(
        &mut store,
        11,
        edit_field_id::HORIZONTAL_LAYOUT_PADDING,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        8,
    );
    set_prop(
        &mut store,
        11,
        edit_field_id::HORIZONTAL_LAYOUT_SPACING,
        PropValue::F32(10.0),
        9,
    );

    // Child 2: Min 50, Pref 100, Flex 0.
    attach(&mut store, 20, 2, ComponentKind::Image, 10);
    attach(&mut store, 21, 2, ComponentKind::LayoutElement, 11);
    set_prop(
        &mut store,
        21,
        edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH,
        PropValue::F32(50.0),
        12,
    );
    set_prop(
        &mut store,
        21,
        edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH,
        PropValue::F32(100.0),
        13,
    );
    set_prop(
        &mut store,
        21,
        edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH,
        PropValue::F32(0.0),
        14,
    );

    // Child 3: Min 40, Pref 60, Flex 1.
    attach(&mut store, 30, 3, ComponentKind::Image, 15);
    attach(&mut store, 31, 3, ComponentKind::LayoutElement, 16);
    set_prop(
        &mut store,
        31,
        edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH,
        PropValue::F32(40.0),
        17,
    );
    set_prop(
        &mut store,
        31,
        edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH,
        PropValue::F32(60.0),
        18,
    );
    set_prop(
        &mut store,
        31,
        edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH,
        PropValue::F32(1.0),
        19,
    );

    // Child 4: Pref 60, Flex 3.
    attach(&mut store, 40, 4, ComponentKind::Image, 20);
    attach(&mut store, 41, 4, ComponentKind::LayoutElement, 21);
    set_prop(
        &mut store,
        41,
        edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH,
        PropValue::F32(60.0),
        22,
    );
    set_prop(
        &mut store,
        41,
        edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH,
        PropValue::F32(3.0),
        23,
    );

    // Child 5: IgnoreLayout = true, anchored to top-right 40x20 badge.
    attach(&mut store, 50, 5, ComponentKind::Image, 24);
    attach(&mut store, 51, 5, ComponentKind::LayoutElement, 25);
    set_prop(
        &mut store,
        51,
        edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT,
        PropValue::Bool(true),
        26,
    );
    attach(&mut store, 52, 5, ComponentKind::RectTransform, 27);
    set_prop(
        &mut store,
        52,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([1.0, 0.0, 1.0, 0.0]),
        28,
    );
    set_prop(
        &mut store,
        52,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([-40.0, 0.0, 0.0, 20.0]),
        29,
    );

    let mut scratch = LayoutScratch::new();
    let mut out = LaidOutNodes::with_capacity(16);
    compute_canvas_layout(&store, 1, 420.0, 100.0, &mut scratch, &mut out);
    assert_eq!(out.len(), 4);
    assert_rect_approx(
        out.rects[0],
        UiRectPx {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
        },
    );
    assert_rect_approx(
        out.rects[1],
        UiRectPx {
            x: 110.0,
            y: 0.0,
            w: 105.0,
            h: 100.0,
        },
    );
    assert_rect_approx(
        out.rects[2],
        UiRectPx {
            x: 225.0,
            y: 0.0,
            w: 195.0,
            h: 100.0,
        },
    );
    assert_rect_approx(
        out.rects[3],
        UiRectPx {
            x: 380.0,
            y: 0.0,
            w: 40.0,
            h: 20.0,
        },
    );

    // Tight container clamps to min.
    compute_canvas_layout(&store, 1, 110.0, 100.0, &mut scratch, &mut out);
    assert_rect_approx(
        out.rects[0],
        UiRectPx {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 100.0,
        },
    );
    assert_rect_approx(
        out.rects[1],
        UiRectPx {
            x: 60.0,
            y: 0.0,
            w: 40.0,
            h: 100.0,
        },
    );
    assert_rect_approx(
        out.rects[2],
        UiRectPx {
            x: 110.0,
            y: 0.0,
            w: 0.0,
            h: 100.0,
        },
    );
}

#[test]
fn mask_propagates_clip_intersection_and_honors_show_mask_graphic() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    spawn(&mut store, 2, Some(1), 2);
    spawn(&mut store, 3, Some(2), 3);

    attach(&mut store, 10, 1, ComponentKind::Canvas, 4);
    set_prop(
        &mut store,
        10,
        edit_field_id::UI_CANVAS_RES_X,
        PropValue::F32(400.0),
        5,
    );
    set_prop(
        &mut store,
        10,
        edit_field_id::UI_CANVAS_RES_Y,
        PropValue::F32(200.0),
        6,
    );
    set_prop(
        &mut store,
        10,
        edit_field_id::UI_CANVAS_BG_COLOR,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        7,
    );

    attach(&mut store, 20, 2, ComponentKind::RectTransform, 8);
    set_prop(
        &mut store,
        20,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        9,
    );
    set_prop(
        &mut store,
        20,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([20.0, 30.0, 120.0, 130.0]),
        10,
    );
    attach(&mut store, 21, 2, ComponentKind::Image, 11);
    attach(&mut store, 22, 2, ComponentKind::Mask, 12);
    set_prop(
        &mut store,
        22,
        edit_field_id::MASK_SHOW_MASK_GRAPHIC,
        PropValue::Bool(false),
        13,
    );

    attach(&mut store, 30, 3, ComponentKind::RectTransform, 14);
    set_prop(
        &mut store,
        30,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 1.0, 1.0]),
        15,
    );
    set_prop(
        &mut store,
        30,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([-10.0, -10.0, 50.0, 50.0]),
        16,
    );
    attach(&mut store, 31, 3, ComponentKind::Image, 17);

    let mut engine = UixEngine::new();
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.canvases().len(), 1);
    let canvas = &engine.canvases()[0];
    assert_eq!(canvas.prims.len(), 1);
    assert_eq!(canvas.prims[0].clip_rect, [20.0, 70.0, 120.0, 170.0]);

    set_prop(
        &mut store,
        22,
        edit_field_id::MASK_SHOW_MASK_GRAPHIC,
        PropValue::Bool(true),
        18,
    );
    engine.sync(
        &store,
        UixPoseSource::Fixed(Mat4::IDENTITY),
        None,
        WorldUiHoverState::default(),
        false,
        None,
    );
    assert_eq!(engine.canvases()[0].prims.len(), 2);
}

#[test]
fn layout_enforces_max_nodes_per_canvas_ceiling() {
    let mut big = SceneStore::new();
    spawn(&mut big, 1, None, 1);
    attach(&mut big, 1, 1, ComponentKind::Canvas, 2);
    for i in 0..(MAX_NODES_PER_CANVAS as u32 + 40) {
        let eid = 100 + i;
        spawn(&mut big, eid, Some(1), 10 + u64::from(i));
        attach(
            &mut big,
            1000 + u64::from(i),
            eid,
            ComponentKind::Image,
            500 + u64::from(i),
        );
    }
    let mut scratch = LayoutScratch::new();
    let mut out = LaidOutNodes::with_capacity(MAX_NODES_PER_CANVAS);
    compute_canvas_layout(&big, 1, 640.0, 384.0, &mut scratch, &mut out);
    assert_eq!(out.len(), MAX_NODES_PER_CANVAS);
}
