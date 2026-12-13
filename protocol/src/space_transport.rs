//! x0158 / x0159: SpaceTransport **kind → carriage** contract (design §5.1 / D11 / D19).
//!
//! # Guarantees
//! - Kind numbers and required carriage live here (no Web-only dialect in Gateway/wasm).
//! - `control` / harness control-echo travel on a **dedicated Reliable Stream** (not Datagram).
//! - Datagram-lane kinds (`audio`, harness datagram-echo) travel as **Datagram** when
//!   `payload_len ≤ max_datagram_size`; oversized signed `frame_delta` uses **one uni Stream**
//!   (never split across multiple Datagrams).
//! - Echo harness key suffixes under a P2 `allowed_prefix` are fixed for Gateway tests.
//!
//! # Non-guarantees
//! - Live WebTransport / Zenoh I/O (Gateway crate).
//! - Client `SpaceTransport` trait execution ([x0159](../../.workspace/roadmap/slices/x0159-web-space-transport-contract.md)).
//! - Production Intent/Frame semantics ([x015a](../../.workspace/roadmap/slices/x015a-web-guest-minimal-join.md)).
//!
//! Does **not** bump `PROTOCOL_PIN` — WT framing is not peer protobuf.

use crate::wt_control::FrameError;

/// Post-auth control kind (lease / HB / leave / version). Dedicated control Stream only.
pub const KIND_CONTROL: u16 = 0x0010;
/// Reliable edit stream (must not share the control Stream).
pub const KIND_EDIT: u16 = 0x0011;
/// Signed frame delta: one Datagram if ≤ maxDatagramSize, else one uni Stream (never split).
pub const KIND_FRAME_DELTA: u16 = 0x0012;
/// Audio: Datagram (MTU / maxDatagramSize).
pub const KIND_AUDIO: u16 = 0x0013;

/// Harness-only: Echo payload that **must** ride the control Stream (x0158).
pub const KIND_ECHO_CONTROL: u16 = 0x00E0;
/// Harness-only: Echo payload that **must** ride Datagram (x0158).
///
/// Oversized payloads are rejected ([`CarriageError::DatagramTooLarge`]); unlike
/// [`KIND_FRAME_DELTA`], Echo does **not** fall back to uni Stream.
pub const KIND_ECHO_DATAGRAM: u16 = 0x00E1;

/// Zenoh key suffix for control-lane Echo under `allowed_prefix`.
pub const ECHO_CONTROL_KEY_SUFFIX: &str = "echo/control";
/// Zenoh key suffix for datagram-lane Echo under `allowed_prefix`.
pub const ECHO_DATAGRAM_KEY_SUFFIX: &str = "echo/datagram";

/// Header: kind (2) + payload_len (4) — same layout family as [`crate::wt_control`].
pub const SPACE_FRAME_HEADER_BYTES: usize = 6;

/// Max harness / control payload for Gateway Echo tests (not a wire MTU).
pub const MAX_SPACE_PAYLOAD_BYTES: usize = 65_536;

/// How a kind must be carried on WebTransport (D11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carriage {
    /// Dedicated Reliable bidi/control Stream (`control`, `echo/control`).
    ControlStream,
    /// Separate Reliable Stream for edits (not control).
    EditStream,
    /// One Datagram (≤ maxDatagramSize).
    Datagram,
    /// One unidirectional Stream (oversized [`KIND_FRAME_DELTA`] only; Echo datagram rejects).
    UniStream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarriageError {
    UnknownKind(u16),
    /// Kind requires Datagram but payload exceeds negotiated maxDatagramSize.
    DatagramTooLarge {
        len: usize,
        max_datagram: usize,
    },
    /// Kind must not be sent on this carriage (e.g. control on Datagram).
    CarriageMismatch,
}

impl std::fmt::Display for CarriageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownKind(k) => write!(f, "unknown_kind={k}"),
            Self::DatagramTooLarge { len, max_datagram } => {
                write!(f, "datagram_too_large len={len} max={max_datagram}")
            }
            Self::CarriageMismatch => write!(f, "carriage_mismatch"),
        }
    }
}

impl std::error::Error for CarriageError {}

/// Required carriage for `kind` given payload length and negotiated max Datagram size.
///
/// `max_datagram_size` must come from the path (not a Gateway hard-coded constant).
pub fn required_carriage(
    kind: u16,
    payload_len: usize,
    max_datagram_size: usize,
) -> Result<Carriage, CarriageError> {
    match kind {
        KIND_CONTROL | KIND_ECHO_CONTROL => Ok(Carriage::ControlStream),
        KIND_EDIT => Ok(Carriage::EditStream),
        KIND_AUDIO | KIND_ECHO_DATAGRAM => {
            if payload_len > max_datagram_size {
                Err(CarriageError::DatagramTooLarge {
                    len: payload_len,
                    max_datagram: max_datagram_size,
                })
            } else {
                Ok(Carriage::Datagram)
            }
        }
        KIND_FRAME_DELTA => {
            if payload_len <= max_datagram_size {
                Ok(Carriage::Datagram)
            } else {
                Ok(Carriage::UniStream)
            }
        }
        other => Err(CarriageError::UnknownKind(other)),
    }
}

/// Assert inbound bytes arrived on the carriage required for their kind.
pub fn assert_inbound_carriage(
    kind: u16,
    payload_len: usize,
    max_datagram_size: usize,
    observed: Carriage,
) -> Result<(), CarriageError> {
    let need = required_carriage(kind, payload_len, max_datagram_size)?;
    if need != observed {
        return Err(CarriageError::CarriageMismatch);
    }
    Ok(())
}

/// `{allowed_prefix}echo/control` (prefix must already end with `/`).
pub fn echo_control_key(allowed_prefix: &str) -> String {
    format!("{allowed_prefix}{ECHO_CONTROL_KEY_SUFFIX}")
}

/// `{allowed_prefix}echo/datagram`.
pub fn echo_datagram_key(allowed_prefix: &str) -> String {
    format!("{allowed_prefix}{ECHO_DATAGRAM_KEY_SUFFIX}")
}

/// Encode `kind` + payload (u16 BE + u32 BE + bytes).
pub fn encode_space_frame(kind: u16, payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if payload.len() > MAX_SPACE_PAYLOAD_BYTES {
        return Err(FrameError::PayloadTooLarge { len: payload.len() });
    }
    let mut out = Vec::with_capacity(SPACE_FRAME_HEADER_BYTES + payload.len());
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decode a complete space frame; returns `(kind, payload)`.
pub fn decode_space_frame(buf: &[u8]) -> Result<(u16, &[u8]), FrameError> {
    if buf.len() < SPACE_FRAME_HEADER_BYTES {
        return Err(FrameError::Truncated);
    }
    let kind = u16::from_be_bytes([buf[0], buf[1]]);
    let len = u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]) as usize;
    if len > MAX_SPACE_PAYLOAD_BYTES {
        return Err(FrameError::PayloadTooLarge { len });
    }
    let total = SPACE_FRAME_HEADER_BYTES + len;
    if buf.len() < total {
        return Err(FrameError::Truncated);
    }
    if buf.len() > total {
        return Err(FrameError::TrailingBytes);
    }
    Ok((kind, &buf[SPACE_FRAME_HEADER_BYTES..total]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_never_datagram() {
        assert_eq!(
            required_carriage(KIND_CONTROL, 8, 1200).unwrap(),
            Carriage::ControlStream
        );
        assert_eq!(
            assert_inbound_carriage(KIND_ECHO_CONTROL, 4, 1200, Carriage::Datagram),
            Err(CarriageError::CarriageMismatch)
        );
    }

    #[test]
    fn datagram_echo_rejects_oversized() {
        assert!(matches!(
            required_carriage(KIND_ECHO_DATAGRAM, 2000, 1200),
            Err(CarriageError::DatagramTooLarge { .. })
        ));
    }

    #[test]
    fn frame_delta_splits_to_uni_when_large() {
        assert_eq!(
            required_carriage(KIND_FRAME_DELTA, 100, 1200).unwrap(),
            Carriage::Datagram
        );
        assert_eq!(
            required_carriage(KIND_FRAME_DELTA, 2000, 1200).unwrap(),
            Carriage::UniStream
        );
    }

    #[test]
    fn echo_keys_under_prefix() {
        let p = "alchemy/dev/room/r1/wirecap01abcdef/";
        assert_eq!(echo_control_key(p), format!("{p}echo/control"));
        assert_eq!(echo_datagram_key(p), format!("{p}echo/datagram"));
    }

    #[test]
    fn space_frame_roundtrip() {
        let enc = encode_space_frame(KIND_ECHO_CONTROL, b"ping").unwrap();
        let (k, p) = decode_space_frame(&enc).unwrap();
        assert_eq!(k, KIND_ECHO_CONTROL);
        assert_eq!(p, b"ping");
    }
}
