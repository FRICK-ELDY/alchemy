//! world → Gateway kick / deny revoke request (x015c / D18).
//!
//! # Guarantees
//! - Body shape `{ "room_id", "sub", "reason" }` is the S2S contract world posts.
//! - [`AuthGateway::revoke`] uses `(sub, room_id)` SessionTable as the sole close set.
//!
//! # Non-guarantees
//! - Live HTTP listener / `wtransport` bind (callers wire `apply` when a server exists).
//! - Durable retry / outbox when Gateway is down (world best-effort notify).

use serde::Deserialize;

use crate::auth::{AuthGateway, AuthOutcome};
use crate::session::ConnectionId;
use crate::AllocateClient;
use crate::TicketVerifier;

/// Internal revoke payload (world `GatewayNotify` → Gateway).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RevokeRequest {
    pub room_id: String,
    pub sub: String,
    /// Audit / metrics label (`kick`, `denied`, …). Does not change close code.
    #[serde(default = "default_reason")]
    pub reason: String,
}

fn default_reason() -> String {
    "kick".to_string()
}

impl RevokeRequest {
    pub fn parse_json(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|e| e.to_string())
    }
}

/// Apply a parsed revoke against the auth session map.
///
/// Returns closed connections; caller drops RoomBus / mTLS for each id.
/// Reason metrics are recorded only when at least one session was closed.
pub fn apply_revoke<V: TicketVerifier, A: AllocateClient>(
    gateway: &mut AuthGateway<V, A>,
    req: &RevokeRequest,
) -> Vec<(ConnectionId, AuthOutcome)> {
    let closed = gateway.revoke(&req.room_id, &req.sub);
    if !closed.is_empty() {
        gateway.metrics.incr(reason_metric(req.reason.as_str()));
    }
    closed
}

fn reason_metric(reason: &str) -> &'static str {
    match reason {
        "kick" => "revoke_reason:kick",
        "denied" => "revoke_reason:denied",
        _ => "revoke_reason:other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_revoke_json_defaults_reason() {
        let req = RevokeRequest::parse_json(br#"{"room_id":"demo-room","sub":"user-1"}"#).unwrap();
        assert_eq!(req.room_id, "demo-room");
        assert_eq!(req.sub, "user-1");
        assert_eq!(req.reason, "kick");
    }
}
