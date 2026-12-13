//! Platform-independent spatial transport abstraction (S21 / x0159).
//!
//! Native `client/app` implements this over Zenoh; Web clients implement it over a
//! WebTransport Gateway bridge without altering core state machines.
//!
//! # Interest / gap → snapshot (D13 · native x0024 / x00c6)
//! - Subscribe Moore / Interest cell keys as today on native.
//! - On Datagram seq gap or Interest enter, call [`SpaceTransport::query`] with
//!   [`crate::wt_space::snapshot_key`] (`{allowed_prefix}snapshot`) — same Room
//!   snapshot queryable; do not invent Gateway-only AoI or assets-hosted live snapshot.
//! - WT kind → Stream/Datagram carriage is **not** this trait; see [`crate::wt_space`]
//!   (protocol execution API).

use core::fmt;

/// Opaque handle returned by [`SpaceTransport::subscribe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubscriptionId(pub u64);

/// Transport-layer error independent of native/web backend types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Disconnected,
    InvalidKeyExpr,
    PayloadTooLarge,
    Timeout,
    Backend(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected => write!(f, "spatial transport disconnected"),
            Self::InvalidKeyExpr => write!(f, "invalid spatial key expression"),
            Self::PayloadTooLarge => write!(f, "spatial payload exceeds limit"),
            Self::Timeout => write!(f, "spatial transport query timed out"),
            Self::Backend(msg) => write!(f, "spatial transport backend error: {msg}"),
        }
    }
}

impl std::error::Error for TransportError {}

/// Abstract non-blocking Publish / Subscribe / Query interface for Alchemy spatial rooms.
///
/// Designed for both native (Zenoh background worker) and Web (`wasm32` WebTransport /
/// WebSocket main-thread event loop): callers drive inbound delivery via [`Self::poll_inbound`]
/// rather than blocking on network I/O.
pub trait SpaceTransport {
    fn publish(&self, key_expr: &str, payload: &[u8]) -> Result<(), TransportError>;
    fn subscribe(&self, key_expr: &str) -> Result<SubscriptionId, TransportError>;
    fn unsubscribe(&self, id: SubscriptionId) -> Result<(), TransportError>;
    fn poll_inbound(&self) -> Vec<(SubscriptionId, Vec<u8>)>;
    fn query(&self, key_expr: &str, payload: &[u8]) -> Result<Vec<Vec<u8>>, TransportError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoopTransport;

    impl SpaceTransport for NoopTransport {
        fn publish(&self, key_expr: &str, _payload: &[u8]) -> Result<(), TransportError> {
            if key_expr.is_empty() {
                return Err(TransportError::InvalidKeyExpr);
            }
            Ok(())
        }

        fn subscribe(&self, key_expr: &str) -> Result<SubscriptionId, TransportError> {
            if key_expr.is_empty() {
                return Err(TransportError::InvalidKeyExpr);
            }
            Ok(SubscriptionId(1))
        }

        fn unsubscribe(&self, _id: SubscriptionId) -> Result<(), TransportError> {
            Ok(())
        }

        fn poll_inbound(&self) -> Vec<(SubscriptionId, Vec<u8>)> {
            Vec::new()
        }

        fn query(&self, key_expr: &str, _payload: &[u8]) -> Result<Vec<Vec<u8>>, TransportError> {
            if key_expr.is_empty() {
                return Err(TransportError::InvalidKeyExpr);
            }
            Ok(Vec::new())
        }
    }

    #[test]
    fn space_transport_trait_is_object_safe_and_usable() {
        let t: &dyn SpaceTransport = &NoopTransport;
        assert!(t.publish("alchemy/v1/room/local/frame", b"ok").is_ok());
        assert_eq!(t.publish("", b""), Err(TransportError::InvalidKeyExpr));
        let sub = t.subscribe("alchemy/v1/room/local/**").unwrap();
        assert_eq!(sub, SubscriptionId(1));
        assert!(t.poll_inbound().is_empty());
        assert!(t.unsubscribe(sub).is_ok());
        assert_eq!(t.query("alchemy/v1/room/local/snapshot", b""), Ok(vec![]));
    }
}
