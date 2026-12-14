//! x0158 / x0159 / x015a: SpaceTransport **kind → carriage** contract (design §5.1 / D11 / D19).
//!
//! # Guarantees
//! - Kind numbers and required carriage live here (no Web-only dialect in Gateway/wasm).
//! - Control, lease, room queries, input bind and join-ready travel on the dedicated reliable
//!   control Stream (not Datagram). The auth ticket must be sent alone; new guests wait for
//!   [`KIND_JOIN_READY`] before sending post-auth traffic.
//! - Datagram-lane kinds (`audio`, [`KIND_INPUT`], harness datagram-echo) travel as **Datagram**
//!   when **wire** size (`payload_len + SPACE_FRAME_HEADER_BYTES`) ≤ path `maxDatagramSize`;
//!   oversized signed `frame_delta` uses **one uni Stream** (never split across Datagrams).
//! - Narrow-join Zenoh key suffixes (`input` / `frame` / `snapshot` / `manifest`) and Echo suffixes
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

use crate::wire_aead::{max_aead_envelope_bytes, AeadKind};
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
/// Empty Guest request for `…/manifest`; successful Gateway reply carries the sealed manifest.
pub const KIND_MANIFEST_QUERY: u16 = 0x0018;
/// Guest → Gateway reliable put of a sealed InputEvent to `…/input`; no control reply.
pub const KIND_INPUT_BIND: u16 = 0x0019;
/// Empty Gateway → Guest notification after ticket verification, allocate, bus and frame subscribe.
/// Does not acknowledge Host-side InputEvent bind or assert that a manifest is available.
pub const KIND_JOIN_READY: u16 = 0x001A;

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
/// Narrow-join Zenoh key suffix: native Host's cold-join manifest queryable.
pub const MANIFEST_KEY_SUFFIX: &str = "manifest";

/// Header: kind (2) + payload_len (4) — same layout family as [`crate::wt_control`].
pub const SPACE_FRAME_HEADER_BYTES: usize = 6;

/// Legacy ceiling for kinds without a more specific envelope limit (not a wire MTU).
pub const MAX_SPACE_PAYLOAD_BYTES: usize = 65_536;

/// Inclusive, per-kind space-frame payload limits, excluding the six-byte WT header.
/// Native room samples include AEAD overhead in addition to the plaintext decode limits.
pub const fn space_payload_limit(kind: u16) -> usize {
    match kind {
        KIND_FRAME_DELTA => max_aead_envelope_bytes(AeadKind::Frame),
        KIND_SNAPSHOT_QUERY => max_aead_envelope_bytes(AeadKind::Snapshot),
        KIND_MANIFEST_QUERY => max_aead_envelope_bytes(AeadKind::Manifest),
        KIND_INPUT_BIND => max_aead_envelope_bytes(AeadKind::Input),
        KIND_JOIN_READY => 0,
        _ => MAX_SPACE_PAYLOAD_BYTES,
    }
}

/// Guest control requests cannot allocate buffers sized for Gateway-only replies.
const fn guest_control_payload_limit(kind: u16) -> usize {
    match kind {
        KIND_MANIFEST_QUERY | KIND_JOIN_READY => 0,
        KIND_INPUT_BIND => space_payload_limit(kind),
        _ => MAX_SPACE_PAYLOAD_BYTES,
    }
}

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
    /// Dedicated reliable bidi/control Stream.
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
        | KIND_MANIFEST_QUERY | KIND_INPUT_BIND | KIND_JOIN_READY | KIND_ECHO_CONTROL => {
            Ok(Carriage::ControlStream)
        }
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

/// `{allowed_prefix}manifest`, the same key as [`crate::manifest_key`] under the P2 prefix.
pub fn manifest_bus_key(allowed_prefix: &str) -> String {
    format!("{allowed_prefix}{MANIFEST_KEY_SUFFIX}")
}

/// Encode `kind` + payload (u16 BE + u32 BE + bytes).
pub fn encode_space_frame(kind: u16, payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if payload.len() > space_payload_limit(kind) {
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
    let (kind, len) = space_frame_header(buf)?;
    let frame = bounded_frame_prefix(buf, len, space_payload_limit(kind))?;
    if buf.len() > frame.len() {
        return Err(FrameError::TrailingBytes);
    }
    Ok((kind, &frame[SPACE_FRAME_HEADER_BYTES..]))
}

/// Read a space-frame header and validate its declared length without waiting for the payload.
///
/// # Errors
/// Returns [`FrameError::Truncated`] until the header is complete, or
/// [`FrameError::PayloadTooLarge`] if the declared length exceeds its kind's ceiling.
pub fn decode_space_frame_header(buf: &[u8]) -> Result<(u16, usize), FrameError> {
    let (kind, len) = space_frame_header(buf)?;
    check_len(len, space_payload_limit(kind))?;
    Ok((kind, len))
}

/// Find the first complete frame on a post-auth Guest → Gateway control Stream, leaving any
/// following bytes untouched. The caller must still check carriage and kind/direction.
///
/// # Errors
/// Returns [`FrameError::Truncated`] when more bytes are needed, or
/// [`FrameError::PayloadTooLarge`] as soon as the header exceeds the request ceiling.
pub fn guest_control_frame_prefix(buf: &[u8]) -> Result<&[u8], FrameError> {
    let (kind, len) = space_frame_header(buf)?;
    bounded_frame_prefix(buf, len, guest_control_payload_limit(kind))
}

fn space_frame_header(buf: &[u8]) -> Result<(u16, usize), FrameError> {
    if buf.len() < SPACE_FRAME_HEADER_BYTES {
        return Err(FrameError::Truncated);
    }
    let kind = u16::from_be_bytes([buf[0], buf[1]]);
    let len = u32::from_be_bytes([buf[2], buf[3], buf[4], buf[5]]) as usize;
    Ok((kind, len))
}

fn check_len(len: usize, limit: usize) -> Result<(), FrameError> {
    if len > limit {
        return Err(FrameError::PayloadTooLarge { len });
    }
    Ok(())
}

fn bounded_frame_prefix(buf: &[u8], len: usize, limit: usize) -> Result<&[u8], FrameError> {
    check_len(len, limit)?;
    buf.get(..SPACE_FRAME_HEADER_BYTES + len)
        .ok_or(FrameError::Truncated)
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
        assert_eq!(manifest_bus_key(&p), crate::manifest_key(room, cap));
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
    fn guest_control_prefix_accepts_split_and_coalesced_frames() {
        let frame = encode_space_frame(KIND_INPUT_BIND, &vec![7; 1600]).unwrap();
        for split in 0..frame.len() {
            assert_eq!(
                guest_control_frame_prefix(&frame[..split]),
                Err(FrameError::Truncated)
            );
        }
        let query = encode_space_frame(KIND_MANIFEST_QUERY, b"").unwrap();
        let mut combined = frame.clone();
        combined.extend_from_slice(&query);
        assert_eq!(guest_control_frame_prefix(&combined), Ok(frame.as_slice()));
        assert_eq!(
            guest_control_frame_prefix(&combined[frame.len()..]),
            Ok(query.as_slice())
        );
        assert_eq!(
            decode_space_frame(&combined),
            Err(FrameError::TrailingBytes)
        );

        // A near-limit legacy request and its successor can share a read. The ceiling
        // applies to each payload rather than the aggregate chunk.
        let snapshot =
            encode_space_frame(KIND_SNAPSHOT_QUERY, &vec![0; MAX_SPACE_PAYLOAD_BYTES]).unwrap();
        let mut combined = snapshot.clone();
        combined.extend_from_slice(&query);
        assert_eq!(
            guest_control_frame_prefix(&combined),
            Ok(snapshot.as_slice())
        );
    }

    #[test]
    fn per_kind_limits_are_checked_before_waiting_for_a_body() {
        for (kind, max) in [
            (KIND_ECHO_CONTROL, MAX_SPACE_PAYLOAD_BYTES),
            (KIND_FRAME_DELTA, 262_184),
            (KIND_SNAPSHOT_QUERY, 262_184),
            (KIND_MANIFEST_QUERY, 1_048_616),
            (KIND_INPUT_BIND, 32_808),
            (KIND_JOIN_READY, 0),
        ] {
            let payload = vec![0; max];
            let encoded = encode_space_frame(kind, &payload).expect("inclusive limit");
            assert_eq!(
                decode_space_frame(&encoded).unwrap(),
                (kind, payload.as_slice())
            );
            let too_large = max + 1;
            let mut header = encoded[..SPACE_FRAME_HEADER_BYTES].to_vec();
            header[2..].copy_from_slice(&(too_large as u32).to_be_bytes());
            assert_eq!(
                decode_space_frame_header(&header),
                Err(FrameError::PayloadTooLarge { len: too_large })
            );
            assert_eq!(
                encode_space_frame(kind, &vec![0; too_large]),
                Err(FrameError::PayloadTooLarge { len: too_large })
            );
        }
        // These sizes are allowed on Gateway replies but must not enlarge the Guest parser.
        for (kind, len) in [(KIND_MANIFEST_QUERY, 1u32), (KIND_SNAPSHOT_QUERY, 65_537)] {
            let header = [kind.to_be_bytes().as_slice(), &len.to_be_bytes()].concat();
            assert!(decode_space_frame_header(&header).is_ok());
            assert_eq!(
                guest_control_frame_prefix(&header),
                Err(FrameError::PayloadTooLarge { len: len as usize })
            );
        }
    }

    #[test]
    fn native_messages_larger_than_legacy_cap_fit_room_envelopes() {
        use prost::Message as _;

        let frame = crate::RenderFrame {
            upserts: (1..=1400)
                .map(|id| crate::Entity {
                    id,
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                    qw: 1.0,
                    sx: 1.0,
                    sy: 1.0,
                    sz: 1.0,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let manifest = crate::SceneManifest {
            entries: (1..=1400)
                .map(|entity_id| crate::SceneEntry {
                    entity_id,
                    blake3: "1".repeat(64),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let frame = frame.encode_to_vec();
        let manifest = manifest.encode_to_vec();
        assert!(crate::decode_limits::decode_frame_checked(&frame).is_ok());
        assert!(crate::decode_limits::decode_manifest_checked(&manifest).is_ok());
        for (kind, aead, plaintext) in [
            (KIND_FRAME_DELTA, AeadKind::Frame, &frame),
            (KIND_SNAPSHOT_QUERY, AeadKind::Snapshot, &frame),
            (KIND_MANIFEST_QUERY, AeadKind::Manifest, &manifest),
        ] {
            let sealed = crate::wire_aead::seal(&[1; 32], "room", 1, aead, plaintext).unwrap();
            assert!(
                sealed.len() > MAX_SPACE_PAYLOAD_BYTES,
                "fixture kind {kind} below legacy cap"
            );
            let encoded = encode_space_frame(kind, &sealed).unwrap();
            assert_eq!(
                decode_space_frame(&encoded).unwrap(),
                (kind, sealed.as_slice())
            );
        }
    }

    #[test]
    fn kind_constants_match_design_hex() {
        assert_eq!(KIND_CONTROL, 0x0010);
        assert_eq!(KIND_EDIT, 0x0011);
        assert_eq!(KIND_FRAME_DELTA, 0x0012);
        assert_eq!(KIND_AUDIO, 0x0013);
        assert_eq!(KIND_INPUT, 0x0014);
        assert_eq!(KIND_SNAPSHOT_QUERY, 0x0015);
        assert_eq!(KIND_MANIFEST_QUERY, 0x0018);
        assert_eq!(KIND_INPUT_BIND, 0x0019);
        assert_eq!(KIND_JOIN_READY, 0x001A);
        assert_eq!(KIND_ECHO_CONTROL, 0x00E0);
        assert_eq!(KIND_ECHO_DATAGRAM, 0x00E1);
        assert_eq!(SPACE_FRAME_HEADER_BYTES, 6);
    }
}
