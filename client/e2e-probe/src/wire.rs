//! AEAD wire put/open and signed InputEvent helpers for `e2e-probe`.

use std::time::{SystemTime, UNIX_EPOCH};

use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{public_key_bytes, sign_input, SigningKey};
use alchemy_protocol::{
    user_root_entity_last, InputEvent, Message, RenderFrame, SceneManifest, USER_ROOT_ENTITY_FIRST,
};
use anyhow::{anyhow, Result};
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

pub(crate) fn frame_has_user_root(frame: &RenderFrame) -> bool {
    let last = user_root_entity_last();
    frame
        .upserts
        .iter()
        .any(|e| (USER_ROOT_ENTITY_FIRST..=last).contains(&e.id))
}
