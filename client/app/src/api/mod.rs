//! Authentication, OS credential vault, and HTTP clients for auth / world / assets servers.
//!
//! Guarantees:
//! - [`auth`] handles `/api/v1/auth/*` login / register / logout / refresh and ToS accept calls.
//! - [`world`] and [`world_token`] handle world-server room CRUD / handover / visibility and
//!   guest/host Room Token HTTP calls.
//! - [`social`] queries auth-server friend subsets without returning partial batches on failure.
//! - [`assets_fetch`] downloads authenticated assets with BLAKE3 verification before GLB decode.
//! - [`jwt_sub`] extracts unverified `sub` / `jti` / `age_tier` claims (UI/logging only, never an
//!   auth gate).
//! - [`operator`] verifies Auth / World `GET /api/v1/operator` before sending saved
//!   credentials (s-966), rejecting redirects and separating mismatch / unconfirmed / failure.
//! - [`refresh_vault`] stores remember-me refresh secrets in the OS credential service.
//! - [`tos_gate`] holds pure UI-free ToS re-consent prompt state and world error matching.
//!
//! Non-guarantees:
//! - Zenoh real-time transport (lives in [`crate::bus`]).
//! - Local JSON preference files (lives in [`crate::prefs`]).

#![forbid(unsafe_code)]

pub mod assets_fetch;
pub mod auth;
pub mod equipped_avatar;
pub mod federation;
pub mod jwt_sub;
pub mod operator;
pub mod refresh_vault;
pub mod social;
pub mod tos_gate;
pub mod world;
pub mod world_token;
