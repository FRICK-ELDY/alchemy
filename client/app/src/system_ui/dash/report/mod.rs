//! Voice report dialog (x0154): picker → details → confirm → sending / failed / done.
//!
//! Paints [`crate::voice::report::ReportView`] (pulled from `ReportFlow`; the UI keeps no state of
//! its own). The only Send hit exists on the Confirm step and on a retryable failure, so an
//! unconfirmed report can never be submitted by a stray click. Everything stays inside the fixed
//! page body (clipped), including on the 960x540 Dash canvas.

mod compose;
mod submit;

pub(crate) use self::compose::{build_report_view, report_pick_index, report_reason_index};
pub(crate) use self::submit::report_scroll_metrics;

#[cfg(test)]
mod tests;
