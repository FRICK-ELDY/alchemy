//! x015d: build control-stream lease renew frames (`session_sk` PoP).
//!
//! # Guarantees
//! - Uses [`alchemy_protocol::wt_lease`] framing / PoP canonical (no Web-only dialect).
//! - [`LEASE_RENEW_HINT_SECS`] is the suggested renew cadence before ≈300s mTLS TTL.
//! - Access JWT is **not** an input (bus lease is independent of access TTL).
//!
//! # Non-guarantees
//! - Live WT timer / send loop (caller injects carriage); Remember Me (S1).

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
}
