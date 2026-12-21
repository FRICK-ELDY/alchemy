//! AEAD wire put/open and signed InputEvent helpers for `e2e-probe`.

use std::time::{SystemTime, UNIX_EPOCH};

use alchemy_protocol::decode_limits::MAX_FRAME_BYTES;
use alchemy_protocol::frame_delta::{
    decode_frame_delta_payload_checked, FrameDelta, FRAME_DELTA_DOMAIN, FRAME_DELTA_HEADER_LEN,
    FRAME_DELTA_SIG_LEN,
};
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{public_key_bytes, sign_input, SigningKey};
use alchemy_protocol::{
    user_root_entity_last, InputEvent, Message, SceneManifest, USER_ROOT_ENTITY_FIRST,
};
use anyhow::{anyhow, bail, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

pub(crate) fn client_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn put_input(
    session: &zenoh::Session,
    key: &str,
    room_id: &str,
    room_key: &[u8],
    event: &InputEvent,
) -> Result<()> {
    let env = wire_aead::seal(
        room_key,
        room_id,
        0,
        AeadKind::Input,
        &event.encode_to_vec(),
    )
    .map_err(|e| anyhow!("AEAD seal input: {e}"))?;
    // x0077: stamp so host bind rate keys off this session's ZenohId.
    session
        .put(key, env)
        .timestamp(session.new_timestamp())
        .wait()
        .map_err(|e| anyhow!("zenoh put input: {e}"))?;
    Ok(())
}

/// Ceiling on `ZBytes::len` → copy → AEAD open (single check site for Frame / Snapshot).
pub(crate) fn open_zenoh_sample(
    room_id: &str,
    room_key: &[u8],
    kind: AeadKind,
    bytes: &ZBytes,
) -> Result<Vec<u8>> {
    wire_aead::check_aead_envelope_bytes(kind, bytes.len())
        .map_err(|e| anyhow!("{kind:?} envelope: {e}"))?;
    let envelope = bytes.to_bytes();
    wire_aead::open(room_key, room_id, 0, kind, envelope.as_ref())
        .map_err(|e| anyhow!("AEAD open {kind:?}: {e}"))
}

pub(crate) fn put_raw(session: &zenoh::Session, key: &str, bytes: Vec<u8>) -> Result<()> {
    session
        .put(key, bytes)
        .wait()
        .map_err(|e| anyhow!("zenoh put raw on {key}: {e}"))?;
    Ok(())
}

/// Case A: plaintext Manifest bytes (no Room AEAD) — guest must fail at AEAD open.
pub(crate) fn put_manifest_plaintext(
    session: &zenoh::Session,
    key: &str,
    manifest: &SceneManifest,
) -> Result<()> {
    put_raw(session, key, manifest.encode_to_vec())
}

/// Case B / host-shaped: seal Manifest plaintext with the room's key + Manifest AAD.
pub(crate) fn put_manifest_aead(
    session: &zenoh::Session,
    key: &str,
    room_id: &str,
    room_key: &[u8],
    manifest: &SceneManifest,
) -> Result<()> {
    put_manifest_aead_bytes(session, key, room_id, room_key, &manifest.encode_to_vec())
}

pub(crate) fn put_manifest_aead_bytes(
    session: &zenoh::Session,
    key: &str,
    room_id: &str,
    room_key: &[u8],
    plaintext: &[u8],
) -> Result<()> {
    let env = wire_aead::seal(room_key, room_id, 0, AeadKind::Manifest, plaintext)
        .map_err(|e| anyhow!("AEAD seal manifest: {e}"))?;
    put_raw(session, key, env)
}

pub(crate) fn move_input(key: &SigningKey, room_token: Option<&str>, seq: u64) -> InputEvent {
    let mut event = InputEvent {
        room_token: room_token.unwrap_or("").to_string(),
        client_time_ms: client_time_ms(),
        move_x: 0.1,
        move_y: 0.0,
        move_z: 0.0,
        buttons: 0,
        grab_entity_id: 0,
        aim_x: 0.0,
        aim_y: 1.6,
        aim_z: 0.0,
        leave: false,
        session_pub: public_key_bytes(key),
        intent_seq: seq,
        intent_sig: vec![],
        ..Default::default()
    };
    sign_input(key, &mut event);
    event
}

/// Structural + size + domain + Verifier check for a 30Hz FlatBuffers `FrameDelta` envelope
/// (signature verification against `host_pub` is covered by `trust-probe` and `protocol` tests).
pub(crate) fn decode_frame_delta_envelope(payload: &[u8]) -> Result<FrameDelta<'_>> {
    if payload.len() < FRAME_DELTA_HEADER_LEN {
        bail!(
            "FrameDelta envelope too short: {} < {FRAME_DELTA_HEADER_LEN}",
            payload.len()
        );
    }
    if payload.len() > MAX_FRAME_BYTES {
        bail!(
            "FrameDelta envelope too large: {} > {MAX_FRAME_BYTES}",
            payload.len()
        );
    }
    if &payload[FRAME_DELTA_SIG_LEN..FRAME_DELTA_HEADER_LEN] != FRAME_DELTA_DOMAIN.as_slice() {
        bail!("FrameDelta invalid domain header");
    }
    decode_frame_delta_payload_checked(&payload[FRAME_DELTA_HEADER_LEN..])
        .map_err(|e| anyhow!("FrameDelta decode failed: {e}"))
}

pub(crate) fn frame_delta_has_user_root(delta: &FrameDelta<'_>) -> bool {
    let last = user_root_entity_last();
    delta.upserts().is_some_and(|u| {
        u.iter()
            .any(|e| (USER_ROOT_ENTITY_FIRST..=last).contains(&e.id()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::frame_delta::test_vector;

    #[test]
    fn decode_frame_delta_envelope_accepts_valid_and_rejects_malformed() {
        let valid = test_vector::encode_full_envelope().unwrap_or_else(|e| panic!("encode: {e}"));
        let delta =
            decode_frame_delta_envelope(&valid).unwrap_or_else(|e| panic!("decode valid: {e}"));
        assert_eq!(delta.tick(), 42);

        assert!(decode_frame_delta_envelope(&valid[..FRAME_DELTA_HEADER_LEN - 1]).is_err());

        let mut bad_domain = valid.clone();
        bad_domain[FRAME_DELTA_SIG_LEN] ^= 0xFF;
        assert!(decode_frame_delta_envelope(&bad_domain).is_err());

        let mut bad_fb = vec![0u8; FRAME_DELTA_HEADER_LEN + 16];
        bad_fb[FRAME_DELTA_SIG_LEN..FRAME_DELTA_HEADER_LEN].copy_from_slice(&FRAME_DELTA_DOMAIN);
        assert!(decode_frame_delta_envelope(&bad_fb).is_err());

        let too_large = vec![0u8; MAX_FRAME_BYTES + 1];
        assert!(decode_frame_delta_envelope(&too_large).is_err());

        let legacy_pb = alchemy_protocol::RenderFrame {
            tick: 1,
            ..Default::default()
        }
        .encode_to_vec();
        assert!(decode_frame_delta_envelope(&legacy_pb).is_err());
    }
}
