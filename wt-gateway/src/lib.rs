//! Alchemy WebTransport Gateway — **auth skeleton** (x0156).
//!
//! # Guarantees
//! - After accept, default path is **1-RTT**: first client bidi control stream carries an
//!   auth-ticket frame ([`alchemy_protocol::wt_control`]); allocate is not invoked until
//!   ticket verify + T1 registration succeed.
//! - Ticket claims validated via [`alchemy_protocol::wt_ticket`] (shared vectors; no local
//!   copy). Signature path uses world JWKS (RS256) when a compact JWT is presented.
//! - Bounded T1 fail-closed: same `(sub, room_id)` ≤ 2; third connection gets
//!   [`WtCloseCode::SessionConflict`] without touching existing sessions.
//! - Pre-auth datagrams / non-control streams are **not processed** (discarded).
//! - Origin allowlist + auth deadline + frame size limits close the connection.
//! - Cookie-based WT auth is not implemented.
//!
//! # Non-guarantees
//! - Live `wtransport` / QUIC bind (this crate models accept/stream/datagram **events** so
//!   unit tests cover the auth contract without a browser).
//! - Zenoh put/sub / real allocate HTTP ([x0157](../.workspace/roadmap/slices/x0157-relay-wt-ticket-allocate.md) /
//!   [x0158](../.workspace/roadmap/slices/x0158-wt-gateway-zenoh-echo.md)).
//! - Client `navigator.locks` ([x015b](../.workspace/roadmap/slices/x015b-web-guest-session-bounds.md)).
//! - Production load testing; CONNECT `headers` Bearer shortcut (optional via protocols).

#![forbid(unsafe_code)]

mod allocate;
mod auth;
mod metrics;
mod origin;
mod session;
mod ticket;

pub use allocate::{AllocateClient, AllocateRequest, AllocateResponse, RecordingAllocate};
pub use auth::{AuthEvent, AuthGateway, AuthOutcome, GatewayConfig, PreAuthAction};
pub use metrics::AuthMetrics;
pub use origin::OriginAllowlist;
pub use session::{
    ConnectionId, SessionConflict, SessionKey, SessionTable, MAX_SESSIONS_PER_SUB_ROOM,
};
pub use ticket::{
    ClaimsTicketVerifier, JwtTicketVerifier, TicketVerifier, TicketVerifyError, VerifiedTicket,
};

pub use alchemy_protocol::wt_control::{
    allowed_prefix, decode_auth_ticket_frame, encode_auth_ticket_frame, negotiate_protocols,
    WtCloseCode, AUTH_DEADLINE_MS, KIND_AUTH_TICKET, MAX_TICKET_PAYLOAD_BYTES, WT_PROTOCOL_PIN,
};
