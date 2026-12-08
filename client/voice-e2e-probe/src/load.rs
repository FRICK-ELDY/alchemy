//! x0154 Phase 2c: Compose voice load / latency (30 peers, 5 simultaneous speakers).
//!
//! Guarantees (recorded, not gated): shared-clock send→mixer latency p50/p95, dropout ratio,
//! admitted wire bandwidth, Ed25519 verify CPU, under baseline and `tc netem` loss/congestion.
//! Non-guarantees: mouth-to-ear, real HMD, host-server Frame co-schedule (spatial sync is noted
//! as out-of-band for this probe; see slice Phase 2c).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::null::NullAudioBackend;
use alchemy_protocol::audio_wire::sign_audio_frame;
use alchemy_protocol::wire_aead::ROOM_KEY_LEN;
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{AudioCheckpoint, AudioFrame};
use alchemy_voice_bus::audio::spawn_audio_bus_with;
use alchemy_voice_bus::audio_env::{
    AudioSignError, VoiceEnv, VoiceFingerprint, VoiceIdentity, VoiceSession,
};
use alchemy_voice_bus::peer_presence::PeerSession;
use alchemy_voice_bus::test_support::{shared_device_factory, speech, TestRuntime};
use alchemy_voice_bus::{DropReason, RxStats};
use alchemy_voice_clip::{VoiceClipConfig, VoiceClipRingBuffer};
use anyhow::{anyhow, bail, ensure, Context, Result};

use crate::{client_time_ms, create_room, env_or, login, Config, Participant};

const PARTICIPANTS: usize = 30;
const SPEAKERS: usize = 5;
const TICK: Duration = Duration::from_millis(20);
/// Cap samples so a long run cannot grow without bound on the rx thread.
const MAX_LATENCY_SAMPLES: usize = 50_000;
const DEFAULT_WARMUP_SECS: u64 = 3;
const DEFAULT_MEASURE_SECS: u64 = 20;
const DEFAULT_LOAD_ROOM: &str = "wanload";

fn load_user(n: usize) -> String {
    format!("voice{n:02}")
}

struct LoadEnv {
    sub: String,
    signer: SigningKey,
    room_id: Arc<str>,
    wire_cap: Arc<str>,
    room_key: Mutex<Arc<[u8; ROOM_KEY_LEN]>>,
    epoch: AtomicU64,
    armed: AtomicBool,
    generation: AtomicU64,
    peers: Mutex<HashMap<String, PeerSession>>,
    voice: TestRuntime,
    /// Preallocated lock-free latency slots (rx thread must stay cheap).
    lat_slots: Box<[AtomicU32]>,
    lat_len: AtomicUsize,
    /// When false, `on_frame_played` is a no-op (measure window closed).
    collect_latency: AtomicBool,
    played: AtomicU64,
    not_playable: AtomicU64,
    bytes_opened: AtomicU64,
    verify_ns: AtomicU64,
    verify_count: AtomicU64,
}

impl LoadEnv {
    fn new(p: &Participant) -> Result<Arc<Self>> {
        let mut ring = VoiceClipRingBuffer::new(VoiceClipConfig::default());
        ring.set_room(&p.room_id)
            .map_err(|e| anyhow!("ring set_room: {e}"))?;
        let lat_slots = (0..MAX_LATENCY_SAMPLES)
            .map(|_| AtomicU32::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Ok(Arc::new(Self {
            sub: p.sub.clone(),
            signer: p.signer.clone(),
            room_id: Arc::from(p.room_id.as_str()),
            wire_cap: Arc::from(p.wire_cap.as_str()),
            room_key: Mutex::new(Arc::new(p.room_key)),
            epoch: AtomicU64::new(p.epoch),
            armed: AtomicBool::new(true),
            generation: AtomicU64::new(1),
            peers: Mutex::new(HashMap::new()),
            voice: TestRuntime::with_ring(ring),
            lat_slots,
            lat_len: AtomicUsize::new(0),
            collect_latency: AtomicBool::new(false),
            played: AtomicU64::new(0),
            not_playable: AtomicU64::new(0),
            bytes_opened: AtomicU64::new(0),
            verify_ns: AtomicU64::new(0),
            verify_count: AtomicU64::new(0),
        }))
    }

    fn add_peer(&self, p: &Participant) {
        self.peers.lock().unwrap_or_else(|e| e.into_inner()).insert(
            p.sub.clone(),
            PeerSession {
                entity_id: 0,
                session_pub: p.session_pub(),
            },
        );
    }

    fn set_collecting(&self, on: bool) {
        self.collect_latency.store(on, Ordering::Release);
    }

    fn take_latencies(&self) -> Vec<u32> {
        let n = self
            .lat_len
            .swap(0, Ordering::AcqRel)
            .min(MAX_LATENCY_SAMPLES);
        let mut out = Vec::with_capacity(n);
        for slot in self.lat_slots.iter().take(n) {
            out.push(slot.load(Ordering::Relaxed));
        }
        out
    }
}

impl VoiceEnv for LoadEnv {
    fn fingerprint(&self) -> VoiceFingerprint {
        let gen = self.generation.load(Ordering::Acquire);
        VoiceFingerprint {
            armed: self.armed.load(Ordering::Acquire),
            generation: gen,
            host_generation: gen,
            epoch: self.epoch.load(Ordering::Acquire),
            session_pub: self.signer.verifying_key().to_bytes(),
        }
    }

    fn session(&self) -> Option<Arc<VoiceSession>> {
        let fp = self.fingerprint();
        if !fp.armed {
            return None;
        }
        Some(Arc::new(VoiceSession {
            fp,
            room_id: Arc::clone(&self.room_id),
            wire_cap: Arc::clone(&self.wire_cap),
            local_sub: self.sub.clone(),
            room_key: Arc::clone(&self.room_key.lock().unwrap_or_else(|e| e.into_inner())),
            epoch: self.epoch.load(Ordering::Acquire),
            session_pub: self.signer.verifying_key().to_bytes(),
        }))
    }

    fn identity(&self) -> Option<VoiceIdentity> {
        Some(VoiceIdentity {
            room_id: Arc::clone(&self.room_id),
            wire_cap: Arc::clone(&self.wire_cap),
            local_sub: self.sub.clone(),
        })
    }

    fn peer_session(&self, sub: &str) -> Option<PeerSession> {
        self.peers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(sub)
            .copied()
    }

    fn sign_frame(&self, s: &VoiceSession, frame: &mut AudioFrame) -> Result<(), AudioSignError> {
        sign_audio_frame(&self.signer, &s.room_id, &s.local_sub, s.epoch, frame)
            .map_err(AudioSignError::Wire)
    }

    fn sign_checkpoint(
        &self,
        s: &VoiceSession,
        ckpt: &mut AudioCheckpoint,
    ) -> Result<(), AudioSignError> {
        alchemy_protocol::audio_wire::sign_audio_checkpoint(
            &self.signer,
            &s.room_id,
            &s.local_sub,
            s.epoch,
            ckpt,
        )
        .map_err(AudioSignError::Wire)
    }

    fn control(&self) -> &alchemy_voice_bus::voice_control::VoiceControl {
        &self.voice.control
    }

    fn ring(&self) -> &Mutex<VoiceClipRingBuffer> {
        &self.voice.ring
    }

    fn peer_distance_m(&self, _sub: &str) -> Option<f32> {
        Some(1.0)
    }

    fn on_rx_stats(&self, stats: &RxStats) {
        self.played.fetch_add(stats.played, Ordering::Relaxed);
        self.not_playable.fetch_add(
            stats.dropped(DropReason::NotPlayable)
                + stats.dropped(DropReason::OutOfOrder)
                + stats.dropped(DropReason::Codec),
            Ordering::Relaxed,
        );
        self.bytes_opened
            .fetch_add(stats.bytes_opened, Ordering::Relaxed);
        self.verify_ns.fetch_add(stats.verify_ns, Ordering::Relaxed);
        self.verify_count
            .fetch_add(stats.verify_count, Ordering::Relaxed);
    }

    fn on_frame_played(&self, timestamp_ms: u64) {
        if !self.collect_latency.load(Ordering::Acquire) {
            return;
        }
        let now = client_time_ms();
        if now < timestamp_ms {
            return;
        }
        let d = (now - timestamp_ms).min(u32::MAX as u64) as u32;
        let i = self.lat_len.fetch_add(1, Ordering::Relaxed);
        if i < MAX_LATENCY_SAMPLES {
            self.lat_slots[i].store(d, Ordering::Relaxed);
        }
    }
}

#[derive(Debug)]
struct ConditionReport {
    name: &'static str,
    samples: usize,
    p50_ms: u32,
    p95_ms: u32,
    played: u64,
    dropout: u64,
    bytes_opened: u64,
    verify_ns: u64,
    verify_count: u64,
    measure_secs: f64,
}

fn percentile(sorted: &[u32], p: f64) -> u32 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn summarize(name: &'static str, envs: &[Arc<LoadEnv>], measure: Duration) -> ConditionReport {
    let mut all = Vec::new();
    let mut played = 0u64;
    let mut dropout = 0u64;
    let mut bytes = 0u64;
    let mut verify_ns = 0u64;
    let mut verify_count = 0u64;
    for e in envs {
        all.extend(e.take_latencies());
        played += e.played.swap(0, Ordering::Relaxed);
        dropout += e.not_playable.swap(0, Ordering::Relaxed);
        bytes += e.bytes_opened.swap(0, Ordering::Relaxed);
        verify_ns += e.verify_ns.swap(0, Ordering::Relaxed);
        verify_count += e.verify_count.swap(0, Ordering::Relaxed);
    }
    all.sort_unstable();
    ConditionReport {
        name,
        samples: all.len(),
        p50_ms: percentile(&all, 0.50),
        p95_ms: percentile(&all, 0.95),
        played,
        dropout,
        bytes_opened: bytes,
        verify_ns,
        verify_count,
        measure_secs: measure.as_secs_f64(),
    }
}

fn print_report(r: &ConditionReport) {
    // Totals are summed across all RX pipelines; also show per-receiver means for the table.
    let n = PARTICIPANTS as f64;
    let bw_kib_s_total = if r.measure_secs > 0.0 {
        (r.bytes_opened as f64 / 1024.0) / r.measure_secs
    } else {
        0.0
    };
    let bw_kib_s_per_rx = bw_kib_s_total / n;
    let verify_ms = r.verify_ns as f64 / 1_000_000.0;
    let verify_pct_total = if r.measure_secs > 0.0 {
        (verify_ms / 1000.0) / r.measure_secs * 100.0
    } else {
        0.0
    };
    let verify_pct_per_rx = verify_pct_total / n;
    println!(
        "voice-load[{}]: samples={} p50_ms={} p95_ms={} played={} \
         jitter_drops={} (loss shows as fewer played, not here) \
         bytes_opened_sum={} recv_KiB_s_per_rx={bw_kib_s_per_rx:.1} \
         verify_ms_sum={verify_ms:.1} verify_cpu_pct_per_rx≈{verify_pct_per_rx:.1} \
         verify_count_sum={} measure_s={:.1} (rates use measure window only)",
        r.name,
        r.samples,
        r.p50_ms,
        r.p95_ms,
        r.played,
        r.dropout,
        r.bytes_opened,
        r.verify_count,
        r.measure_secs
    );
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

/// Reset per-condition accumulators (latencies + counters) without tearing down buses.
fn reset_metrics(envs: &[Arc<LoadEnv>]) {
    for e in envs {
        e.set_collecting(false);
        let _ = e.take_latencies();
        e.played.store(0, Ordering::Relaxed);
        e.not_playable.store(0, Ordering::Relaxed);
        e.bytes_opened.store(0, Ordering::Relaxed);
        e.verify_ns.store(0, Ordering::Relaxed);
        e.verify_count.store(0, Ordering::Relaxed);
    }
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
