//! Party-initiated voice report flow (x0154): recent participants, the two-step confirmation,
//! the frozen attachment and the asynchronous, idempotent send. UI-free: [`ReportFlow`] is the
//! single source of truth, the Dash panels only paint [`ReportSnapshot`] and call its methods.
//!
//! Guarantees:
//! - **Nothing is sent without an explicit final confirmation.** The only network path is
//!   [`ReportFlow::begin_send`], reachable from the Confirm step (or a retry of a failed
//!   attempt); opening, picking, choosing a reason or reviewing never touches the network.
//! - **What the confirm screen shows is what is sent.** Entering Confirm *freezes* the attachment
//!   (one cut + encode) together with a request id; the send and every retry reuse those exact
//!   bytes and id, so a retry cannot create a second case (server: `(reporter, request_id)` +
//!   content fingerprint). Going Back discards the frozen bytes; a new Confirm mints a new id.
//! - The target's voice and the user's own voice are separate choices; own voice defaults to
//!   **off** and can be attached only together with the target's voice. A report without audio is
//!   always possible: recent participants are metadata only (bounded, in memory, per sign-in).
//! - A kept draft (explicit [`ReportFlow::keep_draft`], "keep for report and leave") is the only
//!   audio that outlives Leave, for at most the ring's draft TTL (5 min); it is released on send
//!   success, [`ReportFlow::discard_draft`], expiry and [`ReportFlow::reset`] (sign-out).
//! - Memory is bounded: `state::MAX_RECENT` participants, one session, one frozen body (≤ the
//!   server body limit is enforced by `report_api`).
//!
//! Non-guarantees: that the user actually heard or was near the target (the server checks session
//! overlap, not hearing), persistence across restarts, notification of the review result,
//! multiple concurrent reports, and wiping of copies the OS already made of the buffers.

mod flow;
mod send_snapshot;
mod state;
#[cfg(test)]
mod tests;

pub use send_snapshot::{clock, frames_secs, short};
pub use state::{
    ClipSource, FrozenView, Reason, RecentRow, ReportFlow, ReportSnapshot, ReportView, StepView,
    Target, PICK_ROWS,
};

#[cfg(test)]
pub use state::{Avail, Refused, ReportEntry, MAX_RECENT};
