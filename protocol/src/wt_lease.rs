//! x015d: WebTransport **lease renew** control contract (design D12 / §5.1).
//!
//! # Guarantees
//! - Request kind [`KIND_LEASE_RENEW`] and ack kind [`KIND_LEASE_RENEW_ACK`] ride the
//!   **dedicated control Stream** (same carriage as [`crate::space_transport::KIND_CONTROL`]).
//! - Request carries `session_pub` (32B) + `ts` + nonce + Ed25519 PoP over
//!   [`lease_pop_signing_bytes`].
//! - Ack carries ok / deny + optional reason + `expires_in` hint (cert TTL seconds).
//! - Framing docs under `testdata/wt_lease/`; carriage kinds also in
//!   `testdata/space_transport/vectors.json` (unit tests cover PoP / ack round-trip).
//!
//! # Non-guarantees
//! - Live Gateway mTLS rollover / allocate / jti policy ([`wt-gateway`] / relay-agent).
//! - `spk_hash` binding (Gateway compares SHA-256 of `session_pub` to ticket claim).
//! - Remember Me (S1); Channel Binding; access-JWT lifetime coupling.
//!
//! Does **not** bump `PROTOCOL_PIN` — WT framing is not peer protobuf.

use ed25519_dalek::{Signature, Signer, Verifier, VerifyingKey};

use crate::wire_crypto::{
    SigningKey, WireCryptoError, PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH,
};
use crate::wt_control::FrameError;

/// Control Stream kind: lease renew **request** (browser → Gateway).
pub const KIND_LEASE_RENEW: u16 = 0x0016;
/// Control Stream kind: lease renew **ack** (Gateway → browser).
pub const KIND_LEASE_RENEW_ACK: u16 = 0x0017;

/// Suggested renew cadence before ≈300s guest mTLS TTL (design D12; interval was open).
pub const LEASE_RENEW_HINT_SECS: u64 = 240;

/// Default accepted skew for lease PoP `ts` (seconds).
pub const LEASE_POP_TS_SKEW_SECS: u64 = 60;

/// Max nonce bytes in a renew request.
pub const LEASE_NONCE_MAX_BYTES: usize = 64;

/// Ack status: renew accepted (mTLS rollover should proceed / completed).
pub const LEASE_ACK_OK: u8 = 0;
/// Ack status: renew denied (see reason bytes).
pub const LEASE_ACK_DENIED: u8 = 1;

/// Fixed header after kind framing payload starts: session_pub(32) + ts(8) + nonce_len(1).
const REQ_FIXED_PREFIX: usize = PUBLIC_KEY_LENGTH + 8 + 1;

/// Canonical PoP message: `alchemy/wt-lease/v1|{sub}|{room_id}|{jti}|{ts}|{nonce}`.
pub fn lease_pop_signing_bytes(
    sub: &str,
    room_id: &str,
    jti: &str,
    ts: u64,
    nonce: &[u8],
) -> Vec<u8> {
    let mut msg = format!("alchemy/wt-lease/v1|{sub}|{room_id}|{jti}|{ts}|").into_bytes();
    msg.extend_from_slice(nonce);
    msg
}

/// Sign a lease renew PoP with `session_sk`.
pub fn sign_lease_pop(
    key: &SigningKey,
    sub: &str,
    room_id: &str,
    jti: &str,
    ts: u64,
    nonce: &[u8],
) -> [u8; SIGNATURE_LENGTH] {
    let msg = lease_pop_signing_bytes(sub, room_id, jti, ts, nonce);
    key.sign(&msg).to_bytes()
}

/// Verify lease PoP against raw 32-byte `session_pub`.
pub fn verify_lease_pop(
    session_pub: &[u8],
    sub: &str,
    room_id: &str,
    jti: &str,
    ts: u64,
    nonce: &[u8],
    sig: &[u8],
) -> Result<(), WireCryptoError> {
    if session_pub.len() != PUBLIC_KEY_LENGTH {
        return Err(WireCryptoError::BadPublicKeyLen(session_pub.len()));
    }
    if sig.len() != SIGNATURE_LENGTH {
        return Err(WireCryptoError::BadSignatureLen(sig.len()));
    }
    let arr: [u8; PUBLIC_KEY_LENGTH] = session_pub
        .try_into()
        .map_err(|_| WireCryptoError::BadPublicKeyLen(session_pub.len()))?;
    let vk = VerifyingKey::from_bytes(&arr).map_err(|_| WireCryptoError::BadPublicKey)?;
    let sig_arr: [u8; SIGNATURE_LENGTH] = sig
        .try_into()
        .map_err(|_| WireCryptoError::BadSignatureLen(sig.len()))?;
    let signature = Signature::from_bytes(&sig_arr);
    let msg = lease_pop_signing_bytes(sub, room_id, jti, ts, nonce);
    vk.verify(&msg, &signature)
        .map_err(|_| WireCryptoError::VerifyFailed)
}

/// Decoded lease renew request payload (no space-frame header).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRenewRequest<'a> {
    pub session_pub: &'a [u8],
    pub ts: u64,
    pub nonce: &'a [u8],
    pub sig: &'a [u8],
}

/// Encode renew request payload (session_pub + ts + nonce + sig).
pub fn encode_lease_renew_payload(
    session_pub: &[u8],
    ts: u64,
    nonce: &[u8],
    sig: &[u8],
) -> Result<Vec<u8>, FrameError> {
    if session_pub.len() != PUBLIC_KEY_LENGTH {
        return Err(FrameError::PayloadTooLarge {
            len: session_pub.len(),
        });
    }
    if nonce.is_empty() || nonce.len() > LEASE_NONCE_MAX_BYTES {
        return Err(FrameError::PayloadTooLarge { len: nonce.len() });
    }
    if sig.len() != SIGNATURE_LENGTH {
        return Err(FrameError::PayloadTooLarge { len: sig.len() });
    }
    let mut out = Vec::with_capacity(REQ_FIXED_PREFIX + nonce.len() + SIGNATURE_LENGTH);
    out.extend_from_slice(session_pub);
    out.extend_from_slice(&ts.to_be_bytes());
    out.push(nonce.len() as u8);
    out.extend_from_slice(nonce);
    out.extend_from_slice(sig);
    Ok(out)
}

/// Decode renew request payload.
pub fn decode_lease_renew_payload(buf: &[u8]) -> Result<LeaseRenewRequest<'_>, FrameError> {
    if buf.len() < REQ_FIXED_PREFIX + SIGNATURE_LENGTH {
        return Err(FrameError::Truncated);
    }
    let session_pub = &buf[..PUBLIC_KEY_LENGTH];
    let ts = u64::from_be_bytes(buf[PUBLIC_KEY_LENGTH..PUBLIC_KEY_LENGTH + 8].try_into().unwrap());
    let nonce_len = buf[PUBLIC_KEY_LENGTH + 8] as usize;
    if nonce_len == 0 || nonce_len > LEASE_NONCE_MAX_BYTES {
        return Err(FrameError::PayloadTooLarge { len: nonce_len });
    }
    let nonce_start = REQ_FIXED_PREFIX;
    let nonce_end = nonce_start.checked_add(nonce_len).ok_or(FrameError::Truncated)?;
    let sig_end = nonce_end
        .checked_add(SIGNATURE_LENGTH)
        .ok_or(FrameError::Truncated)?;
    if buf.len() < sig_end {
        return Err(FrameError::Truncated);
    }
    if buf.len() > sig_end {
        return Err(FrameError::TrailingBytes);
    }
    Ok(LeaseRenewRequest {
        session_pub,
        ts,
        nonce: &buf[nonce_start..nonce_end],
        sig: &buf[nonce_end..sig_end],
    })
}

/// Encode a complete space frame for lease renew request.
pub fn encode_lease_renew_frame(
    session_pub: &[u8],
    ts: u64,
    nonce: &[u8],
    sig: &[u8],
) -> Result<Vec<u8>, FrameError> {
    let payload = encode_lease_renew_payload(session_pub, ts, nonce, sig)?;
    crate::space_transport::encode_space_frame(KIND_LEASE_RENEW, &payload)
}

/// Decoded ack payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseRenewAck {
    pub status: u8,
    pub expires_in: u32,
    pub reason: String,
}

/// Encode ack payload: `status(u8)` + `expires_in(u32 BE)` + `reason_len(u8)` + reason UTF-8.
pub fn encode_lease_renew_ack_payload(
    status: u8,
    expires_in: u32,
    reason: &str,
) -> Result<Vec<u8>, FrameError> {
    let rb = reason.as_bytes();
    if rb.len() > 255 {
        return Err(FrameError::PayloadTooLarge { len: rb.len() });
    }
    let mut out = Vec::with_capacity(1 + 4 + 1 + rb.len());
    out.push(status);
    out.extend_from_slice(&expires_in.to_be_bytes());
    out.push(rb.len() as u8);
    out.extend_from_slice(rb);
    Ok(out)
}

/// Decode ack payload.
pub fn decode_lease_renew_ack_payload(buf: &[u8]) -> Result<LeaseRenewAck, FrameError> {
    if buf.len() < 1 + 4 + 1 {
        return Err(FrameError::Truncated);
    }
    let status = buf[0];
    let expires_in = u32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]);
    let reason_len = buf[5] as usize;
    let need = 6 + reason_len;
    if buf.len() < need {
        return Err(FrameError::Truncated);
    }
    if buf.len() > need {
        return Err(FrameError::TrailingBytes);
    }
    let reason = std::str::from_utf8(&buf[6..need])
        .map_err(|_| FrameError::InvalidUtf8)?
        .to_string();
    Ok(LeaseRenewAck {
        status,
        expires_in,
        reason,
    })
}

/// Encode a complete space frame for lease renew ack.
pub fn encode_lease_renew_ack_frame(
    status: u8,
    expires_in: u32,
    reason: &str,
) -> Result<Vec<u8>, FrameError> {
    let payload = encode_lease_renew_ack_payload(status, expires_in, reason)?;
    crate::space_transport::encode_space_frame(KIND_LEASE_RENEW_ACK, &payload)
}

/// Stable deny reason tokens (Gateway → browser diagnostics; x015e table may cite these).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseDenyReason {
    PopInvalid,
    PopSkew,
    SpkMismatch,
    SpkMissing,
    RenewableExceeded,
    SessionRevoked,
    AllocateFailed,
    NotAuthenticated,
    Malformed,
}

impl LeaseDenyReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PopInvalid => "pop_invalid",
            Self::PopSkew => "pop_skew",
            Self::SpkMismatch => "spk_mismatch",
            Self::SpkMissing => "spk_missing",
            Self::RenewableExceeded => "renewable_exceeded",
            Self::SessionRevoked => "session_revoked",
            Self::AllocateFailed => "allocate_failed",
            Self::NotAuthenticated => "not_authenticated",
            Self::Malformed => "malformed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space_transport::{decode_space_frame, required_carriage, Carriage};
    use crate::wire_crypto::{generate_signing_key, public_key_bytes};
    use crate::http_pop::pop_ts_in_skew;

    #[test]
    fn lease_pop_roundtrip() {
        let key = generate_signing_key();
        let pub_bytes = public_key_bytes(&key);
        let ts = 1_700_000_400u64;
        let nonce = b"n-lease-1";
        let sig = sign_lease_pop(&key, "sub-a", "demo-room", "jti-1", ts, nonce);
        assert!(verify_lease_pop(
            &pub_bytes,
            "sub-a",
            "demo-room",
            "jti-1",
            ts,
            nonce,
            &sig
        )
        .is_ok());
        assert!(verify_lease_pop(
            &pub_bytes,
            "sub-a",
            "other-room",
            "jti-1",
            ts,
            nonce,
            &sig
        )
        .is_err());
    }

    #[test]
    fn renew_frame_roundtrip_on_control_stream() {
        let key = generate_signing_key();
        let pub_bytes = public_key_bytes(&key);
        let ts = 1_700_000_400u64;
        let nonce = b"abc";
        let sig = sign_lease_pop(&key, "s", "r", "j", ts, nonce);
        let frame = encode_lease_renew_frame(&pub_bytes, ts, nonce, &sig).unwrap();
        let (kind, payload) = decode_space_frame(&frame).unwrap();
        assert_eq!(kind, KIND_LEASE_RENEW);
        let req = decode_lease_renew_payload(payload).unwrap();
        assert_eq!(req.ts, ts);
        assert_eq!(req.nonce, nonce);
        assert_eq!(
            required_carriage(KIND_LEASE_RENEW, payload.len(), 1200).unwrap(),
            Carriage::ControlStream
        );
        assert_eq!(
            required_carriage(KIND_LEASE_RENEW_ACK, 8, 1200).unwrap(),
            Carriage::ControlStream
        );
    }

    #[test]
    fn ack_frame_roundtrip() {
        let frame = encode_lease_renew_ack_frame(LEASE_ACK_DENIED, 0, "pop_invalid").unwrap();
        let (kind, payload) = decode_space_frame(&frame).unwrap();
        assert_eq!(kind, KIND_LEASE_RENEW_ACK);
        let ack = decode_lease_renew_ack_payload(payload).unwrap();
        assert_eq!(ack.status, LEASE_ACK_DENIED);
        assert_eq!(ack.reason, "pop_invalid");
        assert_eq!(ack.expires_in, 0);
    }

    #[test]
    fn skew_helper_matches_http_pop() {
        assert!(pop_ts_in_skew(100, 100, LEASE_POP_TS_SKEW_SECS));
        assert!(!pop_ts_in_skew(100, 200, LEASE_POP_TS_SKEW_SECS));
    }
}
