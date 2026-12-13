//! Alchemy WebTransport Gateway — auth skeleton (x0156) + Zenoh Echo bridge (x0158).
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
//! - After auth: allocate (recording or HTTP `POST /v1/wt/allocate`). When identity PEMs are
//!   present, [`bind_zenoh_echo`] opens **1 WT = 1 mTLS Session** to co-located zenohd.
//!   Echo uses [`alchemy_protocol::space_transport`] so control Stream and Datagram lanes stay
//!   distinct; prefix-foreign puts are denied.
//! - Host generation changes do **not** close the WT session (D14).
//!
//! # Non-guarantees
//! - Live `wtransport` / QUIC bind (this crate models accept/stream/datagram **events** so
//!   unit tests cover the auth/Echo contract without a browser).
//! - CDN edge deployment (D3d: Gateway **must** co-locate with zenohd; loopback).
//! - Client `navigator.locks` ([x015b](../.workspace/roadmap/slices/x015b-web-guest-session-bounds.md)).
//! - Production Intent/Frame semantics ([x015a](../.workspace/roadmap/slices/x015a-web-guest-minimal-join.md)).
//! - Lease renewal ([x015d](../.workspace/roadmap/slices/x015d-web-guest-lease-renewal.md)).

#![forbid(unsafe_code)]

mod allocate;
mod auth;
mod bind;
mod bridge;
mod csr;
mod http_allocate;
mod metrics;
mod origin;
mod room_bus;
mod session;
mod ticket;
mod zenoh_open;

pub use alchemy_protocol::space_transport::PathLimits;
pub use allocate::{
    AllocateClient, AllocateRequest, AllocateResponse, GuestIdentity, RecordingAllocate,
};
pub use auth::{AuthEvent, AuthGateway, AuthOutcome, GatewayConfig, PreAuthAction};
pub use bind::bind_zenoh_echo;
pub use bridge::{try_put_key, BridgeEvent, BridgeOutcome, BridgeReject, EchoBridge};
pub use http_allocate::{HttpAllocateError, HttpWtAllocate};
pub use metrics::AuthMetrics;
pub use origin::OriginAllowlist;
pub use room_bus::{BusError, InMemoryRoomBus, RoomBus, ZenohRoomBus};
pub use session::{
    ConnectionId, SessionConflict, SessionKey, SessionTable, MAX_SESSIONS_PER_SUB_ROOM,
};
pub use ticket::{
    ClaimsTicketVerifier, JwtTicketVerifier, TicketVerifier, TicketVerifyError, VerifiedTicket,
};
pub use zenoh_open::{open_client_mtls, ZenohOpenError};

pub use alchemy_protocol::space_transport::{
    assert_inbound_carriage, decode_space_frame, echo_control_key, echo_datagram_key,
    encode_space_frame, required_carriage, Carriage, CarriageError, KIND_AUDIO, KIND_CONTROL,
    KIND_ECHO_CONTROL, KIND_ECHO_DATAGRAM, KIND_EDIT, KIND_FRAME_DELTA,
};
pub use alchemy_protocol::wt_control::{
    allowed_prefix, decode_auth_ticket_frame, encode_auth_ticket_frame, negotiate_protocols,
    WtCloseCode, AUTH_DEADLINE_MS, KIND_AUTH_TICKET, MAX_TICKET_PAYLOAD_BYTES, WT_PROTOCOL_PIN,
};
