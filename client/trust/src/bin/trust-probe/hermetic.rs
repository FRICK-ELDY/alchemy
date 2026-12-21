//! Hermetic trust-gate probe (x0070): Accept host Manifest + adversarial Discard watermark stability.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use alchemy_client_trust::{
    open_manifest_aead, process_manifest_bytes, DiscardReason, HostAttestationVerifier,
    ManifestSealVerifier, TrustOutcome, TrustWatermarks, WorldJwks,
};
use alchemy_protocol::frame_delta::verify_and_decode_frame_delta;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::{
    frame_key, input_key, manifest_key, validate_room_id, InputEvent, Message, PROTOCOL_PIN,
};
use anyhow::{anyhow, bail, Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use crate::auth::{fake_seal_manifest, fetch_room_token, login, open_zenoh, put_aead_manifest};
use crate::{
    env_or, DEFAULT_AUTH_PASSWORD, DEFAULT_AUTH_URL, DEFAULT_AUTH_USER, DEFAULT_ROOM_ID,
    DEFAULT_TIMEOUT_SECS, DEFAULT_WORLD_URL, DEFAULT_ZENOH_CONNECT,
};

pub(crate) fn run_hermetic() -> Result<()> {
    let auth_url = env_or("AUTH_URL", DEFAULT_AUTH_URL);
    let world_url = env_or("WORLD_URL", DEFAULT_WORLD_URL);
    let zenoh_connect = env_or("ZENOH_CONNECT", DEFAULT_ZENOH_CONNECT);
    let room_id = validate_room_id(&env_or("ROOM_ID", DEFAULT_ROOM_ID))
        .map_err(|e| anyhow!("ROOM_ID: {e}"))?
        .to_string();
    let user = env_or("AUTH_USER", DEFAULT_AUTH_USER);
    let password = env_or("AUTH_PASSWORD", DEFAULT_AUTH_PASSWORD);
    let timeout_secs: u64 = env_or("E2E_TIMEOUT_SECS", &DEFAULT_TIMEOUT_SECS.to_string())
        .parse()
        .context("E2E_TIMEOUT_SECS")?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);

    log::info!(
        "trust-probe hermetic; pin={PROTOCOL_PIN} auth={auth_url} world={world_url} zenoh={zenoh_connect} room={room_id}"
    );

    let access = login(&auth_url, &user, &password)?;
    let session_key = generate_signing_key();
    let room = fetch_room_token(
        &world_url,
        &room_id,
        &access,
        "guest",
        &public_key_bytes(&session_key),
        None,
    )?;

    let jwks = Arc::new(WorldJwks::new(&world_url));
    jwks.refresh().context("JWKS refresh")?;
    let seal = ManifestSealVerifier::new(Arc::clone(&jwks), &room_id);
    let attest = HostAttestationVerifier::new(Arc::clone(&jwks), &room_id);
    let mut watermarks = TrustWatermarks::default();

    let session = open_zenoh(&zenoh_connect)?;
    let manifest_k = manifest_key(&room_id, &room.wire_cap);
    let frame_k = frame_key(&room_id, &room.wire_cap);
    let input_k = input_key(&room_id, &room.wire_cap);

    let manifest_sub = session
        .declare_subscriber(manifest_k.clone())
        .wait()
        .map_err(|e| anyhow!("subscribe manifest: {e}"))?;
    let frame_sub = session
        .declare_subscriber(frame_k.clone())
        .wait()
        .map_err(|e| anyhow!("subscribe frame: {e}"))?;

    // Nudge host with a bind Intent so Manifest/Frame flow.
    let mut event = InputEvent {
        room_token: room.token.clone(),
        client_time_ms: Instant::now().elapsed().as_millis() as u64,
        move_x: 0.0,
        move_y: 0.0,
        move_z: 0.0,
        buttons: 0,
        grab_entity_id: 0,
        aim_x: 0.0,
        aim_y: 1.6,
        aim_z: 0.0,
        leave: false,
        session_pub: public_key_bytes(&session_key),
        intent_seq: 1,
        intent_sig: vec![],
        ..Default::default()
    };
    alchemy_protocol::wire_crypto::sign_input(&session_key, &mut event);
    let env = wire_aead::seal(
        &room.room_key,
        &room_id,
        0,
        AeadKind::Input,
        &event.encode_to_vec(),
    )
    .map_err(|e| anyhow!("seal input: {e}"))?;
    // x0077: stamp so host bind rate keys off this session's ZenohId.
    session
        .put(&input_k, env)
        .timestamp(session.new_timestamp())
        .wait()
        .map_err(|e| anyhow!("put input: {e}"))?;

    let mut accepted = false;
    while Instant::now() < deadline {
        if let Ok(Some(sample)) = manifest_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            match process_manifest_bytes(
                &room_id,
                &room.room_key,
                bytes.to_bytes().as_ref(),
                &room_id,
                &mut watermarks,
                &seal,
                &attest,
            ) {
                TrustOutcome::Accept { .. } => {
                    accepted = true;
                    log::info!(
                        "trust-probe: Accept host Manifest (gen_rev={:?})",
                        watermarks.manifest_gen_rev
                    );
                    break;
                }
                TrustOutcome::Discard { reason, detail } => {
                    log::debug!("pre-accept discard {reason:?}: {detail}");
                }
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if !accepted {
        bail!("timeout waiting for Accept host Manifest");
    }
    if watermarks.host_pub.is_none() || watermarks.last_world_seal.is_none() {
        bail!("Accept left watermarks incomplete");
    }
    // Concurrent host Manifest may Accept; process each sample on a scratch copy so
    // Accept never mutates joined watermarks (CI false negatives after e2e-probe).
    // Watermark freeze is asserted on `trial` after Discard (+ unit tests).
    let snapshot = watermarks.clone();

    // Wrong room_key envelope: drain → put → require sample openable with wrong_key
    // but not room_key (avoids false positive on unrelated AEAD fails).
    while let Ok(Some(_)) = manifest_sub.try_recv() {}
    let wrong_key = [0xABu8; wire_aead::ROOM_KEY_LEN];
    put_aead_manifest(
        &session,
        &manifest_k,
        &room_id,
        &wrong_key,
        &fake_seal_manifest(&room_id),
    )?;
    let step_deadline = Instant::now() + Duration::from_secs(8);
    let mut saw_wrong_key = false;
    while Instant::now() < step_deadline {
        if let Ok(Some(sample)) = manifest_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            let envelope = bytes.to_bytes();
            let opens_with_wrong =
                open_manifest_aead(&room_id, &wrong_key, envelope.as_ref()).is_ok();
            let opens_with_room =
                open_manifest_aead(&room_id, &room.room_key, envelope.as_ref()).is_ok();
            if !opens_with_wrong || opens_with_room {
                // Host republish or unrelated noise — keep waiting for our put.
                continue;
            }
            let mut trial = snapshot.clone();
            match process_manifest_bytes(
                &room_id,
                &room.room_key,
                envelope.as_ref(),
                &room_id,
                &mut trial,
                &seal,
                &attest,
            ) {
                TrustOutcome::Discard {
                    reason: DiscardReason::Aead,
                    ..
                } => {
                    if trial != snapshot {
                        bail!("scratch watermarks mutated on wrong-key AEAD Discard");
                    }
                    saw_wrong_key = true;
                    break;
                }
                other => bail!("wrong-key sample: expected Aead Discard, got {other:?}"),
            }
        } else {
            thread::sleep(Duration::from_millis(40));
        }
    }
    if !saw_wrong_key {
        bail!("expected attributable wrong-key AEAD Discard");
    }
    log::info!("trust-probe: wrong-key AEAD Discard + scratch watermark stable ok");

    // Correct AEAD wrapping forged seal → Seal Discard; scratch stays at snapshot.
    while let Ok(Some(_)) = manifest_sub.try_recv() {}
    put_aead_manifest(
        &session,
        &manifest_k,
        &room_id,
        &room.room_key,
        &fake_seal_manifest(&room_id),
    )?;
    let step_deadline = Instant::now() + Duration::from_secs(8);
    let mut saw_seal = false;
    while Instant::now() < step_deadline {
        if let Ok(Some(sample)) = manifest_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            let mut trial = snapshot.clone();
            match process_manifest_bytes(
                &room_id,
                &room.room_key,
                bytes.to_bytes().as_ref(),
                &room_id,
                &mut trial,
                &seal,
                &attest,
            ) {
                TrustOutcome::Discard {
                    reason: DiscardReason::Seal,
                    ..
                } => {
                    if trial != snapshot {
                        bail!("scratch watermarks mutated on fake-seal Discard");
                    }
                    saw_seal = true;
                    break;
                }
                TrustOutcome::Accept { .. } => {
                    // Concurrent host republish on scratch — ignore.
                }
                TrustOutcome::Discard { reason, .. } => {
                    log::debug!("other discard while waiting fake seal: {reason:?}");
                }
            }
        } else {
            thread::sleep(Duration::from_millis(40));
        }
    }
    if !saw_seal {
        bail!("expected Seal Discard for fake-seal Manifest");
    }
    log::info!("trust-probe: fake-seal Discard + scratch watermark stable ok");

    // Host still alive (optional FrameDelta sample + negative domain/signature checks).
    let host_pub = snapshot
        .host_pub
        .as_deref()
        .ok_or_else(|| anyhow!("snapshot missing host_pub"))?;
    let frame_deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_frame = false;
    while Instant::now() < frame_deadline {
        if let Ok(Some(sample)) = frame_sub.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            if let Ok(pt) = wire_aead::open(
                &room.room_key,
                &room_id,
                0,
                AeadKind::Frame,
                bytes.to_bytes().as_ref(),
            ) {
                if verify_and_decode_frame_delta(host_pub, pt.as_ref()).is_ok() {
                    // Negative checks on the live host envelope: signature bit-flip & bad domain.
                    let mut bad_sig = pt.clone();
                    bad_sig[0] ^= 0x01;
                    if verify_and_decode_frame_delta(host_pub, &bad_sig).is_ok() {
                        bail!("FrameDelta verifier accepted flipped signature bit");
                    }
                    let mut bad_dom = pt.clone();
                    bad_dom[64] ^= 0xFF;
                    if verify_and_decode_frame_delta(host_pub, &bad_dom).is_ok() {
                        bail!("FrameDelta verifier accepted tampered domain header");
                    }
                    saw_frame = true;
                    break;
                }
            }
        } else {
            thread::sleep(Duration::from_millis(40));
        }
    }
    if !saw_frame {
        log::warn!(
            "no Frame after adversarial (host may be slow); watermark asserts already passed"
        );
    }

    log::info!("trust-probe hermetic ok");
    Ok(())
}
