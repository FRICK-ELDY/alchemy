//! x0156: WebTransport Gateway **control** wire contract (design §5 / D4b / D7 / D8 / D17 / D19).
//!
//! # Guarantees
//! - Auth ticket frame layout: `kind(u16 BE)` + `payload_len(u32 BE)` + ticket bytes.
//! - [`KIND_AUTH_TICKET`] is the only pre-auth control kind defined here.
//! - Ticket payload ceiling [`MAX_TICKET_PAYLOAD_BYTES`] (4 KiB).
//! - Application close codes for auth / Origin / T1 / deadline / size / protocol mismatch.
//! - `protocols` tokens for pin + optional `alchemy-auth-hdr` negotiation.
//! - P2 [`allowed_prefix`]: `alchemy/dev/room/{room_id}/{wire_cap}/`.
//!
//! # Non-guarantees
//! - Live WebTransport / QUIC runtime (Gateway crate).
//! - JWT signature / JWKS (world + Gateway verifier).
//! - Zenoh put/sub / allocate signing ([x0157](../../.workspace/roadmap/slices/x0157-relay-wt-ticket-allocate.md) /
//!   [x0158](../../.workspace/roadmap/slices/x0158-wt-gateway-zenoh-echo.md)).
//! - Cookie-based WT auth (explicitly never).
//!
//! Does **not** bump `PROTOCOL_PIN` — WT control framing is not peer protobuf.

use crate::wt_ticket::{is_token_charset, RejectReason};

/// Control kind: compact JWT ticket on the first client-initiated bidi stream (1-RTT default).
pub const KIND_AUTH_TICKET: u16 = 0x0001;

/// Max ticket JWT payload bytes (design §5 example: 4 KiB).
pub const MAX_TICKET_PAYLOAD_BYTES: usize = 4096;

/// Header size: kind (2) + payload_len (4).
pub const AUTH_TICKET_HEADER_BYTES: usize = 6;

/// CONNECT → ticket deadline (design §5 example: 2s), milliseconds.
pub const AUTH_DEADLINE_MS: u64 = 2_000;

/// WebTransport `protocols` pin for this control contract generation.
pub const WT_PROTOCOL_PIN: &str = "alchemy-wt/1";

/// Optional optimization: Bearer on CONNECT headers (not required for 1-RTT Stream path).
pub const WT_PROTOCOL_AUTH_HDR: &str = "alchemy-auth-hdr";

/// Application close codes (Gateway → browser). Stable names for diagnostics (x015e).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum WtCloseCode {
    /// Ticket verify / claim reject / malformed frame.
    AuthFailed = 0x4157_0001,
    /// Origin not on allowlist.
    OriginDenied = 0x4157_0002,
    /// Auth deadline exceeded without a valid ticket.
    AuthTimeout = 0x4157_0003,
    /// Ticket / frame oversize.
    FrameTooLarge = 0x4157_0004,
    /// `protocols` pin mismatch (no shared token).
    ProtocolMismatch = 0x4157_0005,
    /// Bounded T1: third concurrent `(sub, room_id)` (D8 fail-closed).
    SessionConflict = 0x4157_0006,
    /// Reserved: pre-auth datagram / non-control stream **may** close with this code.
    /// x0156 Gateway **discards** such traffic without closing (design §5); Kick / hardening
    /// may choose to close later.
    PreAuthTraffic = 0x4157_0007,
    /// world kick / deny → Gateway immediate revoke (x015c / D18). Caller must drop the
    /// per-connection RoomBus / mTLS Session (1 WT = 1 mTLS).
    SessionRevoked = 0x4157_0008,
    /// Lease renew hard failure (x015d / D12): bad PoP, `renewable_until` exceeded, or
    /// binding mismatch. Soft allocate blips may ack-deny without this close.
    LeaseDenied = 0x4157_0009,
}

impl WtCloseCode {
    /// All defined close codes (x015e diagnostics). Keep in sync when adding a
    /// variant: update `as_str` / `from_u32` / this array together. Consumers
    /// should prefer this over hand-copied lists; exhaustiveness of consumer
    /// `match` on [`Self`] is the compile-time backstop.
    pub const ALL: [Self; 9] = [
        Self::AuthFailed,
        Self::OriginDenied,
        Self::AuthTimeout,
        Self::FrameTooLarge,
        Self::ProtocolMismatch,
        Self::SessionConflict,
        Self::PreAuthTraffic,
        Self::SessionRevoked,
        Self::LeaseDenied,
    ];

    pub const fn as_u32(self) -> u32 {
        self as u32
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthFailed => "auth_failed",
            Self::OriginDenied => "origin_denied",
            Self::AuthTimeout => "auth_timeout",
            Self::FrameTooLarge => "frame_too_large",
            Self::ProtocolMismatch => "protocol_mismatch",
            Self::SessionConflict => "session_conflict",
            Self::PreAuthTraffic => "pre_auth_traffic",
            Self::SessionRevoked => "session_revoked",
            Self::LeaseDenied => "lease_denied",
        }
    }

    pub fn from_u32(code: u32) -> Option<Self> {
        match code {
            x if x == Self::AuthFailed as u32 => Some(Self::AuthFailed),
            x if x == Self::OriginDenied as u32 => Some(Self::OriginDenied),
            x if x == Self::AuthTimeout as u32 => Some(Self::AuthTimeout),
            x if x == Self::FrameTooLarge as u32 => Some(Self::FrameTooLarge),
            x if x == Self::ProtocolMismatch as u32 => Some(Self::ProtocolMismatch),
            x if x == Self::SessionConflict as u32 => Some(Self::SessionConflict),
            x if x == Self::PreAuthTraffic as u32 => Some(Self::PreAuthTraffic),
            x if x == Self::SessionRevoked as u32 => Some(Self::SessionRevoked),
            x if x == Self::LeaseDenied as u32 => Some(Self::LeaseDenied),
            _ => None,
        }
    }

    /// Resolve a stable name (`as_str`) to a close code.
    pub fn from_str_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == name)
    }
}

/// Map claim [`RejectReason`] to the Gateway close code used after ticket parse.
pub fn close_code_for_reject(reason: RejectReason) -> WtCloseCode {
    let _ = reason;
    WtCloseCode::AuthFailed
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// Need more bytes before a complete frame is available.
    Truncated,
    /// Bytes present after a complete frame (fail closed).
    TrailingBytes,
    UnknownKind(u16),
    PayloadTooLarge {
        len: usize,
    },
    InvalidUtf8,
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated"),
            Self::TrailingBytes => write!(f, "trailing_bytes"),
            Self::UnknownKind(k) => write!(f, "unknown_kind={k}"),
            Self::PayloadTooLarge { len } => write!(f, "payload_too_large len={len}"),
            Self::InvalidUtf8 => write!(f, "invalid_utf8"),
        }
    }
}

impl std::error::Error for FrameError {}

impl FrameError {
    pub fn close_code(&self) -> WtCloseCode {
        match self {
            Self::PayloadTooLarge { .. } => WtCloseCode::FrameTooLarge,
            Self::Truncated | Self::TrailingBytes | Self::UnknownKind(_) | Self::InvalidUtf8 => {
                WtCloseCode::AuthFailed
            }
        }
    }
}

/// Total frame length if the header is present and `payload_len` is in range.
///
/// - [`FrameError::Truncated`] — need more bytes (header incomplete or payload incomplete)
/// - [`FrameError::PayloadTooLarge`] — declared length exceeds [`MAX_TICKET_PAYLOAD_BYTES`]
pub fn auth_ticket_frame_total_len(buf: &[u8]) -> Result<usize, FrameError> {
    if buf.len() < AUTH_TICKET_HEADER_BYTES {
        return Err(FrameError::Truncated);
    }
    let kind = u16::from_be_bytes([buf[0], buf[1]]);
    if kind != KIND_AUTH_TICKET {
        return Err(FrameError::UnknownKind(kind));
    }
    let len = u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]) as usize;
    if len > MAX_TICKET_PAYLOAD_BYTES {
        return Err(FrameError::PayloadTooLarge { len });
    }
    let total = AUTH_TICKET_HEADER_BYTES + len;
    if buf.len() < total {
        return Err(FrameError::Truncated);
    }
    Ok(total)
}

/// Encode an auth-ticket control frame (kind + len + UTF-8 JWT).
pub fn encode_auth_ticket_frame(ticket_jwt: &str) -> Result<Vec<u8>, FrameError> {
    let payload = ticket_jwt.as_bytes();
    if payload.len() > MAX_TICKET_PAYLOAD_BYTES {
        return Err(FrameError::PayloadTooLarge { len: payload.len() });
    }
    let mut out = Vec::with_capacity(AUTH_TICKET_HEADER_BYTES + payload.len());
    out.extend_from_slice(&KIND_AUTH_TICKET.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decode a complete auth-ticket frame; returns the JWT string (no signature check).
pub fn decode_auth_ticket_frame(buf: &[u8]) -> Result<&str, FrameError> {
    let need = auth_ticket_frame_total_len(buf)?;
    if buf.len() > need {
        return Err(FrameError::TrailingBytes);
    }
    std::str::from_utf8(&buf[AUTH_TICKET_HEADER_BYTES..need]).map_err(|_| FrameError::InvalidUtf8)
}

/// P2 allowed prefix (design D7): `alchemy/dev/room/{room_id}/{wire_cap}/`.
pub fn allowed_prefix(room_id: &str, wire_cap: &str) -> Result<String, RejectReason> {
    if !is_token_charset(room_id) {
        return Err(RejectReason::InvalidRoomId);
    }
    if !is_token_charset(wire_cap) {
        return Err(RejectReason::InvalidWireCap);
    }
    Ok(format!("alchemy/dev/room/{room_id}/{wire_cap}/"))
}

/// True if `offered` contains the required WT protocol pin (hdr token optional).
pub fn negotiate_protocols(offered: &[&str]) -> Result<NegotiatedProtocols, WtCloseCode> {
    let mut pin = false;
    let mut auth_hdr = false;
    for p in offered {
        if *p == WT_PROTOCOL_PIN {
            pin = true;
        } else if *p == WT_PROTOCOL_AUTH_HDR {
            auth_hdr = true;
        }
    }
    if !pin {
        return Err(WtCloseCode::ProtocolMismatch);
    }
    Ok(NegotiatedProtocols {
        pin: WT_PROTOCOL_PIN,
        auth_header_opt: auth_hdr,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NegotiatedProtocols {
    pub pin: &'static str,
    /// Client offered `alchemy-auth-hdr` (CONNECT Bearer optimization; optional).
    pub auth_header_opt: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_ticket_frame_roundtrip() {
        let jwt = "aaa.bbb.ccc";
        let enc = encode_auth_ticket_frame(jwt).unwrap();
        assert_eq!(decode_auth_ticket_frame(&enc).unwrap(), jwt);
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut enc = encode_auth_ticket_frame("aaa.bbb.ccc").unwrap();
        enc.push(0);
        assert_eq!(
            decode_auth_ticket_frame(&enc),
            Err(FrameError::TrailingBytes)
        );
    }

    #[test]
    fn rejects_oversize_payload() {
        let big = "x".repeat(MAX_TICKET_PAYLOAD_BYTES + 1);
        assert!(matches!(
            encode_auth_ticket_frame(&big),
            Err(FrameError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn allowed_prefix_p2() {
        assert_eq!(
            allowed_prefix("demo-room", "wirecap01abcdef").unwrap(),
            "alchemy/dev/room/demo-room/wirecap01abcdef/"
        );
    }

    #[test]
    fn protocols_require_pin() {
        assert_eq!(
            negotiate_protocols(&[WT_PROTOCOL_AUTH_HDR]),
            Err(WtCloseCode::ProtocolMismatch)
        );
        let n = negotiate_protocols(&[WT_PROTOCOL_PIN, WT_PROTOCOL_AUTH_HDR]).unwrap();
        assert!(n.auth_header_opt);
    }

    #[test]
    fn session_conflict_close_code_name() {
        assert_eq!(WtCloseCode::SessionConflict.as_str(), "session_conflict");
        assert_eq!(
            WtCloseCode::from_u32(WtCloseCode::SessionConflict.as_u32()),
            Some(WtCloseCode::SessionConflict)
        );
    }

    #[test]
    fn session_revoked_close_code_name() {
        assert_eq!(WtCloseCode::SessionRevoked.as_str(), "session_revoked");
        assert_eq!(
            WtCloseCode::from_u32(WtCloseCode::SessionRevoked.as_u32()),
            Some(WtCloseCode::SessionRevoked)
        );
    }

    #[test]
    fn lease_denied_close_code_name() {
        assert_eq!(WtCloseCode::LeaseDenied.as_str(), "lease_denied");
        assert_eq!(
            WtCloseCode::from_u32(WtCloseCode::LeaseDenied.as_u32()),
            Some(WtCloseCode::LeaseDenied)
        );
    }

    #[test]
    fn all_close_codes_roundtrip_names_and_u32() {
        // Unique names + u32 roundtrip. Adding a variant without updating ALL
        // is caught when consumers' exhaustive matches fail to compile.
        let mut names = std::collections::BTreeSet::new();
        let mut nums = std::collections::BTreeSet::new();
        for code in WtCloseCode::ALL {
            assert!(names.insert(code.as_str()), "duplicate name in ALL");
            assert!(nums.insert(code.as_u32()), "duplicate u32 in ALL");
            assert_eq!(WtCloseCode::from_str_name(code.as_str()), Some(code));
            assert_eq!(WtCloseCode::from_u32(code.as_u32()), Some(code));
        }
        assert_eq!(names.len(), WtCloseCode::ALL.len());
        assert!(WtCloseCode::from_str_name("udp_unreachable").is_none());
    }
}
