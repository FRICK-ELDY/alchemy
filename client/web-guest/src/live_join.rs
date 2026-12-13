//! x015f: live WebTransport join helpers (socket-free framing for browser / test adapters).
//!
//! # Guarantees
//! - Auth ticket bytes use [`alchemy_protocol::wt_control::encode_auth_ticket_frame`].
//! - Intent / snapshot / frame_delta kinds come from protocol SpaceTransport (via client-core).
//! - [`decode_inbound_space_frame`] rejects trailing bytes and returns kind + payload.
//!
//! # Non-guarantees
//! - Opening the OS / browser socket (callers use `wtransport` or `WebTransport`).
//! - Certificate hash UX / UDP diagnosis beyond [`crate::PublicEdgeReason`].

use alchemy_client_core::{
    check_inbound, PathLimits, WtCarriage, WT_KIND_FRAME_DELTA, WT_KIND_INPUT,
    WT_KIND_SNAPSHOT_QUERY,
};
use alchemy_protocol::space_transport::decode_space_frame;
use alchemy_protocol::wt_control::{encode_auth_ticket_frame, FrameError, WT_PROTOCOL_PIN};

use crate::JoinError;

/// Browser / client `protocols` offer for live WT (D17 pin).
pub fn live_protocol_offer() -> &'static [&'static str] {
    &[WT_PROTOCOL_PIN]
}

/// Compact JWT → control-stream auth ticket frame (1-RTT).
pub fn encode_connect_ticket_frame(wt_ticket_jwt: &str) -> Result<Vec<u8>, JoinError> {
    encode_auth_ticket_frame(wt_ticket_jwt).map_err(frame_err)
}

/// Encode a sealed Intent for Datagram carriage.
pub fn encode_intent_datagram(sealed_intent: &[u8]) -> Result<Vec<u8>, JoinError> {
    alchemy_protocol::space_transport::encode_space_frame(WT_KIND_INPUT, sealed_intent)
        .map_err(|e| JoinError::Space(e.to_string()))
}

/// Encode a snapshot query for the control Stream.
pub fn encode_snapshot_query(payload: &[u8]) -> Result<Vec<u8>, JoinError> {
    alchemy_protocol::space_transport::encode_space_frame(WT_KIND_SNAPSHOT_QUERY, payload)
        .map_err(|e| JoinError::Space(e.to_string()))
}

/// Decode one inbound space frame and assert carriage rules for `limits`.
pub fn decode_inbound_space_frame(
    bytes: &[u8],
    limits: PathLimits,
    on_datagram: bool,
) -> Result<(u16, Vec<u8>), JoinError> {
    let (kind, payload) = decode_space_frame(bytes).map_err(|e| JoinError::Space(e.to_string()))?;
    let carriage = if on_datagram {
        WtCarriage::Datagram
    } else {
        WtCarriage::ControlStream
    };
    check_inbound(kind, payload.len(), limits, carriage).map_err(JoinError::from)?;
    Ok((kind, payload.to_vec()))
}

/// True when inbound Datagram is a frame_delta sample.
pub fn is_frame_delta(kind: u16) -> bool {
    kind == WT_KIND_FRAME_DELTA
}

/// True when control-stream reply is a snapshot query response (same kind echo).
pub fn is_snapshot_reply(kind: u16) -> bool {
    kind == WT_KIND_SNAPSHOT_QUERY
}

fn frame_err(e: FrameError) -> JoinError {
    JoinError::Space(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::space_transport::encode_space_frame;

    #[test]
    fn ticket_and_intent_roundtrip_helpers() {
        let ticket = encode_connect_ticket_frame("a.b.c").unwrap();
        assert!(ticket.len() > 6);
        let intent = encode_intent_datagram(b"seal").unwrap();
        let (k, p) = decode_inbound_space_frame(&intent, PathLimits::default(), true).unwrap();
        assert_eq!(k, WT_KIND_INPUT);
        assert_eq!(p, b"seal");
        let snap = encode_snapshot_query(b"").unwrap();
        let (sk, _) = decode_inbound_space_frame(&snap, PathLimits::default(), false).unwrap();
        assert!(is_snapshot_reply(sk));
        let frame = encode_space_frame(WT_KIND_FRAME_DELTA, b"f").unwrap();
        let (fk, fp) = decode_inbound_space_frame(&frame, PathLimits::default(), true).unwrap();
        assert!(is_frame_delta(fk));
        assert_eq!(fp, b"f");
        assert!(!is_frame_delta(WT_KIND_INPUT));
        assert_eq!(live_protocol_offer(), &[WT_PROTOCOL_PIN]);
    }
}
