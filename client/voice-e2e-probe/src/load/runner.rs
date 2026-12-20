//! Load scenario driver: 30-peer join (with 429 retry), warmup, measurement window, and JSON
//! report emission.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_voice_bus::audio::spawn_audio_bus_with;
use alchemy_voice_bus::test_support::{shared_device_factory, speech};
use anyhow::{bail, ensure, Context, Result};

use crate::http::{create_room, env_or, login, Config};
use crate::participant::Participant;

use super::env::{print_report, reset_metrics, summarize, LoadEnv, PARTICIPANTS};

const SPEAKERS: usize = 5;
const TICK: Duration = Duration::from_millis(20);
const DEFAULT_WARMUP_SECS: u64 = 3;
const DEFAULT_MEASURE_SECS: u64 = 20;
const DEFAULT_LOAD_ROOM: &str = "wanload";

fn load_user(n: usize) -> String {
    format!("voice{n:02}")
}

fn feed_speakers(devices: &[Arc<Mutex<NullAudioBackend>>], for_how_long: Duration) -> Result<()> {
    let end = Instant::now() + for_how_long;
    let mut k = 0usize;
    while Instant::now() < end {
        for dev in devices {
            dev.lock()
                .unwrap_or_else(|e| e.into_inner())
                .feed_capture(&speech(k));
        }
        k = k.wrapping_add(1);
        thread::sleep(TICK);
    }
    Ok(())
}

pub(crate) fn run() -> Result<()> {
    let mut cfg = Config::from_env()?;
    // Prefer a dedicated room so functional wanv state cannot collide.
    if std::env::var_os("VOICE_ROOM_ID").is_none() {
        cfg.room_id = DEFAULT_LOAD_ROOM.to_owned();
    }
    let warmup = Duration::from_secs(
        env_or("VOICE_LOAD_WARMUP_SECS", &DEFAULT_WARMUP_SECS.to_string())
            .parse()
            .context("VOICE_LOAD_WARMUP_SECS")?,
    );
    let measure = Duration::from_secs(
        env_or("VOICE_LOAD_MEASURE_SECS", &DEFAULT_MEASURE_SECS.to_string())
            .parse()
            .context("VOICE_LOAD_MEASURE_SECS")?,
    );
    let condition = env_or("VOICE_LOAD_CONDITION", "baseline");
    ensure!(PARTICIPANTS >= SPEAKERS, "PARTICIPANTS must be ≥ SPEAKERS");

    log::info!(
        "voice-e2e-probe load (x0154 2c): zenoh={} room={} peers={PARTICIPANTS} speakers={SPEAKERS} condition={condition}",
        cfg.zenoh_connect,
        cfg.room_id
    );

    // Room must exist before Room Token mint. voice01 logs in once to create, then every
    // participant (including voice01) joins — with load-overlay limits (60/10s) the extra
    // login is fine; retries cover residual 429.
    let owner_name = load_user(1);
    let owner_access = login_with_retry(&cfg.auth_url, &owner_name, &cfg.password)
        .with_context(|| format!("login {owner_name} (is seeds voice01..voice30 present?)"))?;
    create_room_with_retry(&cfg.world_url, &owner_access, &cfg.room_id)?;

    let mut participants = Vec::with_capacity(PARTICIPANTS);
    for n in 1..=PARTICIPANTS {
        let name = load_user(n);
        // Pace past short-window IP limits if overlay is missing; with overlay (60/10s)
        // this stays polite and reduces login burn on join retries.
        if n > 1 {
            thread::sleep(Duration::from_millis(350));
        }
        participants.push(join_with_retry(&cfg, &name).with_context(|| {
            format!("join {name} (load overlay AUTH_/WORLD_RATE_LIMIT_* required on Mix.env=dev)")
        })?);
    }
    for p in &participants {
        ensure!(!p.allow_p2p, "{}: allow_p2p must be false", p.name);
        ensure!(
            p.epoch == participants[0].epoch && p.room_key == participants[0].room_key,
            "{}: room key / epoch mismatch vs voice01",
            p.name
        );
    }

    let mut sessions = Vec::with_capacity(PARTICIPANTS);
    let mut envs = Vec::with_capacity(PARTICIPANTS);
    let mut devices = Vec::with_capacity(PARTICIPANTS);
    for p in &participants {
        sessions.push(p.open_zenoh(&cfg.zenoh_connect)?);
        envs.push(LoadEnv::new(p)?);
        devices.push(Arc::new(Mutex::new(NullAudioBackend::new())));
    }
    for (i, env) in envs.iter().enumerate() {
        for (j, p) in participants.iter().enumerate() {
            if i != j {
                env.add_peer(p);
            }
        }
    }
    for i in 0..PARTICIPANTS {
        spawn_audio_bus_with(
            sessions[i].clone(),
            Arc::clone(&envs[i]),
            shared_device_factory(Arc::clone(&devices[i])),
        )
        .with_context(|| format!("{} voice bus", participants[i].name))?;
    }
    for env in envs.iter().take(SPEAKERS) {
        env.voice.control.set_mic_muted(false);
        env.voice.control.request_transmit_approval();
    }

    let speaker_devs: Vec<_> = devices.iter().take(SPEAKERS).cloned().collect();
    log::info!("load warmup {warmup:?} …");
    feed_speakers(&speaker_devs, warmup)?;
    // Flush the last GATE_LOG_INTERVAL into on_rx_stats, then discard so measure counters
    // do not inherit warmup played / bytes / verify.
    thread::sleep(alchemy_voice_bus::GATE_LOG_INTERVAL + Duration::from_millis(800));
    reset_metrics(&envs);

    log::info!("load measure {measure:?} (condition={condition}) …");
    for env in &envs {
        env.set_collecting(true);
    }
    feed_speakers(&speaker_devs, measure)?;
    // Close the sample window before mute/drain so tail frames do not inflate p95.
    for env in &envs {
        env.set_collecting(false);
    }
    for env in envs.iter().take(SPEAKERS) {
        env.voice.control.set_mic_muted(true);
    }
    // Drain only for the last on_rx_stats interval — not part of rate denominators.
    thread::sleep(alchemy_voice_bus::GATE_LOG_INTERVAL + Duration::from_millis(800));

    let report = summarize(condition_name(&condition)?, &envs, measure);
    ensure!(
        report.samples > 0,
        "load: no latency samples (played={}); is Relay delivering audio?",
        report.played
    );
    ensure!(
        report.played > 0,
        "load: played=0 under condition {}",
        report.name
    );
    print_report(&report);
    // Machine-readable one-liner for the smoke script / CI artifact.
    let per = PARTICIPANTS as f64;
    let recv_kib_s_per_rx = if report.measure_secs > 0.0 {
        (report.bytes_opened as f64 / 1024.0) / report.measure_secs / per
    } else {
        0.0
    };
    let verify_cpu_pct_per_rx = if report.measure_secs > 0.0 {
        (report.verify_ns as f64 / 1_000_000_000.0) / report.measure_secs * 100.0 / per
    } else {
        0.0
    };
    println!(
        "VOICE_LOAD_JSON={{\"condition\":\"{}\",\"participants\":{PARTICIPANTS},\"speakers\":{SPEAKERS},\
         \"samples\":{},\"p50_ms\":{},\"p95_ms\":{},\"played\":{},\"jitter_drops\":{},\
         \"bytes_opened_sum\":{},\"recv_kib_s_per_rx\":{recv_kib_s_per_rx:.3},\
         \"verify_ns_sum\":{},\"verify_cpu_pct_per_rx\":{verify_cpu_pct_per_rx:.3},\
         \"verify_count_sum\":{},\"measure_secs\":{:.3}}}",
        report.name,
        report.samples,
        report.p50_ms,
        report.p95_ms,
        report.played,
        report.dropout,
        report.bytes_opened,
        report.verify_ns,
        report.verify_count,
        report.measure_secs
    );
    log::info!(
        "load ok: condition={} p50={}ms p95={}ms samples={}",
        report.name,
        report.p50_ms,
        report.p95_ms,
        report.samples
    );
    Ok(())
}

fn condition_name(raw: &str) -> Result<&'static str> {
    match raw {
        "baseline" => Ok("baseline"),
        "loss" => Ok("loss"),
        "congested" => Ok("congested"),
        other => bail!("VOICE_LOAD_CONDITION unknown: {other} (baseline|loss|congested)"),
    }
}

fn is_rate_limited(err: &anyhow::Error) -> bool {
    // ureq 2.x Display: "<url>: status code 429"
    format!("{err:#}").contains("status code 429")
}

/// Login with backoff on HTTP 429 (Compose short-window IP limit).
fn login_with_retry(auth_url: &str, user: &str, password: &str) -> Result<String> {
    const ATTEMPTS: u32 = 8;
    let mut last_429 = None;
    for attempt in 1..=ATTEMPTS {
        match login(auth_url, user, password) {
            Ok(tok) => return Ok(tok),
            Err(err) if is_rate_limited(&err) => {
                last_429 = Some(err);
                if attempt < ATTEMPTS {
                    let wait = Duration::from_millis(500 * u64::from(attempt));
                    log::warn!("login {user}: 429, retry {attempt}/{ATTEMPTS} after {wait:?}");
                    thread::sleep(wait);
                }
            }
            Err(err) => return Err(err),
        }
    }
    match last_429 {
        Some(err) => Err(err).context(format!("login {user}: exhausted 429 retries")),
        None => bail!("login {user}: exhausted retries without error"),
    }
}

fn create_room_with_retry(world_url: &str, access: &str, room_id: &str) -> Result<()> {
    const ATTEMPTS: u32 = 8;
    let mut last_429 = None;
    for attempt in 1..=ATTEMPTS {
        match create_room(world_url, access, room_id) {
            Ok(()) => return Ok(()),
            Err(err) if is_rate_limited(&err) => {
                last_429 = Some(err);
                if attempt < ATTEMPTS {
                    let wait = Duration::from_millis(500 * u64::from(attempt));
                    log::warn!(
                        "create room {room_id}: 429, retry {attempt}/{ATTEMPTS} after {wait:?}"
                    );
                    thread::sleep(wait);
                }
            }
            Err(err) => return Err(err),
        }
    }
    match last_429 {
        Some(err) => Err(err).context(format!("create room {room_id}: exhausted 429 retries")),
        None => bail!("create room {room_id}: exhausted retries without error"),
    }
}

/// [`Participant::join`] with backoff on login / room-token 429.
/// Retries the whole join (login + token); join pacing above keeps login burn low.
fn join_with_retry(cfg: &Config, name: &str) -> Result<Participant> {
    const ATTEMPTS: u32 = 8;
    let mut last_429 = None;
    for attempt in 1..=ATTEMPTS {
        match Participant::join(cfg, name, true) {
            Ok(p) => return Ok(p),
            Err(err) if is_rate_limited(&err) => {
                last_429 = Some(err);
                if attempt < ATTEMPTS {
                    let wait = Duration::from_millis(750 * u64::from(attempt));
                    log::warn!("join {name}: 429, retry {attempt}/{ATTEMPTS} after {wait:?}");
                    thread::sleep(wait);
                }
            }
            Err(err) => return Err(err),
        }
    }
    match last_429 {
        Some(err) => Err(err).context(format!("join {name}: exhausted 429 retries")),
        None => bail!("join {name}: exhausted retries without error"),
    }
}
