//! Allocate gate: **must not** run before ticket verify + T1 accept (x0156).
//!
//! Production HTTP: Gateway → relay-agent `POST /v1/wt/allocate` (CSR + WT ticket;
//! [x0157](../../.workspace/roadmap/slices/x0157-relay-wt-ticket-allocate.md) /
//! [x0158](../../.workspace/roadmap/slices/x0158-wt-gateway-zenoh-echo.md)).

use std::path::PathBuf;

use crate::ticket::VerifiedTicket;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocateRequest {
    pub sub: String,
    pub room_id: String,
    pub wire_cap: String,
    pub allowed_prefix: String,
    /// Compact JWT (when available) for agent re-verify; may be empty for claim-map tests.
    pub ticket_jwt: String,
    /// x015d: re-allocate under the same ticket within `renewable_until`.
    pub lease_renew: bool,
}

/// Guest mTLS material after allocate (key never returned by agent).
///
/// `Debug` redacts `key_pem` / paths that may embed secrets (guardrails).
#[derive(Clone, PartialEq, Eq)]
pub struct GuestIdentity {
    pub cert_pem: String,
    pub key_pem: String,
    pub ca_pem: String,
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
}

impl std::fmt::Debug for GuestIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestIdentity")
            .field("cert_pem", &"<redacted>")
            .field("key_pem", &"<redacted>")
            .field("ca_pem", &"<redacted>")
            .field("cert_path", &self.cert_path)
            .field("key_path", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocateResponse {
    pub ok: bool,
    /// Present for HTTP allocate; absent for [`RecordingAllocate`] harness doubles.
    pub identity: Option<GuestIdentity>,
    /// Guest cert TTL hint from agent (`expires_in`); harness defaults to 300.
    pub expires_in: u32,
}

pub trait AllocateClient {
    fn allocate(&mut self, req: &AllocateRequest) -> Result<AllocateResponse, String>;
}

/// Test double: records every allocate call (assert zero on reject paths).
#[derive(Debug, Default)]
pub struct RecordingAllocate {
    pub calls: Vec<AllocateRequest>,
    pub fail: bool,
}

impl RecordingAllocate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn call_count(&self) -> usize {
        self.calls.len()
    }
}

impl AllocateClient for RecordingAllocate {
    fn allocate(&mut self, req: &AllocateRequest) -> Result<AllocateResponse, String> {
        self.calls.push(req.clone());
        if self.fail {
            Err("allocate_failed".into())
        } else {
            Ok(AllocateResponse {
                ok: true,
                identity: None,
                expires_in: 300,
            })
        }
    }
}

impl AllocateRequest {
    pub fn from_verified(ticket: &VerifiedTicket, ticket_jwt: impl Into<String>) -> Self {
        Self {
            sub: ticket.sub.clone(),
            room_id: ticket.room_id.clone(),
            wire_cap: ticket.wire_cap.clone(),
            allowed_prefix: ticket.allowed_prefix.clone(),
            ticket_jwt: ticket_jwt.into(),
            lease_renew: false,
        }
    }
}
