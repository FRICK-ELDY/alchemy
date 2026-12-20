//! Unit tests for world-space UI layout, dirty-gated baking, resource caps, and button hit testing.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore};
use glam::{Mat4, Vec3};

use crate::world_hit::Ray;

use super::*;

fn ts(l: u64) -> OpTimestamp {
    OpTimestamp::new(l, 1)
}

fn spawn(store: &mut SceneStore, id: u32, parent: Option<u32>, l: u64) {
    assert!(store
        .apply_sparse(CrdtOp::SpawnNode {
            ts: ts(l),
            node: id,
            parent,
        })
        .is_success());
}

fn attach(store: &mut SceneStore, cid: u64, owner: u32, kind: ComponentKind, l: u64) {
    assert!(store
        .apply_sparse(CrdtOp::AttachComponent {
            ts: ts(l),
            component_id: cid,
            owner,
            kind,
        })
        .is_success());
}

fn set_prop(store: &mut SceneStore, cid: u64, key: u32, val: PropValue, l: u64) {
    assert!(store
        .apply_sparse(CrdtOp::SetComponentProperty {
            ts: ts(l),
            component_id: cid,
            prop_key: key,
            value: val,
        })
        .is_success());
}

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

    let mut out = Vec::new();
    compute_canvas_layout(&store, 10, 420.0, 240.0, &mut out);
    assert_eq!(out.len(), 2);
    // Inner height = 240 - 20 = 220; minus spacing 20 = 200 -> 100 each.
    assert_eq!(
        out[0].rect,
        UiRectPx {
            x: 10.0,
            y: 10.0,
            w: 400.0,
            h: 100.0,
        }
    );
    assert_eq!(
        out[1].rect,
        UiRectPx {
            x: 10.0,
            y: 130.0,
            w: 400.0,
            h: 100.0,
        }
    );

    // Disable VerticalLayout and attach HorizontalLayout.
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
    compute_canvas_layout(&store, 10, 420.0, 240.0, &mut out);
    assert_eq!(out.len(), 2);
    // Inner width = 420 - 20 = 400; minus spacing 20 = 380 -> 190 each.
    assert_eq!(
        out[0].rect,
        UiRectPx {
            x: 10.0,
            y: 10.0,
            w: 190.0,
            h: 220.0,
        }
    );
    assert_eq!(
        out[1].rect,
        UiRectPx {
            x: 220.0,
            y: 10.0,
            w: 190.0,
            h: 220.0,
        }
    );
}

#[test]
fn anchored_rect_resolves_normalized_bounds_and_offsets() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::RectTransform, 4);
    attach(&mut store, 102, 11, ComponentKind::Image, 5);
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.25, 0.5, 0.75, 1.0]),
        6,
    );
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([10.0, -5.0, -10.0, -15.0]),
        7,
    );

    let mut out = Vec::new();
    compute_canvas_layout(&store, 10, 400.0, 200.0, &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(
        out[0].rect,
        UiRectPx {
            x: 110.0,
            y: 95.0,
            w: 180.0,
            h: 90.0,
        }
    );
}

#[test]
fn dirty_cache_skips_rebuild_when_scene_and_hover_are_unchanged() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::Button, 4);
    attach(&mut store, 102, 11, ComponentKind::Text, 5);

    let mut cache = WorldUiCache::new();
    cache.sync(&store, None, WorldUiHoverState::default(), false, None);
    assert_eq!(cache.rebuild_count(), 1);
    assert_eq!(cache.canvases().len(), 1);
    assert!(!cache.canvases()[0].prims.is_empty());

    // Same scene + same hover -> no rebuild.
    cache.sync(&store, None, WorldUiHoverState::default(), false, None);
    assert_eq!(cache.rebuild_count(), 1);

    // Hovering button triggers rebuild for highlight color.
    cache.sync(
        &store,
        None,
        WorldUiHoverState {
            hovered_button: Some(101),
            pressed_button: None,
        },
        false,
        None,
    );
    assert_eq!(cache.rebuild_count(), 2);

    // Stage-space transform (XR floor_model) left-multiplies uploaded header matrix.
    let mut headers = Vec::new();
    let mut prims = Vec::new();
    let stage_xform = Mat4::from_translation(Vec3::new(3.0, 1.5, -2.0));
    cache.append_to_upload_transformed(&mut headers, &mut prims, stage_xform);
    assert_eq!(headers.len(), 1);
    assert_eq!(
        Mat4::from_cols_array_2d(&headers[0].world_matrix),
        stage_xform
    );
}

#[test]
fn ray_hits_world_ui_button_and_respects_interactable_flag() {
    let mut store = SceneStore::new();
    spawn(&mut store, 10, None, 1);
    spawn(&mut store, 11, Some(10), 2);
    attach(&mut store, 100, 10, ComponentKind::Canvas, 3);
    attach(&mut store, 101, 11, ComponentKind::Button, 4);
    set_prop(
        &mut store,
        101,
        edit_field_id::UI_BUTTON_PULSE,
        PropValue::U32(7),
        5,
    );

    let mut cache = WorldUiCache::new();
    cache.sync(&store, None, WorldUiHoverState::default(), false, None);
    assert_eq!(cache.canvases().len(), 1);
    // Canvas sits at origin (Mat4::IDENTITY) facing +Z; ray from +Z toward origin hits center.
    let ray = Ray {
        origin: Vec3::new(0.0, 0.0, 2.0),
        dir: Vec3::new(0.0, 0.0, -1.0),
    };
    let hit = pick_world_ui_button(ray, cache.canvases()).expect("center ray should hit button");
    assert_eq!(hit.canvas_entity_id, 10);
    assert_eq!(hit.button_entity_id, 11);
    assert_eq!(hit.button_component_id, 101);
    assert_eq!(hit.current_pulse, 7);

    // Disabling interactable prevents hit.
    set_prop(
        &mut store,
        100,
        edit_field_id::UI_CANVAS_INTERACTABLE,
        PropValue::Bool(false),
        6,
    );
    cache.sync(&store, None, WorldUiHoverState::default(), false, None);
    assert!(pick_world_ui_button(ray, cache.canvases()).is_none());

    // Confirm header matrix stayed finite.
    let _ = Mat4::from_cols_array_2d(&cache.canvases()[0].header.world_matrix);
}

#[test]
fn layout_enforces_max_nodes_per_canvas_ceiling() {
    let mut store = SceneStore::new();
    spawn(&mut store, 1, None, 1);
    attach(&mut store, 1, 1, ComponentKind::Canvas, 2);
    for i in 0..(MAX_NODES_PER_CANVAS as u32 + 40) {
        let eid = 100 + i;
        spawn(&mut store, eid, Some(1), 10 + u64::from(i));
        attach(
            &mut store,
            1000 + u64::from(i),
            eid,
            ComponentKind::Image,
            500 + u64::from(i),
        );
    }

    let mut out = Vec::new();
    compute_canvas_layout(&store, 1, 640.0, 384.0, &mut out);
    assert_eq!(out.len(), MAX_NODES_PER_CANVAS);
}
