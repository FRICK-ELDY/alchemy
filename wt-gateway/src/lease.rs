//! x015d: control-stream lease renew → mTLS re-allocate (D12).
//!
//! # Guarantees
//! - PoP via [`alchemy_protocol::wt_lease`] bound to ticket `(sub, room_id, jti)`.
//! - `spk_hash` (when present) must match SHA-256 of request `session_pub`.
//! - Renew only while `now < renewable_until`; kick/revoke leaves no authenticated conn.
//! - Successful renew returns a new [`AllocateResponse`] without closing the WT
//!   ([`AuthOutcome::LeaseRenewed`]); caller swaps RoomBus / mTLS.
//!
//! # Non-guarantees
//! - Live `wtransport` timer; access JWT lifetime (independent by design).

use alchemy_protocol::http_pop::pop_ts_in_skew;
use alchemy_protocol::wt_control::WtCloseCode;
use alchemy_protocol::wt_lease::{
    decode_lease_renew_payload, encode_lease_renew_ack_frame, verify_lease_pop, LeaseDenyReason,
    LEASE_ACK_DENIED, LEASE_ACK_OK, LEASE_POP_TS_SKEW_SECS,
};

use crate::allocate::{AllocateClient, AllocateRequest, AllocateResponse};
use crate::sha256_hex::sha256_hex;
use crate::ticket::VerifiedTicket;

/// Result of handling one lease renew request on an authenticated connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseOutcome {
    /// mTLS rollover material; WT stays open. `ack_frame` is the control-stream reply.
    Renewed {
        allocate: AllocateResponse,
        ack_frame: Vec<u8>,
    },
    /// Soft deny (ack only); WT stays open.
    DeniedAck {
        ack_frame: Vec<u8>,
        reason: &'static str,
    },
    /// Hard failure; WT must close.
    Close(WtCloseCode),
}

fn deny_ack(reason: LeaseDenyReason) -> LeaseOutcome {
    let ack_frame = encode_lease_renew_ack_frame(LEASE_ACK_DENIED, 0, reason.as_str())
        .unwrap_or_else(|_| Vec::new());
    LeaseOutcome::DeniedAck {
        ack_frame,
        reason: reason.as_str(),
    }
}

fn ok_ack(expires_in: u32) -> Vec<u8> {
    encode_lease_renew_ack_frame(LEASE_ACK_OK, expires_in, "").unwrap_or_default()
}

/// Validate PoP + renewable window + spk_hash, then re-allocate with `lease_renew`.
pub fn process_lease_renew<A: AllocateClient>(
    allocate: &mut A,
    ticket: &VerifiedTicket,
    ticket_jwt: &str,
    payload: &[u8],
    now_unix: i64,
) -> LeaseOutcome {
    let req = match decode_lease_renew_payload(payload) {
        Ok(r) => r,
        Err(_) => {
            return LeaseOutcome::Close(WtCloseCode::LeaseDenied);
        }
    };

    if now_unix >= ticket.renewable_until {
        return LeaseOutcome::Close(WtCloseCode::LeaseDenied);
    }

    if !pop_ts_in_skew(now_unix as u64, req.ts, LEASE_POP_TS_SKEW_SECS) {
        return deny_ack(LeaseDenyReason::PopSkew);
    }

    let Some(expected_spk) = ticket.spk_hash.as_deref() else {
        // Ticket without spk_hash cannot bind PoP (world always sets it for guests).
        return LeaseOutcome::Close(WtCloseCode::LeaseDenied);
    };
    let actual_spk = match sha256_hex(req.session_pub) {
        Ok(h) => h,
        Err(_) => return LeaseOutcome::Close(WtCloseCode::LeaseDenied),
    };
    if actual_spk != expected_spk {
        return LeaseOutcome::Close(WtCloseCode::LeaseDenied);
    }

    if verify_lease_pop(
        req.session_pub,
        &ticket.sub,
        &ticket.room_id,
        &ticket.jti,
        req.ts,
        req.nonce,
        req.sig,
    )
    .is_err()
    {
        return LeaseOutcome::Close(WtCloseCode::LeaseDenied);
    }

    let mut alloc_req = AllocateRequest::from_verified(ticket, ticket_jwt.to_string());
    alloc_req.lease_renew = true;
    match allocate.allocate(&alloc_req) {
        Ok(resp) if resp.ok => {
            let expires_in = if resp.expires_in == 0 {
                300
            } else {
                resp.expires_in
            };
            LeaseOutcome::Renewed {
                allocate: resp,
                ack_frame: ok_ack(expires_in),
            }
        }
        Ok(_) | Err(_) => deny_ack(LeaseDenyReason::AllocateFailed),
    }
}
