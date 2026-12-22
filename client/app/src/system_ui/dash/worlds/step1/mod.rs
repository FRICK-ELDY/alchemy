//! Onboarding Step1 connection picker: progressive disclosure, scrolling, responsive layout (s-977),
//! and separated connection-status / operator-verification / retry UX (s-993).
//!
//! Guarantees:
//! - Presets, recent profiles, Direct connect, and Advanced 4-endpoint fields are progressively
//!   disclosed and scrollable without truncating history on short viewports.
//! - Development default host (`127.0.0.1`) is hidden until Direct connect is expanded; Delete and
//!   Connect controls remain spatially separated without overlapping hits.
//! - Post-hoc operator mismatch banner/reset (s-965) and remote cleartext confirmation stay visible.
//! - Selected target connection status (checking / unreachable / retrying) and s-966 operator
//!   verification results (verified / mismatch / unconfirmed / failure) are displayed separately
//!   with explicit Retry (`WidgetId::ConnectionStatusRetry`) and `list_row_ex` chips (s-993).
//! - Unimplemented Federation stub is excluded from the primary Step1 picker path.
//!
//! Non-guarantees:
//! - Federation directory implementation; changing recent profile store cap or trust/cleartext rules;
//!   automatic background polling across non-selected recent profiles or online/friend counts.

mod layout;
mod sections;
mod status;
mod view;

pub(crate) use self::layout::{
    step1_recent_slot_base, step1_scroll_content_height, step1_scroll_viewport_rect,
};
pub(crate) use self::view::build_step1_operator_view;
pub(in crate::system_ui::dash::worlds) use self::view::step1_widget_key;
