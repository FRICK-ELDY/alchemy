//! x0154 Phase 2a + 2b: Compose WAN voice E2E probe — no GUI, real mTLS zenohd + world + auth.
//!
//! Guarantees (asserted against the running stack; exit code ≠ 0 on any miss):
//! 1. **Hear**: alice's mic → `alchemy-voice-bus` send path → Relay → bob's receive gate → bob's
//!    report ring and speaker (headless device that claims hardware so the transmit gate opens).
//! 2. **Spoof**: carol (holding the room key) puts frames on alice's key signed with her own
//!    session key; bob's gate counts `BadSig`, nothing of it reaches bob's playback or ring.
//! 3. **Minor / audit**: minnie's access token carries `age_tier == "minor"` (alice's `"adult"`;
//!    the claim world derives the age tier from, read unverified) and world's Room Token issuance
//!    response for her says `allow_p2p == false` (a response field, not a signed claim; every
//!    issuance says so); the issuance attribution
//!    `(sub, room, session_pub, epoch, jti)` is written to `VOICE_E2E_AUDIT_FILE` so the smoke
//!    script can check `connection_audit_logs` in world.
//! 4. **Report**: bob cuts alice's clip from his ring and reports it (201 + `has_clip`); the same
//!    clip with one flipped payload byte (`invalid_signature`) and one claiming an unissued
//!    session key (`attribution_mismatch`) are refused (422).
//! 5. **Mute**: after bob mutes carol, carol's genuine frames are dropped by Fast Discard
//!    (`Silenced`) and her frames on alice's key by `BadSig`; neither reaches playback or ring.
//! 6. **Key epoch** (2b): owner rotates the room AEAD key; while unarmed nothing is sent/played;
//!    after the new epoch is armed, frames sealed with the old key are `Aead`-dropped and new-key
//!    frames are accepted.
//! 7. **Relay disconnect** (2b): while alice is live, `zenohd` is stopped then started again.
//!    `peers_zid` stays empty (no P2P fallback). A live put failure mutes alice; after reconnect
//!    she stays muted (no auto resume) until an explicit unmute + transmit approval.
//! 8. **ToS re-prompt** (2b): after auth/world publish version B, stale accept of A yields 409+B,
//!    Room Token issue with the old JWT is 403 `tos_reconsent_required`, a clip-less voice report
//!    with the old JWT still succeeds, and accepting B re-issues a JWT that can mint tokens again.
//!
//! Non-guarantees: Presence / host-server (peer session keys come from the issuance the probe
//! performed itself — Presence delivery is a non-guarantee of the voice bus), real devices,
//! playback *content* (only that audio reached the device), Desktop/XR ToS UI widgets
//! (HTTP + server gates only here). Latency / loss under WAN conditions is Phase 2c
//! (`VOICE_E2E_MODE=load`).
//!
//! Configuration (environment): `AUTH_URL`, `WORLD_URL`, `ZENOH_CONNECT` (`tls/…`),
//! `ZENOH_TLS_ROOT_CA` (required by `zenoh-connect` for TLS), `VOICE_ROOM_ID` (default `wanv`),
//! `AUTH_PASSWORD`, `VOICE_E2E_AUDIT_FILE`, `E2E_TIMEOUT_SECS`, `RUST_LOG`,
//! `COMPOSE_FILE` + `COMPOSE_WAN` (required for scenarios 7–8; set by the WAN smoke script),
//! `VOICE_E2E_MODE=load` (Phase 2c load / latency; default = functional 2a+2b).

#![forbid(unsafe_code)]

mod http;
mod load;
mod participant;
mod scenarios;

use std::env;
use std::sync::{Arc, Mutex};

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_voice_bus::audio::spawn_audio_bus_with;
use alchemy_voice_bus::test_support::{opus_packets, shared_device_factory};
use anyhow::{ensure, Context, Result};
use zenoh::Wait;

use crate::http::{create_room, login, Config};
use crate::participant::{Participant, ProbeEnv};
use crate::scenarios::{
    run_core_scenarios, run_key_epoch_scenario, run_relay_disconnect_scenario,
    run_tos_reprompt_scenario,
};

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mode = env::var("VOICE_E2E_MODE").unwrap_or_default();
    if mode.eq_ignore_ascii_case("load") {
        return load::run();
    }
    let cfg = Config::from_env()?;
    log::info!(
        "voice-e2e-probe (x0154 2a+2b): zenoh={} room={}",
        cfg.zenoh_connect,
        cfg.room_id
    );

    let owner = login(&cfg.auth_url, "alice", &cfg.password)?;
    create_room(&cfg.world_url, &owner, &cfg.room_id)?;

    let alice = Participant::join(&cfg, "alice", true)?;
    let bob = Participant::join(&cfg, "bob", true)?;
    let carol = Participant::join(&cfg, "carol", true)?;
    let minnie = Participant::join(&cfg, "minnie", false)?;
    for p in [&alice, &bob, &carol] {
        ensure!(
            p.epoch == alice.epoch && p.room_key == alice.room_key,
            "{}: issued another room key epoch than alice",
            p.name
        );
    }

    // ---- 3) minor: relay-only voice + issuance attribution ----------------------------------
    scenarios::check_minor_and_audit(&cfg, &alice, &bob, &carol, &minnie)?;

    // ---- voice buses -------------------------------------------------------------------------
    let sa = alice.open_zenoh(&cfg.zenoh_connect)?;
    let sb = bob.open_zenoh(&cfg.zenoh_connect)?;
    let sc = carol.open_zenoh(&cfg.zenoh_connect)?;

    let env_a = ProbeEnv::new(&alice)?;
    let env_b = ProbeEnv::new(&bob)?;
    env_a.add_peer(&bob);
    env_a.add_peer(&carol);
    env_b.add_peer(&alice);
    env_b.add_peer(&carol);

    let dev_a = Arc::new(Mutex::new(NullAudioBackend::new()));
    let dev_b = Arc::new(Mutex::new(NullAudioBackend::new()));
    spawn_audio_bus_with(
        sa.clone(),
        Arc::clone(&env_a),
        shared_device_factory(Arc::clone(&dev_a)),
    )
    .context("alice voice bus")?;
    spawn_audio_bus_with(
        sb.clone(),
        Arc::clone(&env_b),
        shared_device_factory(Arc::clone(&dev_b)),
    )
    .context("bob voice bus")?;
    // A lifecycle start resets mute / approval: unmute and approve once the bus is up.
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();

    let packets = opus_packets(24);

    // ---- 1, 4, 2, 5) hear, report, spoof, mute ----------------------------------------------
    run_core_scenarios(
        &cfg, &alice, &bob, &carol, &sc, &env_a, &env_b, &dev_a, &dev_b, &packets,
    )?;

    // ---- 6) room key epoch rotate: stop → reject old → accept new ---------------------------
    run_key_epoch_scenario(&cfg, &alice, &carol, &sc, &env_a, &env_b, &dev_a, &packets)?;

    // ---- 7) Relay disconnect: no P2P, mic does not auto-resume ------------------------------
    run_relay_disconnect_scenario(&cfg, &sa, &sb, &env_a, &env_b, &dev_a)?;

    env_a.voice.on_room_left();
    env_b.voice.on_room_left();
    for s in [sa, sb, sc] {
        let _ = s.close().wait();
    }

    // ---- 8) ToS version bump: re-prompt + report still works while tokens are blocked ------
    run_tos_reprompt_scenario(&cfg)?;

    log::info!(
        "voice-e2e-probe: ok (hear + spoof + minor/audit + report + mute + key + disconnect + tos)"
    );
    Ok(())
}
