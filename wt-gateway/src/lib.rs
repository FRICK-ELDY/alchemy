//! Alchemy WebTransport Gateway — auth (x0156) + Echo (x0158) + narrow join (x015a).
//!
//! # Guarantees
//! - After accept, default path is **1-RTT**: first client bidi control stream carries an
//!   auth-ticket frame ([`alchemy_protocol::wt_control`]); allocate is not invoked until
//!   ticket verify + T1 registration succeed.
//! - Ticket claims validated via [`alchemy_protocol::wt_ticket`] (shared vectors; no local
//!   copy). Signature path uses world JWKS (RS256) when a compact JWT is presented.
//! - Bounded T1 fail-closed: same `(sub, room_id)` ≤ 2; third connection gets
//!   [`WtCloseCode::SessionConflict`] without touching existing sessions (no oldest
//!   replacement). Authenticated [`AuthEvent::HeartbeatMiss`] frees that connection's
//!   T1 slot the same way as transport disconnect.
//! - Kick / deny ([`AuthGateway::revoke`], x015c / D18): `(sub, room_id)` SessionTable is
//!   the sole close set → [`WtCloseCode::SessionRevoked`]; caller drops that WT's RoomBus
//!   / mTLS. Other keys are untouched.
//! - Lease renew (x015d / D12): authenticated control Stream [`KIND_LEASE_RENEW`] with
//!   `session_sk` PoP; Gateway re-allocates (`lease_renew`) while `now < renewable_until`
//!   and returns [`AuthOutcome::LeaseRenewed`] so the caller can swap mTLS **without**
//!   closing WT. Access JWT lifetime is independent (not consulted).
//! - Pre-auth datagrams / non-control streams are **not processed** (discarded).
//! - Origin allowlist + auth deadline + frame size limits close the connection.
//! - Cookie-based WT auth is not implemented.
//! - After auth: allocate (recording or HTTP `POST /v1/wt/allocate`). When identity PEMs are
//!   present, [`bind_zenoh_echo`] opens **1 WT = 1 mTLS Session** to co-located zenohd.
//!   Echo uses [`alchemy_protocol::space_transport`] so control Stream and Datagram lanes stay
//!   distinct; prefix-foreign puts are denied.
//! - Narrow join ([`NarrowJoinBridge`]): `{prefix}input` put, `{prefix}frame` (or one cell)
//!   subscribe → [`KIND_FRAME_DELTA`], `{prefix}snapshot` query via control Stream.
//! - [`ZenohRoomBus`] push subscribe (x0161): `declare_subscriber` → bounded inbox →
//!   [`RoomBus::poll_inbound`]; lease renew with identity swaps bus and re-subscribes.
//! - Host generation changes do **not** close the WT session (D14).
//!
//! # Non-guarantees
//! - Live `wtransport` / QUIC bind without feature `live-wt` (default builds stay event/harness).
//! - CDN edge deployment (D3d: Gateway **must** co-locate with zenohd; loopback).
//! - Browser `navigator.locks` bindings (client [`alchemy-web-guest`] x015b owns UX).
//! - Full Moore Interest, voice, edit bus; Chrome CI / static shell login·`/tokens`.
//! - Demo bin default path still uses [`InMemoryRoomBus`] (x0160); production bin uses
//!   [`JwtTicketVerifier`] + [`HttpWtAllocate`] + [`zenoh_bus_factory`] (x0163).
//!
//! # Live revoke (x0162, feature `live-wt`)
//! - Loopback `POST /internal/v1/wt/revoke` + `x-alchemy-internal-token` →
//!   [`apply_revoke`] + [`ConnCancelRegistry`] → WT `session_revoked`.
//! - Non-guarantees: non-loopback bind, durable retry, CDN.

#![forbid(unsafe_code)]

mod allocate;
mod auth;
mod bind;
mod bridge;
mod csr;
mod http_allocate;
#[cfg(feature = "live-wt")]
mod internal_http;
mod join;
mod lease;
#[cfg(feature = "live-wt")]
mod live;
mod metrics;
mod origin;
mod revoke;
mod room_bus;
mod session;
mod sha256_hex;
mod ticket;
mod zenoh_open;

pub use alchemy_protocol::space_transport::PathLimits;
pub use allocate::{
    AllocateClient, AllocateRequest, AllocateResponse, GuestIdentity, RecordingAllocate,
};
pub use auth::{AuthEvent, AuthGateway, AuthOutcome, GatewayConfig, PreAuthAction};
pub use bind::{bind_zenoh_echo, open_zenoh_room_bus};
pub use bridge::{try_put_key, BridgeEvent, BridgeOutcome, BridgeReject, EchoBridge};
pub use http_allocate::{HttpAllocateError, HttpWtAllocate};
#[cfg(feature = "live-wt")]
pub use internal_http::{
    bind_revoke_listener, ensure_loopback_addr, revoke_listen_config_from_env,
    revoke_listen_config_from_parts, serve_revoke_listener, serve_revoke_listener_from,
    RevokeListenConfig,
};
pub use join::{try_query_key, NarrowJoinBridge};
pub use lease::LeaseOutcome;
#[cfg(feature = "live-wt")]
pub use live::{
    accept_if_allowed, drive_connection, memory_bus_factory, offered_protocols_from_headers,
    origin_from_session, read_space_frame, zenoh_bus_factory, BusOpenCtx, ConnCancel,
    ConnCancelGuard, ConnCancelRegistry, ConnIdGen,
};
pub use metrics::AuthMetrics;
pub use origin::OriginAllowlist;
pub use revoke::{apply_revoke, RevokeRequest};
pub use room_bus::{
    BusError, InMemoryRoomBus, RoomBus, SubscriptionId, ZenohRoomBus, ZENOH_INBOX_CAP,
};
pub use session::{
    ConnectionId, SessionConflict, SessionKey, SessionTable, MAX_SESSIONS_PER_SUB_ROOM,
};
/// SHA-256 hex of `session_pub` (world `spk_hash` binding; OpenSSL CLI).
pub use sha256_hex::sha256_hex as spk_hash_hex;
/// Base64url without padding (WT cert hashes).
pub use sha256_hex::{base64url_decode_nopad, base64url_nopad};
pub use ticket::{
    ClaimsTicketVerifier, JwtTicketVerifier, TicketVerifier, TicketVerifyError, VerifiedTicket,
};
pub use zenoh_open::{open_client_mtls, ZenohOpenError};

pub use alchemy_protocol::space_transport::{
    assert_inbound_carriage, decode_space_frame, echo_control_key, echo_datagram_key,
    encode_space_frame, frame_bus_key, input_bus_key, manifest_bus_key, required_carriage,
    snapshot_bus_key, Carriage, CarriageError, KIND_AUDIO, KIND_CONTROL, KIND_ECHO_CONTROL,
    KIND_ECHO_DATAGRAM, KIND_EDIT, KIND_FRAME_DELTA, KIND_INPUT, KIND_INPUT_BIND, KIND_JOIN_READY,
    KIND_LEASE_RENEW, KIND_LEASE_RENEW_ACK, KIND_MANIFEST_QUERY, KIND_SNAPSHOT_QUERY,
};
pub use alchemy_protocol::wt_control::{
    allowed_prefix, decode_auth_ticket_frame, encode_auth_ticket_frame, negotiate_protocols,
    WtCloseCode, AUTH_DEADLINE_MS, KIND_AUTH_TICKET, MAX_TICKET_PAYLOAD_BYTES, WT_PROTOCOL_PIN,
};
