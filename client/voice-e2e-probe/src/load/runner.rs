//! Load scenario driver: N-peer join (with 429 retry), optional deterministic loss/jitter
//! injection and 30 Hz Frame co-runner, warmup, measurement window, and JSON/CSV report emission.

use std::env;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_voice_bus::audio::{spawn_audio_bus_with, spawn_audio_bus_with_tx_hook, TxAction};
use alchemy_voice_bus::test_support::{shared_device_factory, speech};
use anyhow::{bail, ensure, Context, Result};
use zenoh::Wait;

use crate::http::{create_room, env_or, login, unique_suffix, Config};
use crate::participant::Participant;

use super::env::{
    reset_metrics, summarize, LoadEnv, SummaryParams, DEFAULT_PARTICIPANTS, MAX_PARTICIPANTS,
};
use super::fault::{FaultConfig, FaultInjector, DEFAULT_FAULT_SEED};
use super::frame_bg::{FrameCoConfig, FrameCoRunner, FrameCoStats, DEFAULT_FRAME_BYTES};
use super::report::{build_profile, sanitize_label};

const DEFAULT_SPEAKERS: usize = 5;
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

struct LoadOptions {
    participants: usize,
    speakers: usize,
    warmup_secs: u64,
    measure_secs: u64,
    condition: String,
    run_id: String,
    fault: FaultConfig,
    frame: FrameCoConfig,
    json_out: Option<PathBuf>,
    csv_out: Option<PathBuf>,
}

impl LoadOptions {
    fn from_env() -> Result<Self> {
        let participants: usize =
            env_or("VOICE_LOAD_PARTICIPANTS", &DEFAULT_PARTICIPANTS.to_string())
                .parse()
                .context("VOICE_LOAD_PARTICIPANTS")?;
        ensure!(
            (2..=MAX_PARTICIPANTS).contains(&participants),
            "VOICE_LOAD_PARTICIPANTS must be within 2..={MAX_PARTICIPANTS} (got {participants})"
        );
        let speakers: usize = env_or("VOICE_LOAD_SPEAKERS", &DEFAULT_SPEAKERS.to_string())
            .parse()
            .context("VOICE_LOAD_SPEAKERS")?;
        ensure!(
            (1..=participants).contains(&speakers),
            "VOICE_LOAD_SPEAKERS must be within 1..={participants} (got {speakers})"
        );
        let warmup_secs: u64 = env_or("VOICE_LOAD_WARMUP_SECS", &DEFAULT_WARMUP_SECS.to_string())
            .parse()
            .context("VOICE_LOAD_WARMUP_SECS")?;
        let measure_secs: u64 =
            env_or("VOICE_LOAD_MEASURE_SECS", &DEFAULT_MEASURE_SECS.to_string())
                .parse()
                .context("VOICE_LOAD_MEASURE_SECS")?;
        ensure!(measure_secs > 0, "VOICE_LOAD_MEASURE_SECS must be > 0");

        let raw_cond = env_or("VOICE_LOAD_CONDITION", "baseline");
        let condition = validate_condition(&raw_cond)?;
        let raw_run_id = env::var("VOICE_LOAD_RUN_ID")
            .unwrap_or_else(|_| format!("vl-{}-{}", build_profile(), unique_suffix()));
        let run_id = sanitize_label(&raw_run_id, "vl-run");

        let seed: u64 = env_or("VOICE_LOAD_SEED", &DEFAULT_FAULT_SEED.to_string())
            .parse()
            .context("VOICE_LOAD_SEED")?;
        let loss_pct: f64 = env_or("VOICE_LOAD_LOSS_PCT", "0")
            .parse()
            .context("VOICE_LOAD_LOSS_PCT")?;
        let jitter_ms: u32 = env_or("VOICE_LOAD_JITTER_MS", "0")
            .parse()
            .context("VOICE_LOAD_JITTER_MS")?;
        let fault = FaultConfig::new(seed, loss_pct, jitter_ms)?;

        let frame_hz: u32 = env_or("VOICE_LOAD_FRAME_HZ", "0")
            .parse()
            .context("VOICE_LOAD_FRAME_HZ")?;
        let frame_bytes: usize = env_or("VOICE_LOAD_FRAME_BYTES", &DEFAULT_FRAME_BYTES.to_string())
            .parse()
            .context("VOICE_LOAD_FRAME_BYTES")?;
        let frame = FrameCoConfig::new(frame_hz, frame_bytes)?;

        let json_out = env::var_os("VOICE_LOAD_JSON_OUT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let csv_out = env::var_os("VOICE_LOAD_CSV_OUT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);

        Ok(Self {
            participants,
            speakers,
            warmup_secs,
            measure_secs,
            condition,
            run_id,
            fault,
            frame,
            json_out,
            csv_out,
        })
    }
}

pub(crate) fn run() -> Result<()> {
    let mut cfg = Config::from_env()?;
    // Prefer a dedicated room so functional wanv state cannot collide.
    if env::var_os("VOICE_ROOM_ID").is_none() {
        cfg.room_id = DEFAULT_LOAD_ROOM.to_owned();
    }
    let opts = LoadOptions::from_env()?;
    let warmup = Duration::from_secs(opts.warmup_secs);
    let measure = Duration::from_secs(opts.measure_secs);

    log::info!(
        "voice-e2e-probe load (s-1114): profile={} zenoh={} peers={} speakers={} \
         condition={} loss_pct={} jitter_ms={} seed={} frame_hz={}",
        build_profile(),
        cfg.zenoh_connect,
        opts.participants,
        opts.speakers,
        opts.condition,
        opts.fault.loss_pct,
        opts.fault.jitter_ms,
        opts.fault.seed,
        opts.frame.hz,
    );

    // Room must exist before Room Token mint. voice01 logs in once to create, then every
    // participant (including voice01) joins — with load-overlay limits (60/10s) the extra
    // login is fine; retries cover residual 429.
    let owner_name = load_user(1);
    let owner_access = login_with_retry(&cfg.auth_url, &owner_name, &cfg.password)
        .with_context(|| format!("login {owner_name} (is seeds voice01..voice30 present?)"))?;
    create_room_with_retry(&cfg.world_url, &owner_access, &cfg.room_id)?;

    let mut participants = Vec::with_capacity(opts.participants);
    for n in 1..=opts.participants {
        let name = load_user(n);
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

    let mut sessions = Vec::with_capacity(opts.participants);
    let mut envs = Vec::with_capacity(opts.participants);
    let mut devices = Vec::with_capacity(opts.participants);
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

    for i in 0..opts.participants {
        let factory = shared_device_factory(Arc::clone(&devices[i]));
        if i < opts.speakers && !opts.fault.is_noop() {
            let mut injector = FaultInjector::for_stream(opts.fault, i as u64);
            let env_for_hook = Arc::clone(&envs[i]);
            let hook = Box::new(move |_envelope: &[u8]| {
                let action = injector.next_action();
                if matches!(action, TxAction::Drop) {
                    env_for_hook.record_injected_tx_drop();
                }
                action
            });
            spawn_audio_bus_with_tx_hook(sessions[i].clone(), Arc::clone(&envs[i]), factory, hook)
                .with_context(|| format!("{} voice bus (fault hook)", participants[i].name))?;
        } else {
            spawn_audio_bus_with(sessions[i].clone(), Arc::clone(&envs[i]), factory)
                .with_context(|| format!("{} voice bus", participants[i].name))?;
        }
    }

    let frame_runner = if opts.frame.is_enabled() {
        let host_participant = join_host_with_retry(&cfg, &owner_name)
            .context("join owner as host for Frame co-runner")?;
        let host_session = host_participant.open_zenoh(&cfg.zenoh_connect)?;
        Some(FrameCoRunner::start(
            host_session,
            &sessions,
            &participants[0].room_id,
            &participants[0].wire_cap,
            participants[0].room_key,
            participants[0].epoch,
            opts.frame,
        )?)
    } else {
        None
    };

    for env in envs.iter().take(opts.speakers) {
        env.voice.control.set_mic_muted(false);
        env.voice.control.request_transmit_approval();
    }

    let speaker_devs: Vec<_> = devices.iter().take(opts.speakers).cloned().collect();
    log::info!("load warmup {warmup:?} …");
    feed_speakers(&speaker_devs, warmup)?;
    // Flush the last GATE_LOG_INTERVAL into on_rx_stats, then discard so measure counters
    // do not inherit warmup played / bytes / verify.
    thread::sleep(alchemy_voice_bus::GATE_LOG_INTERVAL + Duration::from_millis(800));
    reset_metrics(&envs);
    if let Some(ref fr) = frame_runner {
        fr.reset();
    }

    log::info!("load measure {measure:?} (condition={}) …", opts.condition);
    for env in &envs {
        env.set_collecting(true);
    }
    if let Some(ref fr) = frame_runner {
        fr.set_collecting(true);
    }
    feed_speakers(&speaker_devs, measure)?;
    // Close the sample window before mute/drain so tail frames do not inflate p95.
    for env in &envs {
        env.set_collecting(false);
    }
    if let Some(ref fr) = frame_runner {
        fr.set_collecting(false);
    }
    for env in envs.iter().take(opts.speakers) {
        env.voice.control.set_mic_muted(true);
    }
    // Drain only for the last on_rx_stats interval — not part of rate denominators.
    thread::sleep(alchemy_voice_bus::GATE_LOG_INTERVAL + Duration::from_millis(800));

    let frame_stats = match frame_runner {
        Some(fr) => {
            let stats = fr.stats();
            fr.stop();
            stats
        }
        None => FrameCoStats::default(),
    };

    let report = summarize(
        SummaryParams {
            run_id: opts.run_id,
            condition: opts.condition,
            participants: opts.participants,
            speakers: opts.speakers,
            warmup_secs: opts.warmup_secs,
            measure,
            fault: opts.fault,
            frame: opts.frame,
            frame_stats,
        },
        &envs,
    );

    for env in &envs {
        env.voice.on_room_left();
    }
    for s in sessions {
        let _ = s.close().wait();
    }

    ensure!(
        report.samples > 0 || opts.fault.loss_pct >= 100.0,
        "load: no latency samples (played={}); is Relay delivering audio?",
        report.played
    );
    ensure!(
        report.played > 0 || opts.fault.loss_pct >= 100.0,
        "load: played=0 under condition {}",
        report.condition
    );

    report.print_summary();
    let json_line = report.to_json_line()?;
    if let Some(ref path) = opts.json_out {
        report.write_json_file(path)?;
    }
    if let Some(ref path) = opts.csv_out {
        report.append_csv_file(path)?;
    }
    // Machine-readable one-liner for the smoke script / CI artifact.
    println!("VOICE_LOAD_JSON={json_line}");
    log::info!(
        "load ok: condition={} profile={} p50={}ms p95={}ms p99={}ms max={}ms samples={}",
        report.condition,
        report.build_profile,
        report.p50_ms,
        report.p95_ms,
        report.p99_ms,
        report.max_ms,
        report.samples
    );
    Ok(())
}

fn validate_condition(raw: &str) -> Result<String> {
    match raw {
        "baseline" | "loss" | "congested" | "synthetic" => Ok(raw.to_owned()),
        other => bail!("VOICE_LOAD_CONDITION unknown: {other} (baseline|loss|congested|synthetic)"),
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

/// [`Participant::join_as_host`] with backoff on login / room-token 429.
fn join_host_with_retry(cfg: &Config, name: &str) -> Result<Participant> {
    const ATTEMPTS: u32 = 8;
    let mut last_429 = None;
    for attempt in 1..=ATTEMPTS {
        match Participant::join_as_host(cfg, name) {
            Ok(p) => return Ok(p),
            Err(err) if is_rate_limited(&err) => {
                last_429 = Some(err);
                if attempt < ATTEMPTS {
                    let wait = Duration::from_millis(750 * u64::from(attempt));
                    log::warn!("join host {name}: 429, retry {attempt}/{ATTEMPTS} after {wait:?}");
                    thread::sleep(wait);
                }
            }
            Err(err) => return Err(err),
        }
    }
    match last_429 {
        Some(err) => Err(err).context(format!("join host {name}: exhausted 429 retries")),
        None => bail!("join host {name}: exhausted retries without error"),
    }
}
