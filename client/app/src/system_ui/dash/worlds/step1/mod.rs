//! Onboarding Step1 connection picker: progressive disclosure, scrolling, and responsive layout (s-977).
//!
//! Guarantees:
//! - Presets, recent profiles, Direct connect, and Advanced 4-endpoint fields are progressively
//!   disclosed and scrollable without truncating history on short viewports.
//! - Development default host (`127.0.0.1`) is hidden until Direct connect is expanded; Delete and
//!   Connect controls remain spatially separated without overlapping hits.
//! - Post-hoc operator mismatch banner/reset (s-965) and remote cleartext confirmation stay visible.
//! - Unimplemented Federation stub is excluded from the primary Step1 picker path.
//!
//! Non-guarantees:
//! - Federation directory implementation; changing recent profile store cap or trust/cleartext rules;
//!   detailed connection status / retry UX (s-993).

mod layout;
mod sections;
mod view;

pub(crate) use self::layout::{
    step1_recent_slot_base, step1_scroll_content_height, step1_scroll_viewport_rect,
};
pub(crate) use self::view::build_step1_operator_view;
pub(in crate::system_ui::dash::worlds) use self::view::step1_widget_key;
