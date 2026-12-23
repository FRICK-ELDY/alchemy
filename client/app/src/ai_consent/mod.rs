//! Optional-Profile AI selection consent, minimal observation snapshot, and local Mock transport (s-998).
//!
//! # Guarantees
//! - Compiled **only** when the `ai-experimental` Cargo feature is explicitly enabled
//!   (standard builds omit all AI UI, process spawning, and wire framing).
//! - Even with `ai-experimental` enabled, starts disabled (`UserAiConsent::NotGranted`),
//!   performs zero process spawns and zero sends during boot, in the Gateway Garden,
//!   while out of room, or before explicit user consent.
//! - Enforces fail-closed 3-party permission (operator + world owner + user),
//!   self-only private test room exclusivity, and self-created test box provenance.
//!   Never uses participant count, object name, or model instructions as authorization.
//! - Generates both the pre-send confirmation preview and the wire JSON payload from
//!   the **same** frozen [`PendingConfirmationSnapshot`], containing only allowed enum
//!   fields (`question_id`, `shape`, `collider`, `rigid_body`) and an opaque `request_id`.
//! - Invalidates pending confirmations on target change and discards late responses across
//!   selection A -> B -> A, target mutation, consent revoke + re-grant, room leave + re-enter,
//!   operator switch, and member switch.
//! - Disabling / revoking consent stops future sends, requests cancellation of in-flight
//!   requests, and reaps the local child process off the UI thread without blocking normal
//!   client operations.
//!
//! # Non-guarantees
//! - Multi-user consent aggregation in shared rooms, free-form text prompts, voice input,
//!   real-model inference quality, or world editing proposals.
//! - Undoing transmission of information that was already sent prior to revocation.

mod box_row;
mod box_row_flow;
mod controller;
mod explain;
mod observe;
mod policy;
mod process;
mod response;
mod summary;
#[cfg(test)]
mod tests;
mod wire;

pub use box_row::BoxRowProposalId;
pub use controller::AiConsentController;
pub use observe::{subject_scope_has_imported_asset, QuestionId};
pub use policy::{
    OperatorAiPermission, OwnerAiPermission, RoomExclusivity, SubjectProvenance,
    TrustedSessionContext,
};
pub use summary::AiUiSummary;
