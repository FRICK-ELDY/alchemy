//! Phase 2b scenario 7: Relay disconnect (`zenohd` stop/start) — no P2P fallback, mute on loss,
//! no auto-resume after reconnect, explicit unmute resumes.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alchemy_audio_io::null::NullAudioBackend;
use anyhow::{ensure, Result};
use zenoh::Wait;

use crate::http::{compose_cmd, compose_run, settle, wait_until, Config};
use crate::participant::{feed_mic, ProbeEnv};

fn router_zids(session: &zenoh::Session) -> usize {
    session.info().routers_zid().wait().count()
}

fn peer_zids(session: &zenoh::Session) -> usize {
    session.info().peers_zid().wait().count()
}

pub(crate) fn run_relay_disconnect_scenario(
    cfg: &Config,
    sa: &zenoh::Session,
    sb: &zenoh::Session,
    env_a: &ProbeEnv,
    env_b: &ProbeEnv,
    dev_a: &Arc<Mutex<NullAudioBackend>>,
) -> Result<()> {
    // COMPOSE_* is required: stopping zenohd is the only way to exercise real link loss.
    let _ = compose_cmd(&["ps"])?;

    // Always try to bring zenohd back if we stop it (assert failures / panics included).
    struct RestartZenohd;
    impl Drop for RestartZenohd {
        fn drop(&mut self) {
            if let Err(err) = compose_run(&["start", "zenohd"]) {
                log::error!("scenario 7: failed to restart zenohd: {err:#}");
            }
        }
    }

    ensure!(
        router_zids(sa) >= 1 && router_zids(sb) >= 1,
        "scenario 7: expected a router zid before disconnect"
    );
    ensure!(
        peer_zids(sa) == 0 && peer_zids(sb) == 0,
        "scenario 7: peer zids must stay empty (no P2P) before disconnect"
    );

    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    let mut k = 0usize;
    let played0 = env_b.counters().played;
    feed_mic(dev_a, &mut k, 40);
    ensure!(
        wait_until(Duration::from_secs(5), || env_b.counters().played > played0),
        "scenario 7: pre-disconnect hear failed"
    );

    log::info!("scenario 7: stopping zenohd …");
    compose_run(&["stop", "zenohd"])?;
    let _restart = RestartZenohd;

    ensure!(
        wait_until(Duration::from_secs(20), || {
            router_zids(sa) == 0 && router_zids(sb) == 0
        }),
        "scenario 7: routers_zid never went empty after Relay stop"
    );
    // Keep feeding while the link is down: routers_zid watch must mute.
    let feed_deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < feed_deadline && !env_a.voice.control.mic_muted() {
        feed_mic(dev_a, &mut k, 5);
    }
    ensure!(
        env_a.voice.control.mic_muted(),
        "scenario 7: mic stayed live after Relay stop (routers_zid mute missing)"
    );
    ensure!(
        peer_zids(sa) == 0 && peer_zids(sb) == 0,
        "scenario 7: peer zids appeared while Relay was down (P2P fallback)"
    );

    log::info!("scenario 7: starting zenohd …");
    compose_run(&["start", "zenohd"])?;
    // Drop guard is idempotent if start already succeeded.
    ensure!(
        wait_until(cfg.timeout / 3, || {
            router_zids(sa) >= 1 && router_zids(sb) >= 1
        }),
        "scenario 7: sessions did not see a router after reconnect"
    );
    ensure!(
        peer_zids(sa) == 0 && peer_zids(sb) == 0,
        "scenario 7: peer zids after reconnect (P2P fallback)"
    );

    // Reconnected but muted: settle first so any in-flight gate counters from before the stop
    // are flushed, then feed and require played unchanged.
    settle();
    let played_muted = env_b.counters().played;
    feed_mic(dev_a, &mut k, 50);
    settle();
    ensure!(
        env_b.counters().played == played_muted,
        "scenario 7: mic auto-resumed after reconnect"
    );
    ensure!(
        env_a.voice.control.mic_muted(),
        "scenario 7: mic unmuted itself after reconnect"
    );

    // Explicit unmute + approve resumes.
    env_a.voice.control.set_mic_muted(false);
    env_a.voice.control.request_transmit_approval();
    let played_before_up = env_b.counters().played;
    feed_mic(dev_a, &mut k, 50);
    ensure!(
        wait_until(Duration::from_secs(8), || {
            env_b.counters().played > played_before_up
        }),
        "scenario 7: explicit unmute did not resume send after reconnect"
    );
    log::info!("scenario 7 ok: no P2P; mute-on-loss; no auto-resume; explicit unmute works");
    Ok(())
}
