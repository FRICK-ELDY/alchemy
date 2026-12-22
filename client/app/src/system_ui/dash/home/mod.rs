//! Home / Exit page body paint (x00fc / x011a).
//!
//! Guarantees: [`build_home_view`] / [`build_exit_view`] reachability for page overlay;
//! Home left pane hosts profile + login/logout/register entry (friends stub).
//! Non-guarantees: create-panel art swap; friends list / storage meter.

mod account;
mod affiliation;
mod create;
mod exit;

pub(super) use self::account::{build_home_left_pane, home_split_rects};
pub(crate) use self::account::{build_home_view, HOME_PANE_PAD};
pub(crate) use self::exit::build_exit_view;
