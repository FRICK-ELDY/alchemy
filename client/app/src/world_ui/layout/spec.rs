//! Fail-closed `SceneStore` property readers for UI layout components
//! (`RectTransform`, `VerticalLayout`, `HorizontalLayout`, `LayoutElement`, `Mask`).
//!
//! Guarantees:
//! - Non-finite or out-of-range component values fall back to specification defaults.
//! - Deterministic component selection by minimum enabled `ComponentId` per `ComponentKind`.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    LAYOUT_ELEMENT_MAX_FLEX, LAYOUT_ELEMENT_MAX_SIZE_PX, LAYOUT_ELEMENT_UNSET,
    SCROLL_RECT_DEFAULT_SENSITIVITY, SCROLL_RECT_MAX_CONTENT_PX, SCROLL_RECT_MAX_SENSITIVITY,
    SCROLL_RECT_MIN_SENSITIVITY, SLIDER_SCALAR_MAX, SLIDER_SCALAR_MIN, UI_LAYOUT_DEFAULT_PADDING,
    UI_LAYOUT_DEFAULT_SPACING, UI_RECT_DEFAULT_ANCHORS, UI_RECT_DEFAULT_OFFSETS,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};

use crate::spatial_lens::LaserCursorKind;

use super::soa::{LayoutAlign, LayoutDirection, SliderDirection};

#[derive(Clone, Copy, Debug)]
pub(super) struct LayoutContainerSpec {
    pub direction: LayoutDirection,
    pub spacing: f32,
    pub padding: [f32; 4], // [top, right, bottom, left]
    pub align: LayoutAlign,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RectSpec {
    pub anchors: [f32; 4], // [min_x, min_y, max_x, max_y]
    pub offsets: [f32; 4], // [min_x, min_y, max_x, max_y]
}

impl Default for RectSpec {
    fn default() -> Self {
        Self {
            anchors: UI_RECT_DEFAULT_ANCHORS,
            offsets: UI_RECT_DEFAULT_OFFSETS,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LayoutElementSpec {
    pub min_w: f32,
    pub min_h: f32,
    pub pref_w: f32,
    pub pref_h: f32,
    pub flex_w: f32,
    pub flex_h: f32,
    pub ignore_layout: bool,
}

impl Default for LayoutElementSpec {
    fn default() -> Self {
        Self {
            min_w: LAYOUT_ELEMENT_UNSET,
            min_h: LAYOUT_ELEMENT_UNSET,
            pref_w: LAYOUT_ELEMENT_UNSET,
            pref_h: LAYOUT_ELEMENT_UNSET,
            flex_w: LAYOUT_ELEMENT_UNSET,
            flex_h: LAYOUT_ELEMENT_UNSET,
            ignore_layout: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct MaskSpec {
    pub show_mask_graphic: bool,
}

/// True when `entity_id` is live and does not have `NODE_ACTIVE == false`.
#[inline]
pub(crate) fn is_node_active(store: &SceneStore, entity_id: EntityId) -> bool {
    if !store.is_live(entity_id) {
        return false;
    }
    !matches!(
        store.property(entity_id, edit_field_id::NODE_ACTIVE),
        Some(PropValue::Bool(false))
    )
}

/// First enabled attached component of `kind` owned by `entity_id` (deterministic min `ComponentId`).
#[inline]
pub(crate) fn first_enabled_component(
    store: &SceneStore,
    entity_id: EntityId,
    kind: ComponentKind,
) -> Option<ComponentId> {
    store
        .entity_components(entity_id)
        .filter(|c| c.attached && c.enabled && c.kind == kind)
        .map(|c| c.id)
        .min()
}

pub(super) fn read_rect_spec(store: &SceneStore, entity_id: EntityId) -> RectSpec {
    let Some(cid) = first_enabled_component(store, entity_id, ComponentKind::RectTransform) else {
        return RectSpec::default();
    };
    let anchors = match store.component_property(cid, edit_field_id::UI_RECT_ANCHORS) {
        Some(PropValue::F32x4(a))
            if a.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                && a[0] <= a[2]
                && a[1] <= a[3] =>
        {
            *a
        }
        _ => UI_RECT_DEFAULT_ANCHORS,
    };
    let offsets = match store.component_property(cid, edit_field_id::UI_RECT_OFFSETS) {
        Some(PropValue::F32x4(o)) if o.iter().all(|v| v.is_finite()) => *o,
        _ => UI_RECT_DEFAULT_OFFSETS,
    };
    RectSpec { anchors, offsets }
}

fn read_stack_layout_spec(
    store: &SceneStore,
    cid: ComponentId,
    direction: LayoutDirection,
    spacing_field: u32,
    padding_field: u32,
    align_field: u32,
) -> LayoutContainerSpec {
    let spacing = match store.component_property(cid, spacing_field) {
        Some(PropValue::F32(s)) if s.is_finite() && (0.0..=512.0).contains(s) => *s,
        _ => UI_LAYOUT_DEFAULT_SPACING,
    };
    let padding = match store.component_property(cid, padding_field) {
        Some(PropValue::F32x4(p))
            if p.iter().all(|v| v.is_finite() && (0.0..=512.0).contains(v)) =>
        {
            *p
        }
        _ => UI_LAYOUT_DEFAULT_PADDING,
    };
    let align = match store.component_property(cid, align_field) {
        Some(PropValue::U32(0)) => LayoutAlign::Start,
        Some(PropValue::U32(1)) => LayoutAlign::Center,
        Some(PropValue::U32(2)) => LayoutAlign::End,
        _ => LayoutAlign::Stretch,
    };
    LayoutContainerSpec {
        direction,
        spacing,
        padding,
        align,
    }
}

pub(super) fn read_layout_spec(
    store: &SceneStore,
    entity_id: EntityId,
) -> Option<LayoutContainerSpec> {
    if let Some(cid) = first_enabled_component(store, entity_id, ComponentKind::VerticalLayout) {
        return Some(read_stack_layout_spec(
            store,
            cid,
            LayoutDirection::Vertical,
            edit_field_id::VERTICAL_LAYOUT_SPACING,
            edit_field_id::VERTICAL_LAYOUT_PADDING,
            edit_field_id::VERTICAL_LAYOUT_ALIGN,
        ));
    }
    if let Some(cid) = first_enabled_component(store, entity_id, ComponentKind::HorizontalLayout) {
        return Some(read_stack_layout_spec(
            store,
            cid,
            LayoutDirection::Horizontal,
            edit_field_id::HORIZONTAL_LAYOUT_SPACING,
            edit_field_id::HORIZONTAL_LAYOUT_PADDING,
            edit_field_id::HORIZONTAL_LAYOUT_ALIGN,
        ));
    }
    None
}

#[inline]
fn read_elem_size(store: &SceneStore, cid: ComponentId, field_id: u32) -> f32 {
    match store.component_property(cid, field_id) {
        Some(PropValue::F32(v))
            if v.is_finite() && (LAYOUT_ELEMENT_UNSET..=LAYOUT_ELEMENT_MAX_SIZE_PX).contains(v) =>
        {
            *v
        }
        _ => LAYOUT_ELEMENT_UNSET,
    }
}

#[inline]
fn read_elem_flex(store: &SceneStore, cid: ComponentId, field_id: u32) -> f32 {
    match store.component_property(cid, field_id) {
        Some(PropValue::F32(v))
            if v.is_finite() && (LAYOUT_ELEMENT_UNSET..=LAYOUT_ELEMENT_MAX_FLEX).contains(v) =>
        {
            *v
        }
        _ => LAYOUT_ELEMENT_UNSET,
    }
}

pub(super) fn read_layout_element_spec(
    store: &SceneStore,
    entity_id: EntityId,
) -> Option<LayoutElementSpec> {
    let cid = first_enabled_component(store, entity_id, ComponentKind::LayoutElement)?;
    let ignore_layout = matches!(
        store.component_property(cid, edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT),
        Some(PropValue::Bool(true))
    );
    Some(LayoutElementSpec {
        min_w: read_elem_size(store, cid, edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH),
        min_h: read_elem_size(store, cid, edit_field_id::LAYOUT_ELEMENT_MIN_HEIGHT),
        pref_w: read_elem_size(store, cid, edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH),
        pref_h: read_elem_size(store, cid, edit_field_id::LAYOUT_ELEMENT_PREFERRED_HEIGHT),
        flex_w: read_elem_flex(store, cid, edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH),
        flex_h: read_elem_flex(store, cid, edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_HEIGHT),
        ignore_layout,
    })
}

pub(super) fn read_mask_spec(store: &SceneStore, entity_id: EntityId) -> Option<MaskSpec> {
    let cid = first_enabled_component(store, entity_id, ComponentKind::Mask)?;
    let show_mask_graphic = !matches!(
        store.component_property(cid, edit_field_id::MASK_SHOW_MASK_GRAPHIC),
        Some(PropValue::Bool(false))
    );
    Some(MaskSpec { show_mask_graphic })
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollRectSpec {
    pub horizontal: bool,
    pub vertical: bool,
    pub content_w: f32,
    pub content_h: f32,
    pub sensitivity: f32,
}

pub(crate) fn read_scroll_rect_spec_by_cid(store: &SceneStore, cid: ComponentId) -> ScrollRectSpec {
    let horizontal = matches!(
        store.component_property(cid, edit_field_id::SCROLL_RECT_HORIZONTAL),
        Some(PropValue::Bool(true))
    );
    let vertical = !matches!(
        store.component_property(cid, edit_field_id::SCROLL_RECT_VERTICAL),
        Some(PropValue::Bool(false))
    );
    let content_w = match store.component_property(cid, edit_field_id::SCROLL_RECT_CONTENT_WIDTH) {
        Some(PropValue::F32(v))
            if v.is_finite() && (0.0..=SCROLL_RECT_MAX_CONTENT_PX).contains(v) =>
        {
            *v
        }
        _ => 0.0,
    };
    let content_h = match store.component_property(cid, edit_field_id::SCROLL_RECT_CONTENT_HEIGHT) {
        Some(PropValue::F32(v))
            if v.is_finite() && (0.0..=SCROLL_RECT_MAX_CONTENT_PX).contains(v) =>
        {
            *v
        }
        _ => 0.0,
    };
    let sensitivity = match store.component_property(cid, edit_field_id::SCROLL_RECT_SENSITIVITY) {
        Some(PropValue::F32(v))
            if v.is_finite()
                && (SCROLL_RECT_MIN_SENSITIVITY..=SCROLL_RECT_MAX_SENSITIVITY).contains(v) =>
        {
            *v
        }
        _ => SCROLL_RECT_DEFAULT_SENSITIVITY,
    };
    ScrollRectSpec {
        horizontal,
        vertical,
        content_w,
        content_h,
        sensitivity,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SliderSpec {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub whole_numbers: bool,
    pub direction: SliderDirection,
}

pub(crate) fn read_slider_spec_by_cid(store: &SceneStore, cid: ComponentId) -> SliderSpec {
    let read_scalar = |fid: u32, default: f32| match store.component_property(cid, fid) {
        Some(PropValue::F32(v))
            if v.is_finite() && (SLIDER_SCALAR_MIN..=SLIDER_SCALAR_MAX).contains(v) =>
        {
            *v
        }
        _ => default,
    };
    let raw_min = read_scalar(edit_field_id::SLIDER_MIN, 0.0);
    let raw_max = read_scalar(edit_field_id::SLIDER_MAX, 1.0);
    let (min, max) = if raw_min <= raw_max {
        (raw_min, raw_max)
    } else {
        (raw_max, raw_min)
    };
    let whole_numbers = matches!(
        store.component_property(cid, edit_field_id::SLIDER_WHOLE_NUMBERS),
        Some(PropValue::Bool(true))
    );
    let raw_val = read_scalar(edit_field_id::SLIDER_VALUE, 0.0).clamp(min, max);
    let value = if whole_numbers {
        raw_val.round().clamp(min, max)
    } else {
        raw_val
    };
    let direction = match store.component_property(cid, edit_field_id::SLIDER_DIRECTION) {
        Some(PropValue::U32(1)) => SliderDirection::Vertical,
        _ => SliderDirection::Horizontal,
    };
    SliderSpec {
        value,
        min,
        max,
        whole_numbers,
        direction,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct InteractionBlockSpec {
    pub blocks_rays: bool,
    pub cursor_kind: LaserCursorKind,
}

pub(crate) fn read_interaction_block_spec_by_cid(
    store: &SceneStore,
    cid: ComponentId,
) -> InteractionBlockSpec {
    let blocks_rays = !matches!(
        store.component_property(cid, edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS),
        Some(PropValue::Bool(false))
    );
    let cursor_kind =
        match store.component_property(cid, edit_field_id::INTERACTION_BLOCK_CURSOR_KIND) {
            Some(PropValue::U32(1)) => LaserCursorKind::Interaction,
            Some(PropValue::U32(2)) => LaserCursorKind::Slider,
            _ => LaserCursorKind::Default,
        };
    InteractionBlockSpec {
        blocks_rays,
        cursor_kind,
    }
}
