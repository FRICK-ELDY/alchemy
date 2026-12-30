//! Auth session -> host Room Token -> HostAttestation chain (x0025 / x0039 / x003a) + env gates.
//!
//! Guarantees: release builds fail closed without explicit credentials (x001e) and ignore the
//! `ALCHEMY_ROOM_TOKEN` bypass (x0025); invalid `ROOM_VISIBILITY` errors instead of widening ACL.
//! Non-guarantees: sealed Manifest / worker thread (see `credential_worker`).
//!
//! ## Submodules
//!
//! - `auth_session`: auth-server login/refresh, env/broker credential resolution, and typed 401 detection
//! - `host_token`: room creation, host Room Token issuance/refresh, `HostTokenBundle`, and `SharedHostHttpAuth`
//! - `attestation`: `POST …/host_keys` HostAttestation registration
//! - `chain`: `HostCredentialChain` bootstrap/refresh orchestration and `plan_credential_refresh`

mod attestation;
mod auth_session;
mod chain;
mod host_token;

#[cfg(test)]
mod tests;

pub use attestation::fetch_host_attestation;
pub use auth_session::{
    body_is_invalid_auth_token, default_auth_url, fetch_auth_session,
    fetch_auth_session_with_pipe_broker, is_invalid_auth_token_error, refresh_auth_session,
    AuthCredentialSource, AuthRejectedError, HostAuthSession,
};
pub use chain::{
    plan_credential_refresh, CredentialRefreshPlan, CredentialSoftDeadlines, HostCredentialChain,
};
pub use host_token::{
    fetch_host_token, is_tos_reconsent_error, HostHttpAuthSnapshot, HostTokenBundle,
    SharedHostHttpAuth, WorldMtls,
};
