//! Adversarial Manifest dual-wall and oversize suite for `e2e-probe` (x0038 / x003a / x0046 / x0069).

use std::thread;
use std::time::{Duration, Instant};

use alchemy_protocol::decode_limits::check_manifest;
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{manifest_key, InputEvent, Message, SceneManifest, PROTOCOL_PIN};
use anyhow::{anyhow, bail, Result};
use zenoh::bytes::ZBytes;
use zenoh::handlers::FifoChannelHandler;
use zenoh::pubsub::Subscriber;
use zenoh::sample::Sample;
use zenoh::Wait;

use crate::wire::{
    client_time_ms, decode_frame_delta_envelope, open_zenoh_sample, put_input, put_manifest_aead,
    put_manifest_aead_bytes, put_manifest_plaintext, put_raw,
};

/// Per adversarial put: independent of happy-path `deadline` so a slow login/frame
/// phase does not starve later oversize asserts (x0046 review).
const ADVERSARIAL_STEP_WAIT: Duration = Duration::from_secs(10);

/// Drop Frames already queued so the next wait observes a **new** publish after put.
fn drain_pending_frames(try_recv: &mut impl FnMut() -> Option<ZBytes>) {
    while try_recv().is_some() {}
}

fn drain_pending_samples(try_recv: &mut impl FnMut() -> Option<ZBytes>) {
    while try_recv().is_some() {}
}

/// Wait for an AEAD-openable, decodable FlatBuffers `FrameDelta` after a prior drain + put (x0069 / s-899).
fn expect_new_frame(
    try_recv: &mut impl FnMut() -> Option<ZBytes>,
    room_id: &str,
    room_key: &[u8],
    context: &str,
) -> Result<()> {
    let post_deadline = Instant::now() + ADVERSARIAL_STEP_WAIT;
    while Instant::now() < post_deadline {
        if let Some(bytes) = try_recv() {
            if let Ok(payload) = open_zenoh_sample(room_id, room_key, AeadKind::Frame, &bytes) {
                if decode_frame_delta_envelope(payload.as_ref()).is_ok() {
                    return Ok(());
                }
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    bail!("{context}");
}

/// Guest-side classification of a Manifest sample (mirrors client dual-wall order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManifestGuestOutcome {
    /// Gate 1: envelope / tag / AAD / wrong key failed.
    AeadDiscard,
    /// Gate 2: AEAD opened, then protobuf / pin / empty `world_seal` rejected.
    PostAeadDiscard,
    /// Looks like host traffic (pin+room+host_pub ok, non-empty seal; JWT not checked here).
    HostShaped,
}

fn classify_manifest_guest(room_id: &str, room_key: &[u8], bytes: &ZBytes) -> ManifestGuestOutcome {
    let payload = match open_zenoh_sample(room_id, room_key, AeadKind::Manifest, bytes) {
        Ok(pt) => pt,
        Err(_) => return ManifestGuestOutcome::AeadDiscard,
    };
    match SceneManifest::decode(payload.as_ref()) {
        Err(_) => ManifestGuestOutcome::PostAeadDiscard,
        Ok(manifest) => {
            if check_manifest(&manifest).is_err() {
                return ManifestGuestOutcome::PostAeadDiscard;
            }
            if manifest.protocol_pin != PROTOCOL_PIN
                || manifest.room_id != room_id
                || manifest.host_pub.len() != 32
                || manifest.world_seal.is_empty()
            {
                return ManifestGuestOutcome::PostAeadDiscard;
            }
            ManifestGuestOutcome::HostShaped
        }
    }
}

/// Wait until a Manifest sample matches `want`, skipping concurrent host-shaped publishes.
fn expect_manifest_guest_outcome(
    try_recv: &mut impl FnMut() -> Option<ZBytes>,
    room_id: &str,
    room_key: &[u8],
    want: ManifestGuestOutcome,
    context: &str,
) -> Result<()> {
    debug_assert!(
        want != ManifestGuestOutcome::HostShaped,
        "e2e waits for discard outcomes only"
    );
    let post_deadline = Instant::now() + ADVERSARIAL_STEP_WAIT;
    while Instant::now() < post_deadline {
        if let Some(bytes) = try_recv() {
            match classify_manifest_guest(room_id, room_key, &bytes) {
                outcome if outcome == want => return Ok(()),
                ManifestGuestOutcome::HostShaped => {}
                other => {
                    log::debug!("manifest guest sample {other:?} (want {want:?}); keep waiting");
                }
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    bail!("{context}");
}

/// Adversarial Manifest: wrong pin so any verifying peer must discard (x0038 / Case B).
fn fake_manifest(room_id: &str) -> SceneManifest {
    SceneManifest {
        room_id: room_id.into(),
        revision: 0,
        entries: vec![],
        locomotion: None,
        protocol_pin: "bogus-pin-x0038".into(),
        host_pub: vec![0u8; 32],
        host_attestation: String::new(),
        world_seal: String::new(),
        host_generation: 0,
    }
}

/// x003a / Case B: seal-less "stale revision" Manifest (empty `world_seal`).
///
/// Does **not** prove discard of a cryptographically valid old JWT seal (unit-tested).
/// Wrapped in correct Room AEAD so the guest reaches the ManifestSeal gate.
fn stale_revision_manifest(room_id: &str) -> SceneManifest {
    SceneManifest {
        room_id: room_id.into(),
        revision: 0,
        entries: vec![],
        locomotion: None,
        protocol_pin: PROTOCOL_PIN.into(),
        host_pub: vec![0u8; 32],
        host_attestation: String::new(),
        world_seal: String::new(),
        host_generation: 1,
    }
}

pub(crate) fn run_adversarial_suite(
    session: &zenoh::Session,
    subscriber: &Subscriber<FifoChannelHandler<Sample>>,
    room_id: &str,
    wire_cap: &str,
    room_key: &[u8],
    input_k: &str,
) -> Result<()> {
    // --- adversarial suite (x0038 / x003a / x0046 / x0069) ---
    // Each step: drain → put → assert guest Manifest gate (when applicable) → new Frame.
    // Per-step wait is independent of happy-path `deadline`.
    let mut poll_frame = || match subscriber.try_recv() {
        Ok(Some(sample)) => Some(sample.payload().clone()),
        Ok(None) | Err(_) => None,
    };

    let manifest_k = manifest_key(room_id, wire_cap);
    let manifest_sub = session
        .declare_subscriber(manifest_k.clone())
        .wait()
        .map_err(|e| anyhow!("declare_subscriber manifest: {e}"))?;
    log::info!("subscribed {manifest_k} (guest dual-wall assert)");
    let mut poll_manifest = || match manifest_sub.try_recv() {
        Ok(Some(sample)) => Some(sample.payload().clone()),
        Ok(None) | Err(_) => None,
    };

    // Invalid Input must not kill the host.
    let bad = InputEvent {
        room_token: "not-a-valid-jwt".into(),
        client_time_ms: client_time_ms(),
        move_x: 1.0,
        move_y: 0.0,
        move_z: 0.0,
        buttons: 0,
        grab_entity_id: 0,
        aim_x: 0.0,
        aim_y: 0.0,
        aim_z: 0.0,
        leave: false,
        session_pub: vec![0u8; 32],
        intent_seq: 99,
        intent_sig: vec![0u8; 64],
        ..Default::default()
    };
    drain_pending_frames(&mut poll_frame);
    put_input(session, input_k, room_id, room_key, &bad)?;
    log::info!("put invalid InputEvent (expect host drop)");
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after invalid token input",
    )?;
    log::info!("host still publishing after invalid token ok");

    // --- Manifest Case A (gate 1: AEAD) ---
    // A1: plaintext junk — AEAD open must fail before protobuf / ManifestSeal.
    drain_pending_samples(&mut poll_manifest);
    drain_pending_frames(&mut poll_frame);
    put_manifest_plaintext(session, &manifest_k, &fake_manifest(room_id))?;
    log::info!("Case A1: put plaintext fake SceneManifest (expect AEAD discard)");
    expect_manifest_guest_outcome(
        &mut poll_manifest,
        room_id,
        room_key,
        ManifestGuestOutcome::AeadDiscard,
        "guest did not AEAD-discard plaintext Manifest",
    )?;
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after plaintext Manifest",
    )?;
    log::info!("Case A1 ok (AEAD discard + host Frame continues)");

    // A2: ciphertext sealed with a different room key (Untrusted Host / wrong room).
    let wrong_room_key = [0xA5u8; wire_aead::ROOM_KEY_LEN];
    drain_pending_samples(&mut poll_manifest);
    drain_pending_frames(&mut poll_frame);
    put_manifest_aead(
        session,
        &manifest_k,
        room_id,
        &wrong_room_key,
        &fake_manifest(room_id),
    )?;
    log::info!("Case A2: put Manifest sealed with wrong room_key (expect AEAD discard)");
    expect_manifest_guest_outcome(
        &mut poll_manifest,
        room_id,
        room_key,
        ManifestGuestOutcome::AeadDiscard,
        "guest did not AEAD-discard wrong-key Manifest",
    )?;
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after wrong-key Manifest",
    )?;
    log::info!("Case A2 ok (AEAD discard + host Frame continues)");

    // --- Manifest Case B (gate 2: post-AEAD protobuf / pin / ManifestSeal) ---
    // B1: correct room_key+AAD wrapping bogus-pin Manifest (same-room malice).
    drain_pending_samples(&mut poll_manifest);
    drain_pending_frames(&mut poll_frame);
    put_manifest_aead(
        session,
        &manifest_k,
        room_id,
        room_key,
        &fake_manifest(room_id),
    )?;
    log::info!("Case B1: put AEAD-wrapped fake SceneManifest (expect post-AEAD discard)");
    expect_manifest_guest_outcome(
        &mut poll_manifest,
        room_id,
        room_key,
        ManifestGuestOutcome::PostAeadDiscard,
        "guest did not post-AEAD-discard AEAD-wrapped fake Manifest",
    )?;
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after AEAD-wrapped fake Manifest",
    )?;
    log::info!("Case B1 ok (post-AEAD discard + host Frame continues)");

    // B2: correct AEAD wrapping of non-protobuf junk → decode boundary discard.
    drain_pending_samples(&mut poll_manifest);
    drain_pending_frames(&mut poll_frame);
    put_manifest_aead_bytes(
        session,
        &manifest_k,
        room_id,
        room_key,
        b"not-a-scene-manifest-protobuf",
    )?;
    log::info!("Case B2: put AEAD-wrapped corrupt Manifest bytes (expect decode discard)");
    expect_manifest_guest_outcome(
        &mut poll_manifest,
        room_id,
        room_key,
        ManifestGuestOutcome::PostAeadDiscard,
        "guest did not post-AEAD-discard corrupt Manifest protobuf",
    )?;
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after AEAD-wrapped corrupt Manifest",
    )?;
    log::info!("Case B2 ok (post-AEAD discard + host Frame continues)");

    // B3: seal-less stale-rev under correct AEAD → empty world_seal gate (x003a).
    drain_pending_samples(&mut poll_manifest);
    drain_pending_frames(&mut poll_frame);
    put_manifest_aead(
        session,
        &manifest_k,
        room_id,
        room_key,
        &stale_revision_manifest(room_id),
    )?;
    log::info!(
        "Case B3: put AEAD-wrapped seal-less stale-rev Manifest (expect empty world_seal discard)"
    );
    expect_manifest_guest_outcome(
        &mut poll_manifest,
        room_id,
        room_key,
        ManifestGuestOutcome::PostAeadDiscard,
        "guest did not post-AEAD-discard seal-less stale-rev Manifest",
    )?;
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after seal-less stale-rev Manifest",
    )?;
    log::info!("Case B3 ok (post-AEAD discard + host Frame continues)");

    // x0046 / x0069: oversize Input hits host AEAD envelope ceiling; host must keep publishing.
    let oversize = wire_aead::max_aead_envelope_bytes(AeadKind::Input) + 1;
    drain_pending_frames(&mut poll_frame);
    put_raw(session, input_k, vec![0u8; oversize])?;
    log::info!("put oversize Input payload ({oversize} bytes; expect host drop)");
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after oversize Input",
    )?;
    log::info!("host still publishing after oversize Input ok");

    // Case A (oversize): envelope exceeds Manifest AEAD ceiling → guest AEAD discard;
    // also asserts host Frame survival after large wire put (host is publisher-only).
    let oversize_manifest = wire_aead::max_aead_envelope_bytes(AeadKind::Manifest) + 1;
    drain_pending_samples(&mut poll_manifest);
    drain_pending_frames(&mut poll_frame);
    put_raw(session, &manifest_k, vec![0u8; oversize_manifest])?;
    log::info!(
        "Case A3: put oversize Manifest envelope ({oversize_manifest} bytes; expect AEAD discard)"
    );
    expect_manifest_guest_outcome(
        &mut poll_manifest,
        room_id,
        room_key,
        ManifestGuestOutcome::AeadDiscard,
        "guest did not AEAD-discard oversize Manifest envelope",
    )?;
    expect_new_frame(
        &mut poll_frame,
        room_id,
        room_key,
        "host stopped publishing frames after oversize Manifest",
    )?;
    log::info!("Case A3 ok (AEAD discard + host Frame continues)");

    Ok(())
}
