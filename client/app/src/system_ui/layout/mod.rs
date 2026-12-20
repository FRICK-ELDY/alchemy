//! Retained layout primitives + hit testing for system_ui Canvas (UI runtime).
//!
//! Guarantees: axis-aligned rect hit test in canvas pixel space; shared by
//! Desktop pointer and XR surface (pixels only — no OpenXR types here).
//! Non-guarantees: flexbox, wrapping, WorldRoot, Facet rearrange.

#![allow(dead_code)]

mod cursor;
mod primitives;
mod widget_id;

#[allow(unused_imports)]
// public re-export matching pre-split layout surface (DrawCmd/LayoutTree used in tests)
pub use self::primitives::{Color, DrawCmd, LayoutTree, Rect};
pub use self::widget_id::WidgetId;

#[cfg(test)]
mod tests;
