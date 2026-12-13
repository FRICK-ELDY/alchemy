//! x0158 / x0159 / x015a: SpaceTransport **kind → carriage** contract (design §5.1 / D11 / D19).
//!
//! # Guarantees
//! - Kind numbers and required carriage live here (no Web-only dialect in Gateway/wasm).
//! - `control` / harness control-echo / [`KIND_SNAPSHOT_QUERY`] travel on a **dedicated Reliable
//!   Stream** (not Datagram).
//! - Datagram-lane kinds (`audio`, [`KIND_INPUT`], harness datagram-echo) travel as **Datagram**
//!   when **wire** size (`payload_len + SPACE_FRAME_HEADER_BYTES`) ≤ path `maxDatagramSize`;
//!   oversized signed `frame_delta` uses **one uni Stream** (never split across Datagrams).
//! - Narrow-join Zenoh key suffixes (`input` / `frame` / `snapshot`) and Echo harness suffixes
//!   under a P2 `allowed_prefix` are fixed here.
//! - Shared vectors under `testdata/space_transport/` (accept / mismatch / oversized) — consumers
//!   must **reference** them (no crate-local copy).
//!
//! # Non-guarantees
//! - Live WebTransport / Zenoh I/O (Gateway crate).
//! - Client execution adapters ([x0159](../../.workspace/roadmap/slices/x0159-web-space-transport-contract.md)
//!   lives in `client-core`; this module remains the SSoT).
//! - Full Moore Interest mesh, voice, edit bus, live browser E2E
//!   ([x015a](../../.workspace/roadmap/slices/x015a-web-guest-minimal-join.md) narrow slice only).
//!
//! Does **not** bump `PROTOCOL_PIN` — WT framing is not peer protobuf.

use serde::Deserialize;

use crate::wt_control::FrameError;

/// Post-auth control kind (HB / leave / version). Dedicated control Stream only.
pub const KIND_CONTROL: u16 = 0x0010;
/// Reliable edit stream (must not share the control Stream).
pub const KIND_EDIT: u16 = 0x0011;
/// Signed frame delta: one Datagram if **wire** ≤ maxDatagramSize, else one uni Stream (never split).
pub const KIND_FRAME_DELTA: u16 = 0x0012;
/// Audio: Datagram only when **wire** ≤ maxDatagramSize (no uni fallback).
pub const KIND_AUDIO: u16 = 0x0013;
/// Sealed Intent / input put (x015a). Datagram only when **wire** ≤ maxDatagramSize (no uni).
pub const KIND_INPUT: u16 = 0x0014;
/// Gap / enter resync request (x015a). Dedicated control Stream only; Gateway queries `…/snapshot`.
pub const KIND_SNAPSHOT_QUERY: u16 = 0x0015;
/// Lease renew request (x015d / D12). Dedicated control Stream only; see [`crate::wt_lease`].
pub const KIND_LEASE_RENEW: u16 = crate::wt_lease::KIND_LEASE_RENEW;
/// Lease renew ack (x015d / D12). Dedicated control Stream only; see [`crate::wt_lease`].
pub const KIND_LEASE_RENEW_ACK: u16 = crate::wt_lease::KIND_LEASE_RENEW_ACK;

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

/// Narrow-join Zenoh key suffix: sealed Intent put (x015a).
pub const INPUT_KEY_SUFFIX: &str = "input";
/// Narrow-join Zenoh key suffix: room frame (x015a; cell path is `{prefix}frame/cell/…`).
pub const FRAME_KEY_SUFFIX: &str = "frame";
/// Narrow-join Zenoh key suffix: snapshot queryable (x015a / D13).
pub const SNAPSHOT_KEY_SUFFIX: &str = "snapshot";

/// Header: kind (2) + payload_len (4) — same layout family as [`crate::wt_control`].
pub const SPACE_FRAME_HEADER_BYTES: usize = 6;

/// Max harness / control payload for Gateway Echo tests (not a wire MTU).
pub const MAX_SPACE_PAYLOAD_BYTES: usize = 65_536;

/// Path-negotiated Datagram ceiling (D11). Shared by Gateway and client-core.
///
/// `max_datagram_size` is the WebTransport **on-wire** `maxDatagramSize` (entire Datagram
/// including the 6-byte space-frame header). [`required_carriage`] compares
/// `payload_len + SPACE_FRAME_HEADER_BYTES` against this value. [`Default`] is a
/// **harness / unit-test** value only — not a wire MTU contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathLimits {
    pub max_datagram_size: usize,
}

impl PathLimits {
    pub const fn new(max_datagram_size: usize) -> Self {
        Self { max_datagram_size }
    }
}

impl Default for PathLimits {
    fn default() -> Self {
        Self {
            max_datagram_size: 1200,
        }
    }
}

/// How a kind must be carried on WebTransport (D11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carriage {
    /// Dedicated Reliable bidi/control Stream (`control`, `snapshot_query`, `echo/control`).
    ControlStream,
    /// Separate Reliable Stream for edits (not control).
    EditStream,
    /// One Datagram (entire frame wire size ≤ maxDatagramSize).
    Datagram,
    /// One unidirectional Stream (oversized [`KIND_FRAME_DELTA`] only; Echo datagram rejects).
    UniStream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarriageError {
    UnknownKind(u16),
    /// Kind requires Datagram but **wire** size (`len`) exceeds negotiated maxDatagramSize.
    DatagramTooLarge {
        /// On-wire length (`payload + SPACE_FRAME_HEADER_BYTES`), not bare payload.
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

/// On-wire Datagram size for a space frame (`kind` + `payload_len` + bytes).
pub fn space_frame_wire_len(payload_len: usize) -> Option<usize> {
    SPACE_FRAME_HEADER_BYTES.checked_add(payload_len)
}

/// Required carriage for `kind` given payload length and negotiated max Datagram size.
///
/// `max_datagram_size` is the path `maxDatagramSize` (entire Datagram). Datagram-lane
/// kinds compare [`space_frame_wire_len`] — not bare `payload_len` — so the 6-byte header
/// cannot push a "fits" decision over the API limit. `audio` / `input` / `echo_datagram`
/// never fall back to uni Stream (oversized → [`CarriageError::DatagramTooLarge`]); only
/// [`KIND_FRAME_DELTA`] uses uni Stream when wire size exceeds the Datagram ceiling.
pub fn required_carriage(
    kind: u16,
    payload_len: usize,
    max_datagram_size: usize,
) -> Result<Carriage, CarriageError> {
    match kind {
        KIND_CONTROL | KIND_SNAPSHOT_QUERY | KIND_LEASE_RENEW | KIND_LEASE_RENEW_ACK
        | KIND_ECHO_CONTROL => Ok(Carriage::ControlStream),
        KIND_EDIT => Ok(Carriage::EditStream),
        KIND_AUDIO | KIND_INPUT | KIND_ECHO_DATAGRAM => {
            let wire = space_frame_wire_len(payload_len).unwrap_or(usize::MAX);
            if wire > max_datagram_size {
                Err(CarriageError::DatagramTooLarge {
                    len: wire,
                    max_datagram: max_datagram_size,
                })
            } else {
                Ok(Carriage::Datagram)
            }
        }
        KIND_FRAME_DELTA => {
            let wire = space_frame_wire_len(payload_len).unwrap_or(usize::MAX);
            if wire <= max_datagram_size {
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

/// `{allowed_prefix}input` (prefix must already end with `/`).
///
/// Same suffix as [`crate::input_key`] under `alchemy/dev/room/{room}/{wire_cap}/`.
pub fn input_bus_key(allowed_prefix: &str) -> String {
    format!("{allowed_prefix}{INPUT_KEY_SUFFIX}")
}

/// `{allowed_prefix}frame`.
///
/// Same suffix as [`crate::frame_key`] under the P2 room prefix.
pub fn frame_bus_key(allowed_prefix: &str) -> String {
    format!("{allowed_prefix}{FRAME_KEY_SUFFIX}")
}

/// `{allowed_prefix}frame/cell/{segment}` using [`crate::format_cell_id_segment`].
///
/// Same cell path as [`crate::frame_cell_key`] when `allowed_prefix` is that room's P2 prefix.
pub fn frame_cell_bus_key(allowed_prefix: &str, cx: i32, cy: i32, cz: i32) -> String {
    format!(
        "{allowed_prefix}{FRAME_KEY_SUFFIX}/cell/{}",
        crate::format_cell_id_segment(cx, cy, cz)
    )
}

/// `{allowed_prefix}snapshot`.
///
/// Same suffix as [`crate::snapshot_key`] under the P2 room prefix.
pub fn snapshot_bus_key(allowed_prefix: &str) -> String {
    format!("{allowed_prefix}{SNAPSHOT_KEY_SUFFIX}")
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

fn carriage_from_name(name: &str) -> Option<Carriage> {
    match name {
        "control_stream" => Some(Carriage::ControlStream),
        "edit_stream" => Some(Carriage::EditStream),
        "datagram" => Some(Carriage::Datagram),
        "uni_stream" => Some(Carriage::UniStream),
        _ => None,
    }
}

fn carriage_error_name(err: CarriageError) -> &'static str {
    match err {
        CarriageError::UnknownKind(_) => "unknown_kind",
        CarriageError::DatagramTooLarge { .. } => "datagram_too_large",
        CarriageError::CarriageMismatch => "carriage_mismatch",
    }
}

#[derive(Debug, Deserialize)]
struct VectorFile {
    vectors: Vec<VectorEntry>,
}

#[derive(Debug, Deserialize)]
struct VectorEntry {
    id: String,
    kind: u16,
    payload_len: usize,
    max_datagram: usize,
    expect: String,
    #[serde(default)]
    carriage: Option<String>,
    #[serde(default)]
    observed: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// One entry from `testdata/space_transport/vectors.json` (Gateway / client-core consumers).
#[derive(Debug, Clone)]
pub struct SharedCarriageVector {
    pub id: String,
    pub kind: u16,
    pub payload_len: usize,
    pub max_datagram: usize,
    pub expect_accept: bool,
    pub expect_carriage: Option<Carriage>,
    pub observed: Option<Carriage>,
    pub reason: Option<String>,
}

/// Load shared carriage vectors (do **not** copy the JSON into other crates).
///
/// Named distinctly from [`crate::wt_ticket::load_shared_vectors`] (ticket claims).
pub fn load_shared_carriage_vectors() -> Vec<SharedCarriageVector> {
    let raw = include_str!("../testdata/space_transport/vectors.json");
    let file: VectorFile = serde_json::from_str(raw).expect("space_transport vectors.json parse");
    file.vectors
        .into_iter()
        .map(|v| {
            let expect_accept = match v.expect.as_str() {
                "accept" => true,
                "reject" => false,
                other => panic!("vector {}: expect must be accept|reject, got {other}", v.id),
            };
            let expect_carriage = v.carriage.as_deref().map(|n| {
                carriage_from_name(n).unwrap_or_else(|| panic!("vector {} bad carriage", v.id))
            });
            let observed = v.observed.as_deref().map(|n| {
                carriage_from_name(n).unwrap_or_else(|| panic!("vector {} bad observed", v.id))
            });
            SharedCarriageVector {
                id: v.id,
                kind: v.kind,
                payload_len: v.payload_len,
                max_datagram: v.max_datagram,
                expect_accept,
                expect_carriage,
                observed,
                reason: v.reason,
            }
        })
        .collect()
}

/// Load and assert every entry in `testdata/space_transport/vectors.json`.
pub fn assert_shared_carriage_vectors() {
    for v in load_shared_carriage_vectors() {
        if let Some(observed) = v.observed {
            let result = assert_inbound_carriage(v.kind, v.payload_len, v.max_datagram, observed);
            if v.expect_accept {
                assert!(
                    result.is_ok(),
                    "vector {} expected accept, got {:?}",
                    v.id,
                    result
                );
                if let Some(want) = v.expect_carriage {
                    assert_eq!(
                        required_carriage(v.kind, v.payload_len, v.max_datagram).unwrap(),
                        want,
                        "vector {} carriage",
                        v.id
                    );
                }
            } else {
                let reason = v.reason.as_deref().expect("reject vector needs reason");
                match result {
                    Err(e) => assert_eq!(
                        carriage_error_name(e),
                        reason,
                        "vector {} reason mismatch",
                        v.id
                    ),
                    Ok(()) => panic!("vector {} expected reject({})", v.id, reason),
                }
            }
            continue;
        }

        let result = required_carriage(v.kind, v.payload_len, v.max_datagram);
        if v.expect_accept {
            let got = result.unwrap_or_else(|e| panic!("vector {} expected accept, got {e}", v.id));
            let want = v
                .expect_carriage
                .unwrap_or_else(|| panic!("accept vector {} needs carriage", v.id));
            assert_eq!(got, want, "vector {} carriage", v.id);
        } else {
            let reason = v.reason.as_deref().expect("reject vector needs reason");
            match result {
                Err(e) => assert_eq!(
                    carriage_error_name(e),
                    reason,
                    "vector {} reason mismatch",
                    v.id
                ),
                Ok(c) => panic!("vector {} expected reject({}), got {c:?}", v.id, reason),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_carriage_vectors() {
        assert_shared_carriage_vectors();
    }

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
        // wire = 1194 + 6 == 1200 → still Datagram; 1195 + 6 == 1201 → UniStream
        assert_eq!(
            required_carriage(KIND_FRAME_DELTA, 1194, 1200).unwrap(),
            Carriage::Datagram
        );
        assert_eq!(
            required_carriage(KIND_FRAME_DELTA, 1195, 1200).unwrap(),
            Carriage::UniStream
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
    fn narrow_join_keys_match_native_room_keys() {
        let room = "r1";
        let cap = "wirecap01abcdef";
        let p = format!("alchemy/dev/room/{room}/{cap}/");
        assert_eq!(input_bus_key(&p), crate::input_key(room, cap));
        assert_eq!(frame_bus_key(&p), crate::frame_key(room, cap));
        assert_eq!(
            frame_cell_bus_key(&p, 0, 0, 0),
            crate::frame_cell_key(room, cap, 0, 0, 0)
        );
        assert_eq!(snapshot_bus_key(&p), crate::snapshot_key(room, cap));
    }

    #[test]
    fn input_rejects_oversized_like_audio() {
        assert!(matches!(
            required_carriage(KIND_INPUT, 2000, 1200),
            Err(CarriageError::DatagramTooLarge { .. })
        ));
        assert_eq!(
            required_carriage(KIND_INPUT, 100, 1200).unwrap(),
            Carriage::Datagram
        );
    }

    #[test]
    fn snapshot_query_is_control_stream_only() {
        assert_eq!(
            required_carriage(KIND_SNAPSHOT_QUERY, 0, 1200).unwrap(),
            Carriage::ControlStream
        );
        assert_eq!(
            assert_inbound_carriage(KIND_SNAPSHOT_QUERY, 0, 1200, Carriage::Datagram),
            Err(CarriageError::CarriageMismatch)
        );
    }

    #[test]
    fn space_frame_roundtrip() {
        let enc = encode_space_frame(KIND_ECHO_CONTROL, b"ping").unwrap();
        let (k, p) = decode_space_frame(&enc).unwrap();
        assert_eq!(k, KIND_ECHO_CONTROL);
        assert_eq!(p, b"ping");
    }

    #[test]
    fn kind_constants_match_design_hex() {
        assert_eq!(KIND_CONTROL, 0x0010);
        assert_eq!(KIND_EDIT, 0x0011);
        assert_eq!(KIND_FRAME_DELTA, 0x0012);
        assert_eq!(KIND_AUDIO, 0x0013);
        assert_eq!(KIND_INPUT, 0x0014);
        assert_eq!(KIND_SNAPSHOT_QUERY, 0x0015);
        assert_eq!(KIND_ECHO_CONTROL, 0x00E0);
        assert_eq!(KIND_ECHO_DATAGRAM, 0x00E1);
        assert_eq!(SPACE_FRAME_HEADER_BYTES, 6);
    }
}
