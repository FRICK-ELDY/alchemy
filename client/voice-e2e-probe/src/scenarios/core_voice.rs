//! Phase 2a scenarios 1–5: minor/audit check, hear over Relay, report validation, spoof rejection,
//! and mute Fast Discard.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_protocol::wire_crypto::generate_signing_key;
use alchemy_voice_bus::test_support::speech;
use alchemy_voice_bus::voice_control::SilenceReason;
use alchemy_voice_bus::GATE_LOG_INTERVAL;
use anyhow::{bail, ensure, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

use crate::http::{
    peek_claim, settle, submit_report, unique_suffix, wait_until, Config, ReportOutcome,
};
use crate::participant::{Participant, ProbeEnv, BURST_FRAMES, MIN_GATE_HITS, TICK};

/// Bob's ring must hold at least this many of alice's frames before the report is cut.
const MIN_HEARD_FRAMES: usize = 25;
/// First `seq` of carol's spoofs of alice's stream (scenarios 2 / 5). Far above anything alice's
/// real sender reaches in a run, so any ring entry at or above it can only be a spoof.
const SPOOF_SEQ_A: u64 = 1_000_000;
const SPOOF_SEQ_B: u64 = 2_000_000;

/// Check scenario 3: `allow_p2p == false` for all, `age_tier` claims, and audit expectation file.
pub(crate) fn check_minor_and_audit(
    cfg: &Config,
    alice: &Participant,
    bob: &Participant,
    carol: &Participant,
    minnie: &Participant,
) -> Result<()> {
    for p in [alice, bob, carol, minnie] {
        ensure!(
            !p.allow_p2p,
            "{}: allow_p2p must be false (relay only)",
            p.name
        );
    }
    for (p, want) in [(alice, "adult"), (minnie, "minor")] {
        let tier = peek_claim(&p.access, "age_tier")?;
        ensure!(
            tier == want,
            "{}: access token age_tier is {tier}, want {want} (seed birthday)",
            p.name
        );
    }
    let minnie_jti = peek_claim(&minnie.token, "jti")?;
    if let Some(path) = &cfg.audit_file {
        std::fs::write(
            path,
            format!(
                "{} {} {} {} {}\n",
                minnie.sub,
                minnie.room_id,
                URL_SAFE_NO_PAD.encode(minnie.session_pub()),
                minnie.epoch,
                minnie_jti
            ),
        )
        .context("write VOICE_E2E_AUDIT_FILE")?;
    }
    log::info!(
        "scenario 3 ok: minnie is minor, allow_p2p=false for all; audit expectation recorded"
    );
    Ok(())
}

/// Run scenarios 1 (hear), 4 (report), 2 (spoof), and 5 (mute) on already-spawned voice buses.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_core_scenarios(
    cfg: &Config,
    alice: &Participant,
    bob: &Participant,
    carol: &Participant,
    sc: &zenoh::Session,
    env_a: &ProbeEnv,
    env_b: &ProbeEnv,
    dev_a: &Arc<Mutex<NullAudioBackend>>,
    dev_b: &Arc<Mutex<NullAudioBackend>>,
    packets: &[Vec<u8>],
) -> Result<()> {
    // ---- 1) alice → bob over the Relay ------------------------------------------------------
    let deadline = Instant::now() + cfg.timeout / 3;
    let mut k = 0usize;
    while Instant::now() < deadline && env_b.ring_frames() < MIN_HEARD_FRAMES {
        dev_a
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .feed_capture(&speech(k));
        k += 1;
        thread::sleep(TICK);
    }
    env_a.voice.control.set_mic_muted(true);
    ensure!(
        env_b.ring_frames() >= MIN_HEARD_FRAMES,
        "scenario 1: bob received {} verified frames of alice (want ≥ {MIN_HEARD_FRAMES})",
        env_b.ring_frames()
    );
    ensure!(
        wait_until(Duration::from_secs(5), || dev_b
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sunk_samples()
            > 0),
        "scenario 1: bob's speaker played nothing"
    );
    log::info!(
        "scenario 1 ok: bob ring={} frames after {k} mic frames",
        env_b.ring_frames()
    );

    // ---- 4) report: genuine accepted, tampered / unissued refused ---------------------------
    let clip = env_b
        .voice
        .ring
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extract(&alice.sub, false, Instant::now())
        .context("scenario 4: bob's ring has no clip of alice")?;
    let run = unique_suffix();
    let rid = |n: u32| format!("voice-e2e-{run}-{n}");
    match submit_report(
        &cfg.world_url,
        &bob.access,
        &bob.room_id,
        &alice.sub,
        &rid(1),
        &clip,
    )? {
        ReportOutcome::Created(r) if r.has_clip => log::info!(
            "scenario 4 genuine ok: report {} integrity={}",
            r.report_id,
            r.integrity.as_deref().unwrap_or("?")
        ),
        ReportOutcome::Created(_) => bail!("scenario 4: genuine report stored without its clip"),
        ReportOutcome::Refused(code, err) => {
            bail!("scenario 4: genuine report refused ({code} {err})")
        }
    }

    let mut tampered = clip.clone();
    let frame = tampered
        .streams
        .first_mut()
        .and_then(|s| s.frames.first_mut())
        .context("scenario 4: clip without frames")?;
    let byte = frame
        .payload
        .first_mut()
        .context("scenario 4: empty payload")?;
    *byte ^= 0x01;
    expect_refused(
        submit_report(
            &cfg.world_url,
            &bob.access,
            &bob.room_id,
            &alice.sub,
            &rid(2),
            &tampered,
        )?,
        "invalid_signature",
        "tampered payload",
    )?;

    let mut unissued = clip.clone();
    let stranger = generate_signing_key();
    for s in &mut unissued.streams {
        s.session_pub = stranger.verifying_key().to_bytes().to_vec();
    }
    expect_refused(
        submit_report(
            &cfg.world_url,
            &bob.access,
            &bob.room_id,
            &alice.sub,
            &rid(3),
            &unissued,
        )?,
        "attribution_mismatch",
        "unissued session key",
    )?;
    log::info!("scenario 4 ok: genuine 201, tampered / unissued 422");

    // ---- 2) carol spoofs alice's stream -----------------------------------------------------
    settle();
    let before = env_b.counters();
    ensure!(
        env_b
            .ring_max_seq(&alice.sub)
            .is_some_and(|s| s < SPOOF_SEQ_A),
        "scenario 2: alice's genuine stream must be in bob's ring, below the spoof range"
    );
    carol.burst(sc, &alice.sub, SPOOF_SEQ_A, BURST_FRAMES, packets)?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || env_b.counters().bad_sig
            >= before.bad_sig + MIN_GATE_HITS),
        "scenario 2: spoofed frames never reached bob's signature gate (bad_sig {} → {})",
        before.bad_sig,
        env_b.counters().bad_sig
    );
    settle();
    let after = env_b.counters();
    ensure!(
        after.played == before.played,
        "scenario 2: spoofed frames were played ({} → {})",
        before.played,
        after.played
    );
    ensure!(
        env_b
            .ring_max_seq(&alice.sub)
            .is_none_or(|s| s < SPOOF_SEQ_A),
        "scenario 2: spoofed frames entered bob's report ring"
    );
    log::info!(
        "scenario 2 ok: bad_sig +{} played +0",
        after.bad_sig - before.bad_sig
    );

    // ---- 5) bob mutes carol -----------------------------------------------------------------
    // Control: carol's genuine frames are accepted while she is not muted.
    let before = env_b.counters();
    carol.burst(sc, &carol.sub, 0, BURST_FRAMES, packets)?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || env_b.counters().played
            >= before.played + MIN_GATE_HITS),
        "scenario 5: carol's genuine frames were not played before the mute"
    );
    ensure!(
        env_b
            .ring_max_seq(&carol.sub)
            .is_some_and(|s| s < BURST_FRAMES),
        "scenario 5: carol's genuine pre-mute frames must be in bob's ring"
    );
    env_b
        .voice
        .control
        .silence(&carol.sub, SilenceReason::Muted);
    settle();
    let before = env_b.counters();
    carol.burst(sc, &carol.sub, BURST_FRAMES, BURST_FRAMES, packets)?;
    carol.burst(sc, &alice.sub, SPOOF_SEQ_B, BURST_FRAMES, packets)?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || {
            let c = env_b.counters();
            c.fast_discard >= before.fast_discard + MIN_GATE_HITS
                && c.bad_sig >= before.bad_sig + MIN_GATE_HITS
        }),
        "scenario 5: muted / spoofed frames did not hit Fast Discard / signature gate"
    );
    settle();
    let after = env_b.counters();
    ensure!(
        after.played == before.played,
        "scenario 5: frames of a muted peer were played ({} → {})",
        before.played,
        after.played
    );
    ensure!(
        after.silenced_late == before.silenced_late,
        "scenario 5: muted frames got past Fast Discard (SilencedLate {} → {})",
        before.silenced_late,
        after.silenced_late
    );
    ensure!(
        env_b
            .ring_max_seq(&carol.sub)
            .is_none_or(|s| s < BURST_FRAMES),
        "scenario 5: frames of a muted peer entered bob's report ring"
    );
    ensure!(
        env_b
            .ring_max_seq(&alice.sub)
            .is_none_or(|s| s < SPOOF_SEQ_A),
        "scenario 5: spoofed frames entered bob's report ring"
    );
    log::info!(
        "scenario 5 ok: fast_discard +{} bad_sig +{} played +0 silenced_late +0",
        after.fast_discard - before.fast_discard,
        after.bad_sig - before.bad_sig
    );
    Ok(())
}

fn expect_refused(outcome: ReportOutcome, want: &str, what: &str) -> Result<()> {
    match outcome {
        ReportOutcome::Refused(422, err) if err == want => Ok(()),
        ReportOutcome::Refused(code, err) => {
            bail!("scenario 4: {what}: want 422 {want}, got {code} {err}")
        }
        ReportOutcome::Created(r) => bail!("scenario 4: {what} was accepted ({})", r.report_id),
    }
}
