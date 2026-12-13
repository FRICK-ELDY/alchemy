//! x0159: client-core **execution** of protocol SpaceTransport / WT `protocols` (D11 / D17 / D19–D20).
//!
//! # Guarantees
//! - Kind numbers and carriage rules come only from [`alchemy_protocol::space_transport`]
//!   (no Web-only framing or private kind numbers in this crate).
//! - `protocols` negotiation uses [`alchemy_protocol::wt_control`] constants / helpers.
//! - [`PathLimits::max_datagram_size`] is path-negotiated (not a hard-coded wire MTU contract).
//! - Outbound Datagram writes that the backend silently drops are counted
//!   ([`DatagramDropCounter`]).
//! - Interest / gap → snapshot uses the same key-suffix contract as native Zenoh (`…/snapshot`).
//!
//! # Non-guarantees
//! - Live WebTransport / QUIC sockets (follow-up after x015a harness / browser shell B).
//! - Native `client/app` Zenoh full cutover (D20: optional later).
//! - Gateway reject UI copy ([x015e](../../../.workspace/roadmap/slices/x015e-web-guest-public-edge.md)).
//! - [`DatagramDropCounter`] / [`WtSpaceSession`] are `!Sync` (`Cell`); wasm single-thread /
//!   single-owner adapters only — do not share across threads via `Arc` without redesign.
//! - This module is the x0159 **execution API** (D20). The older [`crate::SpaceTransport`]
//!   pub/sub/query trait is unchanged; [`alchemy-web-guest`](../../web-guest) owns S0
//!   orchestration and routes gap→[`snapshot_key`] through `query` once a live adapter exists.

use core::cell::Cell;
use core::fmt;

use alchemy_protocol::space_transport::{
    assert_inbound_carriage, encode_space_frame, required_carriage, Carriage, CarriageError,
};
use alchemy_protocol::wt_control::{
    negotiate_protocols, NegotiatedProtocols, WtCloseCode, WT_PROTOCOL_AUTH_HDR, WT_PROTOCOL_PIN,
};

// Re-export protocol kinds / PathLimits so adapters never invent Web-only numbers or MTU constants.
pub use alchemy_protocol::space_transport::{
    echo_control_key, echo_datagram_key, frame_bus_key, input_bus_key, snapshot_bus_key,
    Carriage as WtCarriage, CarriageError as WtCarriageError, PathLimits,
    KIND_AUDIO as WT_KIND_AUDIO, KIND_CONTROL as WT_KIND_CONTROL,
    KIND_ECHO_CONTROL as WT_KIND_ECHO_CONTROL, KIND_ECHO_DATAGRAM as WT_KIND_ECHO_DATAGRAM,
    KIND_EDIT as WT_KIND_EDIT, KIND_FRAME_DELTA as WT_KIND_FRAME_DELTA,
    KIND_INPUT as WT_KIND_INPUT, KIND_LEASE_RENEW as WT_KIND_LEASE_RENEW,
    KIND_LEASE_RENEW_ACK as WT_KIND_LEASE_RENEW_ACK, KIND_SNAPSHOT_QUERY as WT_KIND_SNAPSHOT_QUERY,
    SNAPSHOT_KEY_SUFFIX as PROTOCOL_SNAPSHOT_KEY_SUFFIX,
};
pub use alchemy_protocol::wt_control::{
    NegotiatedProtocols as WtNegotiatedProtocols, WtCloseCode as WtProtocolCloseCode,
    WT_PROTOCOL_AUTH_HDR as WT_PROTO_AUTH_HDR, WT_PROTOCOL_PIN as WT_PROTO_PIN,
};

/// Counts Datagram writes that the backend reported as silently dropped / not sent.
///
/// Design §5.1: oversized or failed Datagram writes must not be ignored without detection.
/// Uses [`Cell`] — not `Sync`; keep on one owner / wasm main thread.
#[derive(Debug, Default)]
pub struct DatagramDropCounter {
    count: Cell<u64>,
}

impl DatagramDropCounter {
    pub const fn new() -> Self {
        Self {
            count: Cell::new(0),
        }
    }

    pub fn record_silent_drop(&self) {
        self.count.set(self.count.get().saturating_add(1));
    }

    pub fn get(&self) -> u64 {
        self.count.get()
    }

    pub fn reset(&self) {
        self.count.set(0);
    }
}

/// Client-side `protocols` offer list for WT session setup (D17).
///
/// Always includes [`WT_PROTOCOL_PIN`]. Optionally offers header-auth optimization.
pub fn offer_protocols(want_auth_header: bool) -> Vec<&'static str> {
    if want_auth_header {
        vec![WT_PROTOCOL_PIN, WT_PROTOCOL_AUTH_HDR]
    } else {
        vec![WT_PROTOCOL_PIN]
    }
}

/// Negotiate offered `protocols` against the protocol pin (same helper Gateway uses).
pub fn negotiate_wt_protocols(offered: &[&str]) -> Result<NegotiatedProtocols, WtCloseCode> {
    negotiate_protocols(offered)
}

/// Zenoh key suffix for Room snapshot queryable (native x0024 / x00c6; Web D13).
///
/// Full key: `{allowed_prefix}snapshot` — Gateway must relay the existing queryable;
/// do not invent a Gateway-only AoI or put live snapshot on assets-server.
/// Same string as [`alchemy_protocol::space_transport::SNAPSHOT_KEY_SUFFIX`].
pub const SNAPSHOT_KEY_SUFFIX: &str = alchemy_protocol::space_transport::SNAPSHOT_KEY_SUFFIX;

/// Build `{allowed_prefix}snapshot` (prefix must already end with `/`).
pub fn snapshot_key(allowed_prefix: &str) -> String {
    snapshot_bus_key(allowed_prefix)
}

/// Call-contract for gap / Interest-enter resync (same shape as native SpaceTransport `query`).
///
/// When Datagram `frame_delta` seq gaps (or Interest enter), callers request a Room snapshot
/// via [`SpaceTransport::query`](crate::SpaceTransport::query) on [`snapshot_key`], not a
/// new Web-only control dialect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotOnGapRequest<'a> {
    pub allowed_prefix: &'a str,
    /// Opaque application payload (often empty for a full pose snapshot).
    pub query_payload: &'a [u8],
}

impl<'a> SnapshotOnGapRequest<'a> {
    pub fn key_expr(&self) -> String {
        snapshot_key(self.allowed_prefix)
    }
}

/// Outcome of planning an outbound space frame before touching the socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundPlan {
    pub kind: u16,
    pub carriage: Carriage,
    pub frame: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WtSpaceError {
    Carriage(CarriageError),
    Frame(String),
    Backend(String),
    /// Backend accepted the call but did not send the Datagram (silent drop path).
    DatagramSilentDrop,
}

impl fmt::Display for WtSpaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Carriage(e) => write!(f, "carriage: {e}"),
            Self::Frame(e) => write!(f, "frame: {e}"),
            Self::Backend(e) => write!(f, "backend: {e}"),
            Self::DatagramSilentDrop => write!(f, "datagram_silent_drop"),
        }
    }
}

impl std::error::Error for WtSpaceError {}

impl From<CarriageError> for WtSpaceError {
    fn from(value: CarriageError) -> Self {
        Self::Carriage(value)
    }
}

/// Encode + select carriage for an outbound kind/payload (protocol SSoT).
pub fn plan_outbound(
    kind: u16,
    payload: &[u8],
    limits: PathLimits,
) -> Result<OutboundPlan, WtSpaceError> {
    let carriage = required_carriage(kind, payload.len(), limits.max_datagram_size)?;
    let frame =
        encode_space_frame(kind, payload).map_err(|e| WtSpaceError::Frame(e.to_string()))?;
    Ok(OutboundPlan {
        kind,
        carriage,
        frame,
    })
}

/// Assert inbound bytes arrived on the carriage required by protocol.
pub fn check_inbound(
    kind: u16,
    payload_len: usize,
    limits: PathLimits,
    observed: Carriage,
) -> Result<(), WtSpaceError> {
    assert_inbound_carriage(kind, payload_len, limits.max_datagram_size, observed)?;
    Ok(())
}

/// Backend that actually writes bytes on a chosen carriage (test double or wasm adapter).
pub trait CarriageSink {
    /// Returns `Ok(true)` if the Datagram was queued/sent; `Ok(false)` if silently dropped.
    fn write_datagram(&mut self, bytes: &[u8]) -> Result<bool, WtSpaceError>;
    fn write_control_stream(&mut self, bytes: &[u8]) -> Result<(), WtSpaceError>;
    fn write_edit_stream(&mut self, bytes: &[u8]) -> Result<(), WtSpaceError>;
    fn write_uni_stream(&mut self, bytes: &[u8]) -> Result<(), WtSpaceError>;
}

/// Executes protocol carriage rules against a [`CarriageSink`].
pub struct WtSpaceSession<S> {
    limits: PathLimits,
    sink: S,
    datagram_drops: DatagramDropCounter,
}

impl<S> WtSpaceSession<S> {
    pub fn new(limits: PathLimits, sink: S) -> Self {
        Self {
            limits,
            sink,
            datagram_drops: DatagramDropCounter::new(),
        }
    }

    pub fn limits(&self) -> PathLimits {
        self.limits
    }

    /// Replace path limits when the transport renegotiates `maxDatagramSize`.
    pub fn set_limits(&mut self, limits: PathLimits) {
        self.limits = limits;
    }

    pub fn datagram_silent_drops(&self) -> u64 {
        self.datagram_drops.get()
    }

    pub fn sink_mut(&mut self) -> &mut S {
        &mut self.sink
    }
}

impl<S: CarriageSink> WtSpaceSession<S> {
    /// Plan + write one space frame. Datagram silent drops increment the counter and err.
    pub fn send(&mut self, kind: u16, payload: &[u8]) -> Result<Carriage, WtSpaceError> {
        let plan = plan_outbound(kind, payload, self.limits)?;
        match plan.carriage {
            Carriage::ControlStream => self.sink.write_control_stream(&plan.frame)?,
            Carriage::EditStream => self.sink.write_edit_stream(&plan.frame)?,
            Carriage::UniStream => self.sink.write_uni_stream(&plan.frame)?,
            Carriage::Datagram => {
                let sent = self.sink.write_datagram(&plan.frame)?;
                if !sent {
                    self.datagram_drops.record_silent_drop();
                    return Err(WtSpaceError::DatagramSilentDrop);
                }
            }
        }
        Ok(plan.carriage)
    }

    pub fn accept_inbound(
        &self,
        kind: u16,
        payload_len: usize,
        observed: Carriage,
    ) -> Result<(), WtSpaceError> {
        check_inbound(kind, payload_len, self.limits, observed)
    }
}

/// In-memory sink for contract tests (records lane + optional Datagram silent-drop mode).
#[derive(Debug, Default)]
pub struct RecordingSink {
    pub control: Vec<Vec<u8>>,
    pub edit: Vec<Vec<u8>>,
    pub datagram: Vec<Vec<u8>>,
    pub uni: Vec<Vec<u8>>,
    /// When true, [`CarriageSink::write_datagram`] returns `Ok(false)`.
    pub silent_drop_datagram: bool,
}

impl CarriageSink for RecordingSink {
    fn write_datagram(&mut self, bytes: &[u8]) -> Result<bool, WtSpaceError> {
        if self.silent_drop_datagram {
            return Ok(false);
        }
        self.datagram.push(bytes.to_vec());
        Ok(true)
    }

    fn write_control_stream(&mut self, bytes: &[u8]) -> Result<(), WtSpaceError> {
        self.control.push(bytes.to_vec());
        Ok(())
    }

    fn write_edit_stream(&mut self, bytes: &[u8]) -> Result<(), WtSpaceError> {
        self.edit.push(bytes.to_vec());
        Ok(())
    }

    fn write_uni_stream(&mut self, bytes: &[u8]) -> Result<(), WtSpaceError> {
        self.uni.push(bytes.to_vec());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::space_transport::{
        assert_shared_carriage_vectors, decode_space_frame, Carriage, CarriageError, KIND_AUDIO,
        KIND_CONTROL, KIND_ECHO_CONTROL, KIND_ECHO_DATAGRAM, KIND_EDIT, KIND_FRAME_DELTA,
    };

    #[test]
    fn protocol_shared_carriage_vectors_pass() {
        assert_shared_carriage_vectors();
    }

    #[test]
    fn control_never_sent_as_datagram() {
        let mut session = WtSpaceSession::new(PathLimits::new(1200), RecordingSink::default());
        let carriage = session.send(KIND_CONTROL, b"hb").unwrap();
        assert_eq!(carriage, Carriage::ControlStream);
        assert_eq!(session.sink_mut().control.len(), 1);
        assert!(session.sink_mut().datagram.is_empty());
    }

    #[test]
    fn oversized_frame_delta_uses_uni_not_datagram() {
        let mut session = WtSpaceSession::new(PathLimits::new(32), RecordingSink::default());
        let payload = vec![0u8; 64];
        let carriage = session.send(KIND_FRAME_DELTA, &payload).unwrap();
        assert_eq!(carriage, Carriage::UniStream);
        assert_eq!(session.sink_mut().uni.len(), 1);
        assert!(session.sink_mut().datagram.is_empty());
    }

    #[test]
    fn rejects_control_inbound_on_datagram() {
        let session = WtSpaceSession::new(PathLimits::new(1200), RecordingSink::default());
        assert!(matches!(
            session.accept_inbound(KIND_CONTROL, 8, Carriage::Datagram),
            Err(WtSpaceError::Carriage(CarriageError::CarriageMismatch))
        ));
    }

    #[test]
    fn rejects_oversized_frame_delta_claimed_as_datagram() {
        let session = WtSpaceSession::new(PathLimits::new(32), RecordingSink::default());
        assert!(matches!(
            session.accept_inbound(KIND_FRAME_DELTA, 64, Carriage::Datagram),
            Err(WtSpaceError::Carriage(CarriageError::CarriageMismatch))
        ));
    }

    #[test]
    fn silent_datagram_drop_is_counted() {
        let sink = RecordingSink {
            silent_drop_datagram: true,
            ..Default::default()
        };
        let mut session = WtSpaceSession::new(PathLimits::new(1200), sink);
        let err = session.send(KIND_AUDIO, b"opus").unwrap_err();
        assert_eq!(err, WtSpaceError::DatagramSilentDrop);
        assert_eq!(session.datagram_silent_drops(), 1);
    }

    #[test]
    fn protocols_offer_and_negotiate() {
        let offer = offer_protocols(true);
        assert_eq!(offer, vec![WT_PROTOCOL_PIN, WT_PROTOCOL_AUTH_HDR]);
        let n = negotiate_wt_protocols(&offer).unwrap();
        assert!(n.auth_header_opt);
        assert_eq!(
            negotiate_wt_protocols(&[WT_PROTOCOL_AUTH_HDR]),
            Err(WtCloseCode::ProtocolMismatch)
        );
    }

    #[test]
    fn snapshot_on_gap_key_matches_native_suffix() {
        let req = SnapshotOnGapRequest {
            allowed_prefix: "alchemy/dev/room/r1/wirecap01abcdef/",
            query_payload: &[],
        };
        assert_eq!(
            req.key_expr(),
            "alchemy/dev/room/r1/wirecap01abcdef/snapshot"
        );
    }

    #[test]
    fn edit_and_control_do_not_share_lane() {
        let mut session = WtSpaceSession::new(PathLimits::new(1200), RecordingSink::default());
        session.send(KIND_CONTROL, b"c").unwrap();
        session.send(KIND_EDIT, b"e").unwrap();
        assert_eq!(session.sink_mut().control.len(), 1);
        assert_eq!(session.sink_mut().edit.len(), 1);
    }

    #[test]
    fn echo_kinds_follow_protocol() {
        let mut session = WtSpaceSession::new(PathLimits::new(1200), RecordingSink::default());
        session.send(KIND_ECHO_CONTROL, b"ping").unwrap();
        session.send(KIND_ECHO_DATAGRAM, b"pong").unwrap();
        let (k, p) = decode_space_frame(&session.sink_mut().control[0]).unwrap();
        assert_eq!(k, KIND_ECHO_CONTROL);
        assert_eq!(p, b"ping");
        let (k, p) = decode_space_frame(&session.sink_mut().datagram[0]).unwrap();
        assert_eq!(k, KIND_ECHO_DATAGRAM);
        assert_eq!(p, b"pong");
    }

    #[test]
    fn max_datagram_is_runtime_not_constant_contract() {
        let payload = vec![1u8; 100];
        let large = plan_outbound(KIND_FRAME_DELTA, &payload, PathLimits::new(1200)).unwrap();
        let small = plan_outbound(KIND_FRAME_DELTA, &payload, PathLimits::new(50)).unwrap();
        assert_eq!(large.carriage, Carriage::Datagram);
        assert_eq!(small.carriage, Carriage::UniStream);
    }
}
