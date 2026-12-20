//! Phase 2b scenario 6: room AEAD key epoch rotation (detect-stop → reject old → accept new).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_protocol::wire_aead;
use alchemy_voice_bus::voice_control::SilenceReason;
use alchemy_voice_bus::GATE_LOG_INTERVAL;
use anyhow::{anyhow, ensure, Result};

use crate::http::{fetch_room_token, rotate_room_key, settle, wait_until, Config};
use crate::participant::{feed_mic, Participant, ProbeEnv, SealKey, BURST_FRAMES, MIN_GATE_HITS};

#[allow(clippy::too_many_arguments)] // probe wiring; SealKey already packs the burst AEAD pair
pub(crate) fn run_key_epoch_scenario(
    cfg: &Config,
    alice: &Participant,
    carol: &Participant,
    sc: &zenoh::Session,
    env_a: &ProbeEnv,
    env_b: &ProbeEnv,
    dev_a: &Arc<Mutex<NullAudioBackend>>,
    packets: &[Vec<u8>],
) -> Result<()> {
    // Scenario 5 left carol muted on bob; clear that so AEAD / play checks are about the key.
    env_b
        .voice
        .control
        .restore(&carol.sub, SilenceReason::Muted);
    // Ensure alice is live again after scenario 5 left her muted.
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    let mut k = 0usize;
    let played_before = env_b.counters().played;
    feed_mic(dev_a, &mut k, 40);
    ensure!(
        wait_until(Duration::from_secs(5), || {
            env_b.counters().played > played_before
        }),
        "scenario 6: pre-rotate hear failed"
    );

    let old_key = alice.room_key;
    let old_epoch = alice.epoch;
    let new_epoch = rotate_room_key(&cfg.world_url, &cfg.room_id, &alice.access)?;
    ensure!(
        new_epoch > old_epoch,
        "scenario 6: rotate did not advance epoch ({old_epoch} → {new_epoch})"
    );

    // Detecting terminal stops sending: alice unarmed while bob still accepts the *old* key.
    env_a.set_armed(false);
    settle();
    let alice_max_before = env_b.ring_max_seq(&alice.sub);
    feed_mic(dev_a, &mut k, 50);
    settle();
    ensure!(
        env_b.ring_max_seq(&alice.sub) == alice_max_before,
        "scenario 6: alice kept publishing after key change was detected (unarmed)"
    );

    // Detecting terminal also stops receiving.
    env_b.set_armed(false);
    settle();
    let before_rx = env_b.counters();
    carol.burst_sealed(
        sc,
        &carol.sub,
        3_500_000,
        BURST_FRAMES,
        packets,
        SealKey {
            room_key: &old_key,
            epoch: old_epoch,
        },
    )?;
    settle();
    ensure!(
        env_b.counters().played == before_rx.played,
        "scenario 6: bob played audio while unarmed after key change"
    );
    ensure!(
        env_b.counters().not_armed >= before_rx.not_armed + MIN_GATE_HITS
            || env_b.counters().aead >= before_rx.aead + MIN_GATE_HITS,
        "scenario 6: bob did not drop traffic while unarmed"
    );

    // Fetch the new key with the same session_pub (no new Ed25519 identity).
    let refreshed = fetch_room_token(
        &cfg.world_url,
        &cfg.room_id,
        &alice.access,
        &alice.session_pub(),
        None,
    )?;
    ensure!(
        refreshed.room_key_epoch == new_epoch,
        "scenario 6: token epoch {} ≠ rotate {}",
        refreshed.room_key_epoch,
        new_epoch
    );
    let new_key = wire_aead::decode_room_key_b64(&refreshed.room_key)
        .map_err(|e| anyhow!("scenario 6: new room_key: {e}"))?;
    ensure!(
        new_key != old_key,
        "scenario 6: rotate returned the same key bytes"
    );

    env_a.commit_room_key(new_key, new_epoch);
    env_b.commit_room_key(new_key, new_epoch);
    // Re-approve after the generation bump (new stream identity).
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    settle();

    // Old-key envelopes must hit AEAD and never enter the ring / playback.
    let before = env_b.counters();
    let ring_max_before = env_b.ring_max_seq(&carol.sub);
    carol.burst_sealed(
        sc,
        &carol.sub,
        4_000_000,
        BURST_FRAMES,
        packets,
        SealKey {
            room_key: &old_key,
            epoch: old_epoch,
        },
    )?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || {
            env_b.counters().aead >= before.aead + MIN_GATE_HITS
        }),
        "scenario 6: old-key frames never hit AEAD drop ({} → {})",
        before.aead,
        env_b.counters().aead
    );
    settle();
    let after_old = env_b.counters();
    ensure!(
        after_old.played == before.played,
        "scenario 6: old-key frames were played"
    );
    // Do not require exact max-seq equality: a 60 s prune of pre-mute carol frames can clear the
    // ring without accepting the old-key burst (played/aead already prove rejection).
    ensure!(
        env_b.ring_max_seq(&carol.sub).is_none_or(|s| s < 4_000_000),
        "scenario 6: old-key frames entered bob's ring"
    );
    let _ = ring_max_before;

    // New-key frames from carol must be accepted.
    let before_new = env_b.counters();
    carol.burst_sealed(
        sc,
        &carol.sub,
        5_000_000,
        BURST_FRAMES,
        packets,
        SealKey {
            room_key: &new_key,
            epoch: new_epoch,
        },
    )?;
    ensure!(
        wait_until(GATE_LOG_INTERVAL * 3, || {
            env_b.counters().played >= before_new.played + MIN_GATE_HITS
        }),
        "scenario 6: new-key frames were not played"
    );
    ensure!(
        env_b
            .ring_max_seq(&carol.sub)
            .is_some_and(|s| s >= 5_000_000),
        "scenario 6: new-key frames missing from bob's ring"
    );

    log::info!("scenario 6 ok: epoch {old_epoch}→{new_epoch}; detect-stop + old Aead + new play");
    Ok(())
}
