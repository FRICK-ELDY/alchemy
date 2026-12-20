//! 1-RTT auth connection state machine (design D4b / D6 / D8).
//!
//! # Guarantees
//! - Origin allowlist and `protocols` negotiation gate every accepted connection before
//!   allocating state.
//! - Pre-auth datagrams, uni streams, and extra bidi streams are discarded without buffering.
//! - Authenticated sessions are registered in [`crate::session::SessionTable`] and revoked
//!   atomically per `(sub, room_id)`.
//!
//! # Non-guarantees
//! - Live QUIC / WebTransport socket I/O (handled by [`crate::live`]).
//! - Cryptographic JWT verification policy or allocate transport (injected via traits).

mod handshake;
mod state;

pub use state::{AuthEvent, AuthGateway, AuthOutcome, GatewayConfig, PreAuthAction};
