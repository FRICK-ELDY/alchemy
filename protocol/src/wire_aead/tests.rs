use super::*;

fn key() -> [u8; ROOM_KEY_LEN] {
    [0x42; ROOM_KEY_LEN]
}

#[test]
fn roundtrip_manifest() {
    let pt = b"hello-manifest";
    let env = seal(&key(), "local", 0, AeadKind::Manifest, pt).unwrap();
    assert!(env.len() >= AEAD_OVERHEAD + pt.len());
    let out = open(&key(), "local", 0, AeadKind::Manifest, &env).unwrap();
    assert_eq!(out, pt);
}

#[test]
fn roundtrip_inventory_spawn() {
    let pt = br#"{"session_pub":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","control_seq":1,"control_sig":"AA","blake3":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
    let env = seal(&key(), "local", 1, AeadKind::InventorySpawn, pt).unwrap();
    let out = open(&key(), "local", 1, AeadKind::InventorySpawn, &env).unwrap();
    assert_eq!(out, pt);
    let env2 = seal(&key(), "local", 1, AeadKind::InventoryDespawn, pt).unwrap();
    let out2 = open(&key(), "local", 1, AeadKind::InventoryDespawn, &env2).unwrap();
    assert_eq!(out2, pt);
    assert!(open(&key(), "local", 1, AeadKind::InventoryDespawn, &env).is_err());
    assert_eq!(
        open(&key(), "local", 1, AeadKind::Input, &env),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn roundtrip_edit_kinds_cross_reject() {
    let pt = b"edit-proposal-bytes";
    let env = seal(&key(), "local", 2, AeadKind::EditProposal, pt).unwrap();
    assert_eq!(
        open(&key(), "local", 2, AeadKind::EditProposal, &env).unwrap(),
        pt
    );
    assert_eq!(
        open(&key(), "local", 2, AeadKind::EditCommit, &env),
        Err(WireAeadError::CryptographicFailure)
    );
    assert_eq!(
        open(&key(), "local", 2, AeadKind::InventorySpawn, &env),
        Err(WireAeadError::CryptographicFailure)
    );
    let commit = seal(&key(), "local", 2, AeadKind::EditCommit, b"commit").unwrap();
    assert_eq!(
        open(&key(), "local", 2, AeadKind::EditProposal, &commit),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn wrong_room_id_fails() {
    let env = seal(&key(), "alpha", 0, AeadKind::Frame, b"pose").unwrap();
    assert_eq!(
        open(&key(), "beta", 0, AeadKind::Frame, &env),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn wrong_kind_fails() {
    let env = seal(&key(), "local", 0, AeadKind::Manifest, b"m").unwrap();
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Frame, &env),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn wrong_epoch_fails() {
    let env = seal(&key(), "local", 3, AeadKind::Frame, b"pose").unwrap();
    assert_eq!(
        open(&key(), "local", 2, AeadKind::Frame, &env),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn open_current_or_prev_accepts_prev() {
    let prev_key = [0x11u8; ROOM_KEY_LEN];
    let env = seal(&prev_key, "local", 4, AeadKind::Input, b"old").unwrap();
    let out = open_current_or_prev(
        &key(),
        5,
        Some((&prev_key, 4)),
        "local",
        AeadKind::Input,
        &env,
    )
    .unwrap();
    assert_eq!(out, b"old");
}

#[test]
fn visual_overrides_and_grab_correct_kinds_cross_reject() {
    let ov = seal(&key(), "local", 0, AeadKind::VisualOverrides, b"ov")
        .unwrap_or_else(|e| panic!("seal overrides: {e}"));
    assert_eq!(
        open(&key(), "local", 0, AeadKind::VisualOverrides, &ov)
            .unwrap_or_else(|e| panic!("open overrides: {e}")),
        b"ov"
    );
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Frame, &ov),
        Err(WireAeadError::CryptographicFailure)
    );
    let grab = seal(&key(), "local", 0, AeadKind::GrabCorrect, b"gc")
        .unwrap_or_else(|e| panic!("seal grab: {e}"));
    assert_eq!(
        open(&key(), "local", 0, AeadKind::GrabCorrect, &grab)
            .unwrap_or_else(|e| panic!("open grab: {e}")),
        b"gc"
    );
    assert_eq!(
        open(&key(), "local", 0, AeadKind::VisualOverrides, &grab),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn snapshot_not_frame_aad() {
    let env = seal(&key(), "local", 0, AeadKind::Snapshot, b"full").unwrap();
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Frame, &env),
        Err(WireAeadError::CryptographicFailure)
    );
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Snapshot, &env).unwrap(),
        b"full"
    );
}

#[test]
fn sim_state_not_snapshot_or_frame_aad() {
    let env = seal(&key(), "local", 0, AeadKind::SimState, b"sim").unwrap();
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Frame, &env),
        Err(WireAeadError::CryptographicFailure)
    );
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Snapshot, &env),
        Err(WireAeadError::CryptographicFailure)
    );
    assert_eq!(
        open(&key(), "local", 0, AeadKind::SimState, &env).unwrap(),
        b"sim"
    );
}

#[test]
fn tampered_tag_fails() {
    let mut env = seal(&key(), "local", 0, AeadKind::Input, b"intent").unwrap();
    let last = env.len() - 1;
    env[last] ^= 0xff;
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Input, &env),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn wrong_key_fails() {
    let env = seal(&key(), "local", 0, AeadKind::Presence, b"p").unwrap();
    let other = [0x11u8; ROOM_KEY_LEN];
    assert_eq!(
        open(&other, "local", 0, AeadKind::Presence, &env),
        Err(WireAeadError::CryptographicFailure)
    );
}

#[test]
fn short_envelope_fails() {
    assert_eq!(
        open(&key(), "local", 0, AeadKind::Frame, &[0u8; 10]),
        Err(WireAeadError::CiphertextTooShort(10))
    );
}

#[test]
fn room_key_b64_roundtrip() {
    let raw = key();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
    assert_eq!(decode_room_key_b64(&b64).unwrap(), raw);
}
