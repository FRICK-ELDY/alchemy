//! Local client preferences, endpoint profiles, and wire visibility / rating enums.
//!
//! Guarantees:
//! - [`path`] resolves Alchemy preference file paths under `ALCHEMY_CLIENT_PREFS_DIR` / `APPDATA` /
//!   `HOME/.config/alchemy` without altering other applications' config roots.
//! - [`operator`] manages Official/Custom endpoint expansion, cleartext-remote detection, recent
//!   connection profiles, and onboarding prefs without serializing refresh secrets to JSON.
//! - [`laser`] persists [`crate::spatial_lens::InteractionLaserConfig`] with coalesced background
//!   writes and [`laser::flush_blocking`] on exit.
//! - [`access_level`] and [`content_rating`] define closed allowlists matching world wire values
//!   and UI-only fail-closed zoning predicates.
//!
//! Non-guarantees:
//! - Server-side enforcement (world AccessGate is the SSoT for visibility / content_rating / age).
//! - OS keychain storage for refresh secrets (lives in [`crate::api::refresh_vault`]).

#![forbid(unsafe_code)]

pub mod access_level;
pub mod content_rating;
pub mod laser;
pub mod operator;
pub mod path;
