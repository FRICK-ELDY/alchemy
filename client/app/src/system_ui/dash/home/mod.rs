//! Home / Exit page body paint (x00fc / x011a / s-978).
//!
//! Guarantees: [`build_home_view`] / [`build_exit_view`] reachability for page overlay;
//! signed-out auth uses a single-column responsive view without Guest/Friends placeholders,
//! while signed-in Home / MainHub keeps the profile left rail.
//! Non-guarantees: create-panel art swap; friends list / storage meter.

mod account;
mod affiliation;
mod auth;
mod auth_status;
mod create;
mod exit;

pub(super) use self::account::{
    build_home_left_pane, home_signed_in_scroll_metrics, home_split_rects,
};
pub(crate) use self::account::{build_home_view, HOME_PANE_PAD};
pub(super) use self::auth::{
    auth_focus_y_range, auth_scroll_content_height, auth_scroll_viewport_rect,
};
pub(super) use self::create::create_scroll_metrics;
pub(crate) use self::exit::build_exit_view;
