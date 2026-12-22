//! Auth-server HTTP session shell (x0018 / x0021).
//!
//! Guarantees: login / register / logout / refresh against existing `/api/v1/auth/*`;
//! refresh deadlines at ~80% of `expires_in` for access and Room Token;
//! 422 bodies surface `errors.detail` / `errors.fields` as human-readable copy (#527).
//! Non-guarantees: in-app email verify token entry, OAuth, OpenXR keyboard.
//! Remember-me refresh body lives in OS vault (`refresh_vault` / x00cf); prefs keep key id.

mod affiliation;
mod client;
mod session;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub use affiliation::{
    canonical_handle_key, classify_handle_domain, format_handle, parse_me_affiliation,
    truncate_handle_prefer_domain, AffiliatedMember, MemberId,
};
pub use affiliation::{
    resolve_affiliation_outcome, AffiliationBadge, AffiliationState, MeAffiliation,
    OperatorIdentity,
};
pub(crate) use client::is_http_status;
pub use client::{
    accept_tos, fetch_me, fetch_tos_info, login, logout, refresh, register, try_silent_session,
    AuthHttpError, TosAccept,
};
pub use session::{AuthGate, AuthSession};

#[cfg(test)]
pub(crate) use client::format_auth_http_error;
#[cfg(test)]
pub use client::parse_auth_http_error;
#[cfg(test)]
pub use session::{refresh_deadline, AuthUser};
