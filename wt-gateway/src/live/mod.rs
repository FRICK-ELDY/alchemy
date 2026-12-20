//! x015f: live `wtransport` accept loop wired to AuthGateway + NarrowJoinBridge.
//!
//! # Guarantees
//! - Origin from the WT session request is checked via [`AuthGateway::accept`](crate::AuthGateway::accept)
//!   (**missing Origin → [`WtCloseCode::OriginDenied`](alchemy_protocol::wt_control::WtCloseCode::OriginDenied)**).
//! - Offered `protocols` come from `wt-available-protocols` (comma-separated).
//!   **Empty / missing** (common for current Chrome WebTransport) → treat as
//!   offering [`WT_PROTOCOL_PIN`](alchemy_protocol::wt_control::WT_PROTOCOL_PIN) only.
//!   Present-but-no-pin → [`WtCloseCode::ProtocolMismatch`](alchemy_protocol::wt_control::WtCloseCode::ProtocolMismatch).
//! - Pre-auth Datagram / extra streams are fed to [`AuthGateway`](crate::AuthGateway) as discard events
//!   (same contract as the event harness: not processed, not buffered for later).
//! - After auth, [`NarrowJoinBridge`](crate::NarrowJoinBridge) runs on the caller-supplied [`RoomBus`](crate::RoomBus)
//!   via [`BusOpenCtx`] (allocate identity available for [`ZenohRoomBus`](crate::ZenohRoomBus)).
//! - [`KIND_JOIN_READY`](alchemy_protocol::space_transport::KIND_JOIN_READY) is the first Gateway control frame, sent after frame subscribe.
//! - Control frames can cross arbitrary WT read boundaries. Outbound frames use the
//!   connection's current Datagram size, with a unidirectional Stream fallback.
//! - On [`AuthOutcome::LeaseRenewed`](crate::AuthOutcome::LeaseRenewed) with a new identity, the caller factory opens a fresh
//!   bus and [`NarrowJoinBridge::replace_bus`](crate::NarrowJoinBridge::replace_bus) re-subscribes the frame key (x0161).
//! - Application close uses [`WtCloseCode`](alchemy_protocol::wt_control::WtCloseCode) as
//!   the WebTransport session error code when the FSM requests close.
//! - External kick / deny (x0162): [`ConnCancelRegistry`] + internal HTTP revoke signals
//!   cancel; [`drive_connection`] closes with [`WtCloseCode::SessionRevoked`](alchemy_protocol::wt_control::WtCloseCode::SessionRevoked) and drops the
//!   RoomBus on return (1 WT = 1 mTLS).
//!
//! # Non-guarantees
//! - Production JWKS / HTTP allocate (caller injects verifier + allocate).
//! - Browser cert-hash UX (documented in web-guest static README).
//! - Multi-connection SessionTable fairness under load.
//! - Sub-second global revoke reach / durable retry (world best-effort notify).

mod accept;
mod cancel;
mod driver;
mod transport;

#[cfg(test)]
mod tests;

pub use accept::{
    accept_if_allowed, memory_bus_factory, offered_protocols_from_headers, origin_from_session,
    zenoh_bus_factory, BusOpenCtx, ConnIdGen,
};
pub use cancel::{ConnCancel, ConnCancelGuard, ConnCancelRegistry};
pub use driver::drive_connection;
pub use transport::read_space_frame;
