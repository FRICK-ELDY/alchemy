//! Declarative UiBuilder — pages write structure; core owns interaction paint.
//!
//! # Guarantees
//! - Same inputs (host state, [`crate::theme::Theme`], [`crate::resp::PanelSize`], `now_ms`)
//!   produce identical [`crate::paint::PaintList`] + [`crate::paint::HitList`] output
//!   (deterministic, zero I/O or OS clock).
//! - [`UiFrame::resolve_interactive_colors`] patches interactive control fills from
//!   [`crate::interaction::InteractionState`] without re-running `view`.
//!
//! # Non-guarantees
//! - Full flex/grid layout or GPU draw command encoding.

mod controls;
mod fields;
mod fluent;
mod frame;
mod layout;
mod list_row;
#[cfg(test)]
mod tests;

pub use fluent::{BarCall, StackCall, TextCall};
pub use frame::{FieldSize, UiBuilder, UiFrame};
