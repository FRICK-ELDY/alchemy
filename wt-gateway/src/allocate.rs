//! Allocate gate: **must not** run before ticket verify + T1 accept (x0156).
//!
//! Production HTTP: Gateway → relay-agent `POST /v1/wt/allocate` (CSR + WT ticket;
//! [x0157](../../.workspace/roadmap/slices/x0157-relay-wt-ticket-allocate.md)). This module is
//! the in-process gate / test double; live HTTP client wiring lands with [x0158](../../.workspace/roadmap/slices/x0158-wt-gateway-zenoh-echo.md).

use crate::ticket::VerifiedTicket;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocateRequest {
    pub sub: String,
    pub room_id: String,
    pub wire_cap: String,
    pub allowed_prefix: String,
    /// Compact JWT (when available) for agent re-verify; may be empty for claim-map tests.
    pub ticket_jwt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllocateResponse {
    pub ok: bool,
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
            Ok(AllocateResponse { ok: true })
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
        }
    }
}
