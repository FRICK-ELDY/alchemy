//! x015d / x0163: build control-stream lease renew frames + renew timer schedule.
//!
//! # Guarantees
//! - Uses [`alchemy_protocol::wt_lease`] framing / PoP canonical (no Web-only dialect).
//! - [`LEASE_RENEW_HINT_SECS`] is the suggested renew cadence before ≈300s mTLS TTL.
//! - [`LeaseRenewScheduler`] reports due times from an injected `now` (no wall clock / setInterval).
//! - Access JWT is **not** an input (bus lease is independent of access TTL).
//!
//! # Non-guarantees
//! - Carriage / WT send loop (caller writes the frame); Remember Me (S1).
//! - Browser `SubtleCrypto` / `fetch` (static `shell.js` x0165 owns that wiring).

use alchemy_protocol::wire_crypto::{public_key_bytes, SigningKey};
use alchemy_protocol::wt_control::FrameError;
use alchemy_protocol::wt_lease::{encode_lease_renew_frame, sign_lease_pop, LEASE_RENEW_HINT_SECS};

pub use alchemy_protocol::wt_lease::{
    decode_lease_renew_ack_payload, LeaseDenyReason, LeaseRenewAck, KIND_LEASE_RENEW,
    KIND_LEASE_RENEW_ACK, LEASE_ACK_DENIED, LEASE_ACK_OK,
};

/// Suggested seconds between renew attempts (before guest mTLS ≈300s expiry).
pub const RENEW_HINT_SECS: u64 = LEASE_RENEW_HINT_SECS;

/// Build a complete control-stream lease renew frame signed by `session_sk`.
pub fn build_lease_renew_frame(
    session_sk: &SigningKey,
    sub: &str,
    room_id: &str,
    jti: &str,
    ts: u64,
    nonce: &[u8],
) -> Result<Vec<u8>, FrameError> {
    let session_pub = public_key_bytes(session_sk);
    let sig = sign_lease_pop(session_sk, sub, room_id, jti, ts, nonce);
    encode_lease_renew_frame(&session_pub, ts, nonce, &sig)
}

/// Injected-clock scheduler for lease renew attempts.
///
/// Callers (wasm host / tests) supply `now_unix` and send the frame when [`Self::due`].
/// [`Self::build_due_frame`] sets an in-flight latch so polls do not re-emit until
/// [`Self::mark_renewed`] (ACK) or [`Self::clear_inflight`] (send/deny failure).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRenewScheduler {
    /// Unix seconds when the next renew should fire.
    next_renew_at: u64,
    /// Cadence after a successful renew (usually [`RENEW_HINT_SECS`]).
    hint_secs: u64,
    /// True after a due frame was handed out and before ACK / clear.
    inflight: bool,
}

impl LeaseRenewScheduler {
    /// Schedule the first renew `hint_secs` after `started_at_unix` (auth / join time).
    pub fn start_at(started_at_unix: u64) -> Self {
        Self::start_at_with_hint(started_at_unix, RENEW_HINT_SECS)
    }

    pub fn start_at_with_hint(started_at_unix: u64, hint_secs: u64) -> Self {
        Self {
            next_renew_at: started_at_unix.saturating_add(hint_secs),
            hint_secs,
            inflight: false,
        }
    }

    pub fn next_renew_at(&self) -> u64 {
        self.next_renew_at
    }

    pub fn hint_secs(&self) -> u64 {
        self.hint_secs
    }

    pub fn inflight(&self) -> bool {
        self.inflight
    }

    /// True when `now_unix >= next_renew_at` and no renew is in flight.
    pub fn due(&self, now_unix: u64) -> bool {
        !self.inflight && now_unix >= self.next_renew_at
    }

    /// Seconds until due; `0` if already due (ignores in-flight — use [`Self::inflight`]).
    pub fn secs_until_due(&self, now_unix: u64) -> u64 {
        self.next_renew_at.saturating_sub(now_unix)
    }

    /// After a successful renew ACK, clear in-flight and schedule the next attempt.
    pub fn mark_renewed(&mut self, renewed_at_unix: u64) {
        self.inflight = false;
        self.next_renew_at = renewed_at_unix.saturating_add(self.hint_secs);
    }

    /// Drop in-flight so [`Self::due`] can retry (send failure / soft deny).
    pub fn clear_inflight(&mut self) {
        self.inflight = false;
    }

    /// If due, build a renew frame and latch in-flight (does **not** advance `next_renew_at`).
    ///
    /// Call [`Self::mark_renewed`] after ACK, or [`Self::clear_inflight`] to retry.
    pub fn build_due_frame(
        &mut self,
        now_unix: u64,
        session_sk: &SigningKey,
        sub: &str,
        room_id: &str,
        jti: &str,
        nonce: &[u8],
    ) -> Result<Option<Vec<u8>>, FrameError> {
        if !self.due(now_unix) {
            return Ok(None);
        }
        let frame = build_lease_renew_frame(session_sk, sub, room_id, jti, now_unix, nonce)?;
        self.inflight = true;
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::space_transport::{decode_space_frame, required_carriage, Carriage};
    use alchemy_protocol::wire_crypto::generate_signing_key;
    use alchemy_protocol::wt_lease::verify_lease_pop;

    #[test]
    fn builds_verifiable_control_frame() {
        let key = generate_signing_key();
        let ts = 1_700_000_400u64;
        let nonce = b"web-guest";
        let frame = build_lease_renew_frame(&key, "sub", "room", "jti", ts, nonce).unwrap();
        let (kind, payload) = decode_space_frame(&frame).unwrap();
        assert_eq!(kind, KIND_LEASE_RENEW);
        assert_eq!(
            required_carriage(kind, payload.len(), 1200).unwrap(),
            Carriage::ControlStream
        );
        let req = alchemy_protocol::wt_lease::decode_lease_renew_payload(payload).unwrap();
        assert!(
            verify_lease_pop(req.session_pub, "sub", "room", "jti", ts, nonce, req.sig).is_ok()
        );
    }

    #[test]
    fn scheduler_fires_at_hint_and_advances() {
        let start = 1_700_000_000u64;
        let mut sched = LeaseRenewScheduler::start_at(start);
        assert_eq!(sched.next_renew_at(), start + RENEW_HINT_SECS);
        assert!(!sched.due(start + RENEW_HINT_SECS - 1));
        assert_eq!(sched.secs_until_due(start), RENEW_HINT_SECS);
        assert!(sched.due(start + RENEW_HINT_SECS));

        let key = generate_signing_key();
        let now = start + RENEW_HINT_SECS;
        let frame = sched
            .build_due_frame(now, &key, "sub", "room", "jti", b"n1")
            .unwrap()
            .expect("due frame");
        let (kind, _) = decode_space_frame(&frame).unwrap();
        assert_eq!(kind, KIND_LEASE_RENEW);
        assert!(sched.inflight());
        assert!(!sched.due(now));
        assert!(sched
            .build_due_frame(now, &key, "sub", "room", "jti", b"n2")
            .unwrap()
            .is_none());
        assert_eq!(sched.next_renew_at(), start + RENEW_HINT_SECS);
        sched.mark_renewed(now);
        assert!(!sched.inflight());
        assert_eq!(sched.next_renew_at(), now + RENEW_HINT_SECS);
        assert!(sched
            .build_due_frame(now, &key, "sub", "room", "jti", b"n3")
            .unwrap()
            .is_none());
    }

    #[test]
    fn scheduler_clear_inflight_allows_retry() {
        let mut sched = LeaseRenewScheduler::start_at_with_hint(100, 10);
        let key = generate_signing_key();
        assert!(sched
            .build_due_frame(110, &key, "s", "r", "j", b"a")
            .unwrap()
            .is_some());
        sched.clear_inflight();
        assert!(sched.due(110));
    }

    #[test]
    fn scheduler_custom_hint() {
        let sched = LeaseRenewScheduler::start_at_with_hint(100, 10);
        assert!(sched.due(110));
        assert!(!sched.due(109));
    }
}
