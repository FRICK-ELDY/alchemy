//! World-space UIX-style component specifications (`UI` category).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Exports all Phase 1 World UI `ComponentSpec` tables (`UiCanvas`, `UiRect`, `UiLayout`,
//!   `UiImage`, `UiText`, `UiButton`).
//!
//! Non-guarantees:
//! - Runtime 2D layout solving or GPU packing (lives in `client/app/src/world_ui`).

mod button;
mod canvas;
mod image;
mod layout;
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
    UI_LAYOUT_COMPONENT_SPEC, UI_LAYOUT_DEFAULT_PADDING, UI_LAYOUT_DEFAULT_SPACING,
    UI_LAYOUT_FIELD_SPECS,
};
pub use rect::{
    UI_RECT_COMPONENT_SPEC, UI_RECT_DEFAULT_ANCHORS, UI_RECT_DEFAULT_OFFSETS, UI_RECT_FIELD_SPECS,
};
pub use text::{
    UI_TEXT_COMPONENT_SPEC, UI_TEXT_DEFAULT_COLOR, UI_TEXT_DEFAULT_SIZE, UI_TEXT_FIELD_SPECS,
};
