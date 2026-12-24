//! Fail-closed component spec readers for Phase B UIX components
//! (`GridLayout`, `ContentSizeFitter`, `ModalOverlay`, `TextField` · s-1119).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    ContentFitMode, GRID_LAYOUT_DEFAULT_CELL_SIZE, GRID_LAYOUT_DEFAULT_PADDING,
    GRID_LAYOUT_MAX_CELL_PX, GRID_LAYOUT_MAX_COLUMNS, GRID_LAYOUT_MAX_SPACING_PX,
    MODAL_OVERLAY_DEFAULT_DIM_COLOR, MODAL_OVERLAY_DEFAULT_Z_ORDER, MODAL_OVERLAY_MAX_Z_ORDER,
    TEXT_FIELD_DEFAULT_CARET_COLOR, TEXT_FIELD_DEFAULT_FONT_SIZE, TEXT_FIELD_DEFAULT_MAX_CHARS,
    TEXT_FIELD_DEFAULT_SELECTION_COLOR, TEXT_FIELD_DEFAULT_TEXT_COLOR,
    TEXT_FIELD_MAX_CHARS_CEILING, TEXT_FIELD_MIN_CHARS,
};
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};

use super::soa::{LayoutAlign, SliderDirection, UiRectPx};
use super::spec::first_enabled_component;

#[derive(Clone, Copy, Debug)]
pub(crate) struct GridLayoutSpec {
    pub cell_w: f32,
    pub cell_h: f32,
    pub spacing_x: f32,
    pub spacing_y: f32,
    pub padding: [f32; 4],
    pub columns: u32,
    pub align: LayoutAlign,
}

pub(super) fn read_grid_layout_spec(
    store: &SceneStore,
    entity_id: EntityId,
) -> Option<GridLayoutSpec> {
    let cid = first_enabled_component(store, entity_id, ComponentKind::GridLayout)?;
    let cell = match store.component_property(cid, edit_field_id::GRID_LAYOUT_CELL_SIZE) {
        Some(PropValue::F32x4(c))
            if c[0].is_finite()
                && c[1].is_finite()
                && c[2].is_finite()
                && c[3].is_finite()
                && (1.0..=GRID_LAYOUT_MAX_CELL_PX).contains(&c[0])
                && (1.0..=GRID_LAYOUT_MAX_CELL_PX).contains(&c[1])
                && (0.0..=GRID_LAYOUT_MAX_SPACING_PX).contains(&c[2])
                && (0.0..=GRID_LAYOUT_MAX_SPACING_PX).contains(&c[3]) =>
        {
            *c
        }
        _ => GRID_LAYOUT_DEFAULT_CELL_SIZE,
    };
    let padding = match store.component_property(cid, edit_field_id::GRID_LAYOUT_PADDING) {
        Some(PropValue::F32x4(p))
            if p.iter()
                .all(|x| x.is_finite() && (0.0..=GRID_LAYOUT_MAX_SPACING_PX).contains(x)) =>
        {
            *p
        }
        _ => GRID_LAYOUT_DEFAULT_PADDING,
    };
    let columns = match store.component_property(cid, edit_field_id::GRID_LAYOUT_COLUMNS) {
        Some(PropValue::U32(c)) if *c <= GRID_LAYOUT_MAX_COLUMNS => *c,
        _ => 0,
    };
    let align = match store.component_property(cid, edit_field_id::GRID_LAYOUT_ALIGN) {
        Some(PropValue::U32(1)) => LayoutAlign::Center,
        Some(PropValue::U32(2)) => LayoutAlign::End,
        Some(PropValue::U32(3)) => LayoutAlign::Stretch,
        _ => LayoutAlign::Start,
    };
    Some(GridLayoutSpec {
        cell_w: cell[0],
        cell_h: cell[1],
        spacing_x: cell[2],
        spacing_y: cell[3],
        padding,
        columns,
        align,
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ContentSizeFitterSpec {
    pub horizontal: ContentFitMode,
    pub vertical: ContentFitMode,
}

pub(super) fn read_content_size_fitter_spec(
    store: &SceneStore,
    entity_id: EntityId,
) -> Option<ContentSizeFitterSpec> {
    let cid = first_enabled_component(store, entity_id, ComponentKind::ContentSizeFitter)?;
    let horizontal =
        match store.component_property(cid, edit_field_id::CONTENT_SIZE_FITTER_HORIZONTAL) {
            Some(PropValue::U32(v)) => ContentFitMode::from_u32(*v).unwrap_or_default(),
            _ => ContentFitMode::Unconstrained,
        };
    let vertical = match store.component_property(cid, edit_field_id::CONTENT_SIZE_FITTER_VERTICAL)
    {
        Some(PropValue::U32(v)) => ContentFitMode::from_u32(*v).unwrap_or_default(),
        _ => ContentFitMode::Unconstrained,
    };
    Some(ContentSizeFitterSpec {
        horizontal,
        vertical,
    })
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ModalOverlaySpec {
    pub active: bool,
    pub dim_color: [f32; 4],
    pub close_on_backdrop: bool,
    pub z_order: u32,
}

pub(crate) fn read_modal_overlay_spec_by_cid(
    store: &SceneStore,
    cid: ComponentId,
) -> ModalOverlaySpec {
    let active = !matches!(
        store.component_property(cid, edit_field_id::MODAL_OVERLAY_ACTIVE),
        Some(PropValue::Bool(false))
    );
    let dim_color = match store.component_property(cid, edit_field_id::MODAL_OVERLAY_DIM_COLOR) {
        Some(PropValue::F32x4(c)) if c.iter().all(|v| v.is_finite()) => *c,
        _ => MODAL_OVERLAY_DEFAULT_DIM_COLOR,
    };
    let close_on_backdrop = matches!(
        store.component_property(cid, edit_field_id::MODAL_OVERLAY_CLOSE_ON_BACKDROP),
        Some(PropValue::Bool(true))
    );
    let z_order = match store.component_property(cid, edit_field_id::MODAL_OVERLAY_Z_ORDER) {
        Some(PropValue::U32(z)) if *z <= MODAL_OVERLAY_MAX_Z_ORDER => *z,
        _ => MODAL_OVERLAY_DEFAULT_Z_ORDER,
    };
    ModalOverlaySpec {
        active,
        dim_color,
        close_on_backdrop,
        z_order,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TextFieldSpec {
    pub text: String,
    pub placeholder: String,
    pub max_chars: u32,
    pub is_password: bool,
    pub read_only: bool,
    pub text_color: [f32; 4],
    pub caret_color: [f32; 4],
    pub selection_color: [f32; 4],
    pub font_size: f32,
}

pub(crate) fn read_text_field_spec_by_cid(store: &SceneStore, cid: ComponentId) -> TextFieldSpec {
    let text = match store.component_property(cid, edit_field_id::TEXT_FIELD_TEXT) {
        Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("").to_string(),
        _ => String::new(),
    };
    let placeholder = match store.component_property(cid, edit_field_id::TEXT_FIELD_PLACEHOLDER) {
        Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("").to_string(),
        _ => String::new(),
    };
    let max_chars = match store.component_property(cid, edit_field_id::TEXT_FIELD_MAX_CHARS) {
        Some(PropValue::U32(n))
            if (TEXT_FIELD_MIN_CHARS..=TEXT_FIELD_MAX_CHARS_CEILING).contains(n) =>
        {
            *n
        }
        _ => TEXT_FIELD_DEFAULT_MAX_CHARS,
    };
    let is_password = matches!(
        store.component_property(cid, edit_field_id::TEXT_FIELD_IS_PASSWORD),
        Some(PropValue::Bool(true))
    );
    let read_only = matches!(
        store.component_property(cid, edit_field_id::TEXT_FIELD_READ_ONLY),
        Some(PropValue::Bool(true))
    );
    let read_col = |fid: u32, def: [f32; 4]| match store.component_property(cid, fid) {
        Some(PropValue::F32x4(c)) if c.iter().all(|v| v.is_finite()) => *c,
        _ => def,
    };
    let font_size = match store.component_property(cid, edit_field_id::TEXT_FIELD_FONT_SIZE) {
        Some(PropValue::F32(s)) if s.is_finite() && (8.0..=160.0).contains(s) => *s,
        _ => TEXT_FIELD_DEFAULT_FONT_SIZE,
    };
    TextFieldSpec {
        text,
        placeholder,
        max_chars,
        is_password,
        read_only,
        text_color: read_col(
            edit_field_id::TEXT_FIELD_TEXT_COLOR,
            TEXT_FIELD_DEFAULT_TEXT_COLOR,
        ),
        caret_color: read_col(
            edit_field_id::TEXT_FIELD_CARET_COLOR,
            TEXT_FIELD_DEFAULT_CARET_COLOR,
        ),
        selection_color: read_col(
            edit_field_id::TEXT_FIELD_SELECTION_COLOR,
            TEXT_FIELD_DEFAULT_SELECTION_COLOR,
        ),
        font_size,
    }
}

/// Map a canvas-space UV point onto a `Slider` value in `[min, max]`.
pub fn compute_slider_value(
    rect: UiRectPx,
    direction: SliderDirection,
    min: f32,
    max: f32,
    whole_numbers: bool,
    uv: [f32; 2],
) -> f32 {
    if !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    if !uv[0].is_finite() || !uv[1].is_finite() {
        return lo;
    }
    let norm = match direction {
        SliderDirection::Horizontal if rect.w > 1e-4 => ((uv[0] - rect.x) / rect.w).clamp(0.0, 1.0),
        SliderDirection::Vertical if rect.h > 1e-4 => {
            (1.0 - (uv[1] - rect.y) / rect.h).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };
    let raw = lo + (hi - lo) * norm;
    if whole_numbers {
        raw.round().clamp(lo, hi)
    } else {
        raw.clamp(lo, hi)
    }
}
