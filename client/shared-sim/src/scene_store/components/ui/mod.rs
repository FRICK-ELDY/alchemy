//! World-space UIX component specifications (`UI` category · s-866).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Exports all Wave 1 UIX `ComponentSpec` tables (`Canvas`, `RectTransform`, `VerticalLayout`,
//!   `HorizontalLayout`, `LayoutElement`, `Image`, `Text`, `Mask`, `Button`).
//!
//! Non-guarantees:
//! - Runtime 2D layout solving or GPU packing (lives in `client/app/src/world_ui`).

mod button;
mod canvas;
mod image;
mod layout;
mod layout_element;
mod mask;
mod rect;
mod text;

pub use button::{
    UI_BUTTON_COMPONENT_SPEC, UI_BUTTON_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_PRESS_COLOR,
    UI_BUTTON_FIELD_SPECS,
};
pub use canvas::{
    UI_CANVAS_COMPONENT_SPEC, UI_CANVAS_DEFAULT_BG_COLOR, UI_CANVAS_DEFAULT_HEIGHT_M,
    UI_CANVAS_DEFAULT_RES_X, UI_CANVAS_DEFAULT_RES_Y, UI_CANVAS_DEFAULT_WIDTH_M,
    UI_CANVAS_FIELD_SPECS,
};
pub use image::{
    UI_IMAGE_COMPONENT_SPEC, UI_IMAGE_DEFAULT_BORDER_COLOR, UI_IMAGE_DEFAULT_BORDER_WIDTH,
    UI_IMAGE_DEFAULT_COLOR, UI_IMAGE_DEFAULT_CORNER_RADIUS, UI_IMAGE_FIELD_SPECS,
};
pub use layout::{
    HORIZONTAL_LAYOUT_COMPONENT_SPEC, HORIZONTAL_LAYOUT_FIELD_SPECS, UI_LAYOUT_DEFAULT_PADDING,
    UI_LAYOUT_DEFAULT_SPACING, VERTICAL_LAYOUT_COMPONENT_SPEC, VERTICAL_LAYOUT_FIELD_SPECS,
};
pub use layout_element::{
    LAYOUT_ELEMENT_COMPONENT_SPEC, LAYOUT_ELEMENT_FIELD_SPECS, LAYOUT_ELEMENT_MAX_FLEX,
    LAYOUT_ELEMENT_MAX_SIZE_PX, LAYOUT_ELEMENT_UNSET,
};
pub use mask::{MASK_COMPONENT_SPEC, MASK_FIELD_SPECS};
pub use rect::{
    UI_RECT_COMPONENT_SPEC, UI_RECT_DEFAULT_ANCHORS, UI_RECT_DEFAULT_OFFSETS, UI_RECT_FIELD_SPECS,
};
pub use text::{
    UI_TEXT_COMPONENT_SPEC, UI_TEXT_DEFAULT_COLOR, UI_TEXT_DEFAULT_SIZE, UI_TEXT_FIELD_SPECS,
};
