//! Zenoh voice bus: receive subscriber thread + 20 ms voice thread (x0151).
//!
//! Guarantees:
//! - One drop-oldest `RingChannel` subscriber on `…/audio/*` bounds the room-wide receive queue;
//!   overload loses the **oldest** audio first and never blocks space sync or the audio device
//!   (the subscriber thread only runs the gate in `audio_rx`; device callbacks are
//!   lock-free rings owned by `audio-io`).
//! - Publishing uses `CongestionControl::Drop` on `…/audio/{local_sub}`; the send path is
//!   `audio_tx` (mic unmuted + transmit gate open + armed only).
//! - Both threads hold Zenoh handles that only keep a `WeakSession` (the strong `Session` clone
//!   is dropped after declaring), so closing the session ends them; they also stop when the
//!   [`crate::voice_control::VoiceControl`] lifecycle moves on (Leave or a newer
//!   [`spawn_audio_bus_with`]), at which point the voice thread drops its audio streams. The
//!   report ring is cleared by [`crate::voice_control::leave_room`].
//! - Audio failure never fails the room bus: [`spawn_audio_bus_with`] errors are logged by the
//!   caller.
//! - Rejections are aggregated and logged every [`GATE_LOG_INTERVAL`] (counts only; no audio,
//!   keys or URLs); the same counters go to [`VoiceEnv::on_rx_stats`].
//! - A lost or unavailable playback stream is reopened by the voice thread (backoff) and its
//!   loss / reopen is logged; see `OutputWatch`.
//!
//! Non-guarantees: delivery or ordering on the wire, latency over WAN (TCP), device selection UI
//! (x0152), that the OS grants microphone access, `ZENOH` ACL decisions, and microphone recovery
//! (a lost capture stream is logged only; reopening it needs a new transmit approval). Relay loss
//! (x0154 Phase 2b) is detected by `routers_zid` going empty after a prior sighting (and by a
//! Failed put while live); sub-tick flaps that never present an empty sample are not guaranteed
//! to mute. Neither path opens a peer / P2P link.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::backend::{DeviceEvent, DeviceSelector, OutputHealth};
use alchemy_audio_io::engine::{StreamState, VoiceIo};
use alchemy_audio_io::error::Direction;
use alchemy_audio_io::gate::GateState;
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::{
    audio_key, audio_wildcard_key, validate_audio_sender_sub, validate_room_id, validate_wire_cap,
};
use anyhow::{Context, Result};
use zenoh::handlers::RingChannel;
use zenoh::qos::CongestionControl;
use zenoh::Wait;

use alchemy_audio_io::gate::BlockReason;

use crate::audio_env::VoiceEnv;
use crate::audio_rx::{DropReason, RingSlot, RxConfig, RxPipeline};
use crate::audio_tx::{AudioSink, SinkError, TxPath, TxStep};
use crate::voice_control::{DeviceRow, DeviceSelectRequest, DeviceSnapshot, MAX_DEVICE_ROWS};
use crate::GATE_LOG_INTERVAL;

/// Room-wide receive queue (samples). Full ⇒ the oldest sample is dropped.
const RX_QUEUE_SAMPLES: usize = 256;
/// Voice tick: one Opus frame.
const TICK: Duration = Duration::from_millis(20);
/// Maintenance cadence in ticks (≈ 1 s): device events, GC, ring prune.
const MAINTENANCE_TICKS: u32 = 50;
/// How often the subscriber thread wakes to check the lifecycle when idle.
const RX_POLL: Duration = Duration::from_millis(100);

/// Raises the shared stop flag when the owning thread ends (return, break or panic).
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Builds the audio device layer **on the voice thread** (backends are not `Send`).
pub type VoiceIoFactory = Box<dyn FnOnce() -> VoiceIo + Send>;

/// Zenoh publisher as an [`AudioSink`].
struct ZenohSink {
    publisher: zenoh::pubsub::Publisher<'static>,
}

impl AudioSink for ZenohSink {
    fn put(&mut self, envelope: &[u8]) -> Result<(), SinkError> {
        match self.publisher.put(envelope).wait() {
            Ok(()) => Ok(()),
            Err(err) if error_chain_has_session_closed(err.as_ref()) => Err(SinkError::Closed),
            Err(err) => {
                log::debug!("voice put failed: {err}");
                Err(SinkError::Failed)
            }
        }
    }
}

/// Typed signal first; Display substring is the last resort for wrapped Zenoh errors.
fn error_chain_has_session_closed(err: &(dyn std::error::Error + 'static)) -> bool {
    use zenoh::session::SessionClosedError;
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if e.is::<SessionClosedError>() {
            return true;
        }
        cur = e.source();
    }
    format!("{err}")
        .to_ascii_lowercase()
        .contains("session closed")
}

/// Start the voice bus for the room `env` has just joined, on the device layer `io_factory` builds
/// (the client passes real devices; tests and the E2E probe a headless backend). Refuses an
/// identity whose room id, wire_cap or local sub would not form a literal key expression
/// (e.g. `*`, `$*`, `/`).
pub fn spawn_audio_bus_with<E: VoiceEnv>(
    session: zenoh::Session,
    env: Arc<E>,
    io_factory: VoiceIoFactory,
) -> Result<()> {
    let id = env.control().begin_lifecycle();
    let ident = env
        .identity()
        .context("voice bus: no room identity (not joined)")?;
    validate_room_id(&ident.room_id)
        .map_err(|e| anyhow::anyhow!("voice bus: invalid room id ({e:?})"))?;
    validate_wire_cap(&ident.wire_cap)
        .map_err(|e| anyhow::anyhow!("voice bus: invalid wire_cap ({e:?})"))?;
    validate_audio_sender_sub(&ident.local_sub)
        .map_err(|e| anyhow::anyhow!("voice bus: invalid local sub ({e:?})"))?;
    env.ring()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .set_room(&ident.room_id)
        .map_err(|e| anyhow::anyhow!("voice ring set_room: {e}"))?;

    let sub_key = audio_wildcard_key(&ident.room_id, &ident.wire_cap);
    let pub_key = audio_key(&ident.room_id, &ident.wire_cap, &ident.local_sub);
    let subscriber = session
        .declare_subscriber(sub_key)
        .with(RingChannel::new(RX_QUEUE_SAMPLES))
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber audio failed: {e}"))?;
    let publisher = session
        .declare_publisher(pub_key)
        .congestion_control(CongestionControl::Drop)
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_publisher audio failed: {e}"))?;
    // Voice thread keeps a Session clone to poll `routers_zid` (a successful `put` does not mean
    // the Relay is up — Zenoh may return Ok with nowhere to forward). Leave bumps lifecycle first;
    // the voice thread then drops its clone. Pub/sub handles still hold only WeakSession.
    let session_watch = session.clone();
    drop(session);

    let rx = Arc::new(Mutex::new(RxPipeline::new(RxConfig::default())));
    // The subscriber thread sees the Zenoh session close (`recv` error); the voice thread has no
    // Zenoh call that would tell it, so the subscriber thread raises this flag on its way out.
    let stop = Arc::new(AtomicBool::new(false));

    let rx_env = Arc::clone(&env);
    let rx_pipeline = Arc::clone(&rx);
    let rx_stop = StopOnDrop(Arc::clone(&stop));
    thread::Builder::new()
        .name("zenoh-audio-rx".into())
        .spawn(move || {
            let _stop_on_exit = rx_stop;
            log::info!("subscribed to voice (drop-oldest queue; Fast Discard gate)");
            let mut slot = RingSlot::new();
            let mut ring_rejected = 0u64;
            let mut next_log = Instant::now() + GATE_LOG_INTERVAL;
            loop {
                if rx_env.control().lifecycle() != id {
                    break;
                }
                match subscriber.recv_timeout(RX_POLL) {
                    Ok(Some(sample)) => {
                        let key = sample.key_expr().as_str();
                        let zbytes = sample.payload();
                        {
                            // The payload is copied (if Zenoh holds it in pieces) only after the
                            // cheap gates passed, and the pipeline lock is released before the
                            // report ring is touched.
                            let mut pipe = rx_pipeline.lock().unwrap_or_else(|p| p.into_inner());
                            pipe.ingest_lazy(
                                &*rx_env,
                                key,
                                zbytes.len(),
                                || zbytes.to_bytes(),
                                Instant::now(),
                                &mut slot,
                            );
                        }
                        slot.push(&*rx_env);
                        ring_rejected += slot.take_rejected();
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
                if Instant::now() >= next_log {
                    next_log = Instant::now() + GATE_LOG_INTERVAL;
                    let stats = rx_pipeline
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .take_stats();
                    rx_env.on_rx_stats(&stats);
                    let rejected = stats.rejected_total();
                    let ring_refused = std::mem::take(&mut ring_rejected);
                    if rejected > 0 || ring_refused > 0 {
                        log::info!(
                            "voice rx gate: played={} rejected={rejected} silenced={} aead={} bad_sig={} unknown_peer={} budget={} replay={} too_large={} ring_refused={ring_refused} (last ~5s)",
                            stats.played,
                            stats.dropped(DropReason::Silenced) + stats.dropped(DropReason::SilencedLate),
                            stats.dropped(DropReason::Aead),
                            stats.dropped(DropReason::BadSig),
                            stats.dropped(DropReason::UnknownPeer),
                            stats.dropped(DropReason::BudgetRoom) + stats.dropped(DropReason::BudgetPeer),
                            stats.dropped(DropReason::Replay),
                            stats.dropped(DropReason::TooLarge),
                        );
                    }
                }
            }
            log::info!("voice rx thread stopped");
        })
        .context("spawn voice rx thread")?;

    let voice_env = Arc::clone(&env);
    thread::Builder::new()
        .name("voice-io".into())
        .spawn(move || {
            let io = io_factory();
            let mut sink = ZenohSink { publisher };
            run_voice_loop(
                &*voice_env,
                rx,
                io,
                &mut sink,
                id,
                &stop,
                Some(session_watch),
            );
            log::info!("voice thread stopped");
        })
        .context("spawn voice thread")?;
    Ok(())
}

/// 20 ms voice loop until the lifecycle moves on or the sink reports the session closed.
pub(crate) fn run_voice_loop(
    env: &dyn VoiceEnv,
    rx: Arc<Mutex<RxPipeline>>,
    mut io: VoiceIo,
    sink: &mut dyn AudioSink,
    id: u64,
    stop: &AtomicBool,
    session_watch: Option<zenoh::Session>,
) {
    let mut tx = match TxPath::new() {
        Ok(tx) => tx,
        Err(err) => {
            log::warn!("voice: encoder unavailable ({err}); voice disabled");
            return;
        }
    };
    let mut out_l = vec![0.0f32; FRAME_SAMPLES];
    let mut out_r = vec![0.0f32; FRAME_SAMPLES];
    let mut ticks = 0u32;
    let mut next = Instant::now();
    let mut next_log = Instant::now() + GATE_LOG_INTERVAL;
    let mut output = OutputWatch::new(Instant::now());
    let mut relay = RelayWatch::default();
    loop {
        if env.control().lifecycle() != id || stop.load(Ordering::Acquire) {
            break;
        }
        let now = Instant::now();
        if now < next {
            thread::sleep(next - now);
        }
        next += TICK;
        // Fell far behind (suspend / stall): resync instead of bursting.
        if Instant::now() > next + TICK * 5 {
            next = Instant::now() + TICK;
        }
        match voice_tick(env, &rx, &mut io, &mut tx, sink, &mut out_l, &mut out_r) {
            TxStep::Closed => break,
            TxStep::Continue | TxStep::RelayLost => {}
        }
        // Poll every tick while live: a ~1 s maintenance gap would miss a short disconnect /
        // reconnect and leave the mic open (x0154 Phase 2b).
        if let Some(session) = session_watch.as_ref() {
            if !env.control().mic_muted() {
                relay.poll(session, env, &mut io);
            }
        }
        ticks = ticks.wrapping_add(1);
        if ticks.is_multiple_of(MAINTENANCE_TICKS) {
            maintenance(
                env,
                &rx,
                &mut io,
                &mut output,
                session_watch.as_ref(),
                &mut relay,
            );
        }
        if Instant::now() >= next_log {
            next_log = Instant::now() + GATE_LOG_INTERVAL;
            output.log_status(&io, Instant::now());
            let t = tx.take_stats();
            if t.frames_sent
                + t.checkpoints_sent
                + t.sign_failed
                + t.seal_failed
                + t.stale_dropped
                + t.sink_failed
                + t.codec_errors
                > 0
            {
                log::info!(
                    "voice tx: frames={} checkpoints={} dtx={} sign_failed={} seal_failed={} stale={} sink_failed={} codec_errors={} (last ~5s)",
                    t.frames_sent,
                    t.checkpoints_sent,
                    t.dtx_frames,
                    t.sign_failed,
                    t.seal_failed,
                    t.stale_dropped,
                    t.sink_failed,
                    t.codec_errors
                );
            }
        }
    }
}

/// One 20 ms step: approvals → send → mix → playback. Exposed for deterministic tests.
pub(crate) fn voice_tick(
    env: &dyn VoiceEnv,
    rx: &Mutex<RxPipeline>,
    io: &mut VoiceIo,
    tx: &mut TxPath,
    sink: &mut dyn AudioSink,
    out_l: &mut [f32],
    out_r: &mut [f32],
) -> TxStep {
    if env.control().take_transmit_approval_request() {
        if let Err(err) = io.approve_transmit() {
            log::warn!("voice: transmit approval refused: {err}");
        }
    }
    let want_test = env.control().mic_test_wanted();
    if io.mic_test() != want_test {
        io.set_mic_test(want_test);
    }
    let step = tx.step(io, env, sink, Instant::now());
    if step == TxStep::RelayLost {
        // Put failed while live: control is already muted; close the gate so reconnect + unmute
        // without a fresh approve cannot send (x0154 Phase 2b / #526).
        io.revoke_transmit(BlockReason::RelayLost);
        log::warn!("voice: Relay put failed — mic muted, transmit gate closed until re-approve");
    }

    let mut pipe = rx.lock().unwrap_or_else(|p| p.into_inner());
    // A generation change must silence playback even when no sample arrives to trigger it.
    pipe.refresh(env);
    let active = pipe.mix_frame(env, env.control().master_volume(), out_l, out_r);
    let flushed = pipe.take_playback_flush();
    drop(pipe);
    if flushed {
        // Mute / block / key change: what was already mixed for the device must not be heard.
        io.silence_playback();
    }
    if active {
        io.play_stereo(out_l, out_r);
    }
    publish_self_mic_from_io(env, io);
    step
}

fn publish_self_mic_from_io(env: &dyn VoiceEnv, io: &VoiceIo) {
    let gate = io.gate_state();
    let gate_open = matches!(gate, GateState::Open);
    // RelayLost is a policy mute with TransmitHaltNotice — keep SelfMicState::Muted so the
    // Mic button stays an unmute affordance (#526). Device / permission faults stay Unavailable.
    let unavailable = match gate {
        GateState::Closed(BlockReason::InputDeviceLost)
        | GateState::Closed(BlockReason::PermissionDenied)
        | GateState::Closed(BlockReason::NoInputDevice) => true,
        _ => !io.input_state().is_active() && !env.control().mic_muted(),
    };
    env.control()
        .publish_self_mic(gate_open, unavailable, env.control().local_speaking());
}

fn to_device_selector(req: DeviceSelectRequest) -> DeviceSelector {
    match req {
        DeviceSelectRequest::Default => DeviceSelector::Default,
        DeviceSelectRequest::ById(id) => DeviceSelector::ById(id),
    }
}

fn refresh_device_snapshot(env: &dyn VoiceEnv, io: &mut VoiceIo) {
    let Ok(list) = io.list_devices() else {
        return;
    };
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for d in list {
        let row = DeviceRow {
            id: d.id,
            name: d.name,
            is_default: d.is_default,
        };
        match d.direction {
            Direction::Input if inputs.len() < MAX_DEVICE_ROWS => inputs.push(row),
            Direction::Output if outputs.len() < MAX_DEVICE_ROWS => outputs.push(row),
            _ => {}
        }
    }
    let selected_input_id = match io.input_state() {
        StreamState::Active(info) => Some(info.device_id.clone()),
        _ => None,
    };
    let selected_output_id = match io.output_state() {
        StreamState::Active(info) => Some(info.device_id.clone()),
        _ => None,
    };
    env.control().publish_devices(DeviceSnapshot {
        inputs,
        outputs,
        selected_input_id,
        selected_output_id,
        mic_test: io.mic_test(),
        ..DeviceSnapshot::default()
    });
}

/// First wait after a playback reopen attempt; doubles per attempt up to [`REOPEN_BACKOFF_MAX`].
const REOPEN_BACKOFF_MIN: Duration = Duration::from_secs(1);
const REOPEN_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// A reopened stream resets the backoff only after it stayed up this long, so a stream that
/// opens fine and dies again at once cannot make the thread reopen it in a tight loop.
const REOPEN_STABLE: Duration = Duration::from_secs(30);
/// Minimum spacing of the "playback counters moved" status line.
const STATUS_LOG_INTERVAL: Duration = Duration::from_secs(30);

/// Keeps playback alive and visible (#497). Owned by the voice thread.
///
/// Guarantees: a lost or unavailable playback stream is reopened (the first attempt at once,
/// then with exponential backoff up to [`REOPEN_BACKOFF_MAX`], also between reopens that
/// succeed but do not last, see [`REOPEN_STABLE`]); loss is logged at WARN where it is noticed
/// (with the dead stream's counters), a failed first reopen at WARN, a reopen at INFO; while
/// playback is up, moved xrun / transient-error counters are logged at most once per
/// [`STATUS_LOG_INTERVAL`].
///
/// Non-guarantees: that a reopen succeeds (no device, host down), that audio queued for the lost
/// stream is replayed (it is dropped), and capture recovery: a lost microphone is only logged,
/// because reopening it needs a new explicit transmit approval ([`VoiceIo::reopen_input`]).
struct OutputWatch {
    /// Reopen attempts since playback last stayed up for [`REOPEN_STABLE`].
    attempts: u32,
    next_try: Instant,
    reopened: u64,
    /// When the last successful reopen happened, until it counted as stable.
    up_since: Option<Instant>,
    logged: OutputHealth,
    /// The value of `reopened` when the stream `logged` belongs to was opened.
    logged_generation: u64,
    next_status: Instant,
}

impl OutputWatch {
    fn new(now: Instant) -> Self {
        Self {
            attempts: 0,
            next_try: now,
            reopened: 0,
            up_since: None,
            logged: OutputHealth::default(),
            logged_generation: 0,
            next_status: now,
        }
    }

    /// Wait after attempt number `attempts` (1 = the first): 1 s, 2 s, 4 s, … up to the maximum.
    fn backoff(attempts: u32) -> Duration {
        REOPEN_BACKOFF_MIN
            .saturating_mul(1u32 << attempts.saturating_sub(1).min(5))
            .min(REOPEN_BACKOFF_MAX)
    }

    /// Reopen playback when it is down and its retry time has come (maintenance tick).
    fn recover(&mut self, io: &mut VoiceIo, now: Instant) {
        if io.output_state().is_active() {
            if self
                .up_since
                .is_some_and(|t| now.saturating_duration_since(t) >= REOPEN_STABLE)
            {
                self.attempts = 0;
                self.up_since = None;
                self.next_try = now;
            }
            return;
        }
        self.up_since = None;
        if now < self.next_try {
            return;
        }
        self.attempts += 1;
        self.next_try = now + Self::backoff(self.attempts);
        match io.reopen_output() {
            Ok(()) => {
                self.reopened += 1;
                self.up_since = Some(now);
                log::info!(
                    "voice io: playback stream reopened (output_active=true reopened={})",
                    self.reopened
                );
            }
            Err(err) => {
                // The first failure is the news; the retries every <= 30 s are not.
                if self.attempts == 1 {
                    log::warn!("voice io: playback reopen failed ({err}); will keep retrying");
                } else {
                    log::debug!(
                        "voice io: playback reopen failed ({err}); attempt {}",
                        self.attempts
                    );
                }
            }
        }
    }

    /// Log the playback counters when they moved (at most once per [`STATUS_LOG_INTERVAL`]).
    fn log_status(&mut self, io: &VoiceIo, now: Instant) {
        let health = io.output_health();
        // A reopened stream counts from zero again: that is a new baseline, not news.
        if self.logged_generation != self.reopened {
            self.logged = OutputHealth::default();
            self.logged_generation = self.reopened;
        }
        let moved = health.xruns > self.logged.xruns
            || health.transient_errors > self.logged.transient_errors;
        if !io.output_state().is_active() || !moved || now < self.next_status {
            return;
        }
        self.logged = health;
        self.next_status = now + STATUS_LOG_INTERVAL;
        log::info!(
            "voice io: output_active=true xruns={} transient_errors={} reopened={}",
            health.xruns,
            health.transient_errors,
            self.reopened
        );
    }
}

/// Tracks Relay sightings so an empty `routers_zid` mutes a live mic (x0154 Phase 2b / #526).
///
/// Peer-mode unit tests never see a router (`routers_zid` stays empty): we must **not** mute
/// until a router was observed at least once (WAN client / Compose path).
#[derive(Debug, Default)]
struct RelayWatch {
    seen_router: bool,
}

impl RelayWatch {
    /// Poll `routers_zid`. Empty **after** a prior sighting ⇒ mute + close the transmit gate.
    /// Non-empty while [`TransmitHaltNotice::RelayLost`] (empty sample **or** live put failure)
    /// ⇒ [`VoiceControl::on_relay_restored`] (UI only; no auto-send). Never opens a peer link.
    /// Sub-tick flaps with no empty sample are a non-guarantee.
    fn poll(&mut self, session: &zenoh::Session, env: &dyn VoiceEnv, io: &mut VoiceIo) {
        use crate::voice_control::TransmitHaltNotice;

        let routers = session.info().routers_zid().wait().count();
        if routers > 0 {
            self.seen_router = true;
            // Covers routers_zid empty→back and put-Failed while routers stayed visible (#526).
            if env.control().transmit_halt_notice() == TransmitHaltNotice::RelayLost {
                env.control().on_relay_restored();
                log::warn!("voice: Relay routers_zid restored — unmute + approve to resume send");
            }
            return;
        }
        if !self.seen_router {
            return;
        }
        let notice = env.control().transmit_halt_notice();
        // Re-empty after RelayRestored must refresh the notice (do not leave "Relay is back").
        let need_halt = !env.control().mic_muted()
            || io.send_control(false).gate_closed.is_none()
            || notice == TransmitHaltNotice::RelayRestored;
        if need_halt {
            env.control().on_relay_lost();
            io.revoke_transmit(BlockReason::RelayLost);
            log::warn!(
                "voice: Relay routers_zid empty — mic muted, transmit gate closed until re-approve"
            );
        }
    }
}

fn maintenance(
    env: &dyn VoiceEnv,
    rx: &Mutex<RxPipeline>,
    io: &mut VoiceIo,
    output: &mut OutputWatch,
    session_watch: Option<&zenoh::Session>,
    relay: &mut RelayWatch,
) {
    let (mut output_lost, mut input_lost) = (false, false);
    for ev in io.service() {
        match ev {
            DeviceEvent::OutputLost => output_lost = true,
            DeviceEvent::InputLost => input_lost = true,
            _ => {}
        }
    }
    // Playback loss used to be silent: listeners just heard nothing (#497).
    if output_lost {
        let h = io.output_health();
        log::warn!(
            "voice io: playback stream lost (xruns={} transient_errors={})",
            h.xruns,
            h.transient_errors
        );
    }
    if input_lost {
        log::warn!("voice io: capture stream lost");
        env.control().release_ptt();
        env.control().set_mic_muted(true);
    }
    let mut need_devices = env.control().take_device_refresh();
    if let Some(req) = env.control().take_pending_input() {
        let prefer_default = matches!(req, DeviceSelectRequest::Default);
        match io.select_input(to_device_selector(req)) {
            Ok(()) => env.control().set_prefer_default_input(prefer_default),
            Err(err) => log::warn!("voice: select_input failed: {err}"),
        }
        // Gate closes on input change; Toggle and Hold must both re-unmute explicitly.
        env.control().release_ptt();
        env.control().set_mic_muted(true);
        need_devices = true;
    }
    if let Some(req) = env.control().take_pending_output() {
        let prefer_default = matches!(req, DeviceSelectRequest::Default);
        match io.select_output(to_device_selector(req)) {
            Ok(()) => env.control().set_prefer_default_output(prefer_default),
            Err(err) => log::warn!("voice: select_output failed: {err}"),
        }
        need_devices = true;
    }
    // `list_devices` is not real-time safe — only when Settings asked or after a select.
    if need_devices {
        refresh_device_snapshot(env, io);
    }
    if let Some(session) = session_watch {
        relay.poll(session, env, io);
    }
    let now = Instant::now();
    output.recover(io, now);
    rx.lock().unwrap_or_else(|p| p.into_inner()).gc(env, now);
    env.ring()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .prune(now);
    publish_self_mic_from_io(env, io);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{shared_device_factory as factory, speech, MockEnv};
    use crate::voice_control::SilenceReason;
    use alchemy_audio_io::error::DeviceFault;
    use alchemy_audio_io::null::NullAudioBackend;

    /// A `VoiceIo` on a shared headless device that claims to be hardware, plus the device.
    fn io_with_device() -> (VoiceIo, Arc<Mutex<NullAudioBackend>>) {
        let dev = Arc::new(Mutex::new(NullAudioBackend::new()));
        let io = factory(Arc::clone(&dev))();
        (io, dev)
    }

    fn lose_output(io: &mut VoiceIo, dev: &Mutex<NullAudioBackend>) {
        dev.lock()
            .unwrap()
            .inject_event(alchemy_audio_io::backend::DeviceEvent::OutputLost);
        io.service();
        assert!(!io.output_state().is_active());
    }

    #[test]
    fn lost_playback_is_reopened_at_once() {
        // #497: a lost output stream used to stay lost for the rest of the session.
        let (mut io, dev) = io_with_device();
        lose_output(&mut io, &dev);
        let t0 = Instant::now();
        let mut watch = OutputWatch::new(t0);
        watch.recover(&mut io, t0);
        assert!(io.output_state().is_active());
        assert_eq!(watch.reopened, 1);
        // Nothing to do while playback is up.
        watch.recover(&mut io, t0 + Duration::from_secs(1));
        assert_eq!(watch.reopened, 1);
    }

    #[test]
    fn failed_playback_reopens_back_off_and_then_succeed() {
        let (mut io, dev) = io_with_device();
        lose_output(&mut io, &dev);
        dev.lock()
            .unwrap()
            .fail_opens_with(Some(DeviceFault::NotFound));
        let t0 = Instant::now();
        let mut watch = OutputWatch::new(t0);

        watch.recover(&mut io, t0);
        assert_eq!(watch.attempts, 1);
        watch.recover(&mut io, t0 + REOPEN_BACKOFF_MIN / 2);
        assert_eq!(watch.attempts, 1, "not retried before the backoff elapsed");
        let t1 = t0 + OutputWatch::backoff(1);
        watch.recover(&mut io, t1);
        assert_eq!(watch.attempts, 2);
        assert!(!io.output_state().is_active());

        dev.lock().unwrap().fail_opens_with(None);
        watch.recover(&mut io, t1 + OutputWatch::backoff(2));
        assert!(io.output_state().is_active());
        assert_eq!(watch.reopened, 1);
    }

    #[test]
    fn a_reopen_that_does_not_last_keeps_the_backoff() {
        // Opens fine, dies again at once: must not turn into a reopen every tick.
        let (mut io, dev) = io_with_device();
        let t0 = Instant::now();
        let mut watch = OutputWatch::new(t0);
        let mut now = t0;
        let mut reopens = Vec::new();
        for _ in 0..4 {
            lose_output(&mut io, &dev);
            // The next maintenance ticks, 1 s apart, until the watch reopens.
            let mut ticks = 0;
            while !io.output_state().is_active() {
                watch.recover(&mut io, now);
                if !io.output_state().is_active() {
                    now += Duration::from_secs(1);
                    ticks += 1;
                }
            }
            reopens.push(ticks);
        }
        // Immediate for the first loss, then the backoff of 1 s, 2 s and 4 s (ticks 1 s apart).
        assert_eq!(reopens, [0, 1, 2, 4], "{reopens:?}");
        assert_eq!(watch.reopened, 4);
    }

    #[test]
    fn a_reopen_that_stays_up_resets_the_backoff() {
        let (mut io, dev) = io_with_device();
        let t0 = Instant::now();
        let mut watch = OutputWatch::new(t0);
        lose_output(&mut io, &dev);
        watch.recover(&mut io, t0);
        assert_eq!(watch.attempts, 1);
        watch.recover(&mut io, t0 + REOPEN_STABLE / 2);
        assert_eq!(watch.attempts, 1, "not stable yet");
        let t1 = t0 + REOPEN_STABLE;
        watch.recover(&mut io, t1);
        assert_eq!(watch.attempts, 0, "stayed up: healthy again");
        lose_output(&mut io, &dev);
        watch.recover(&mut io, t1);
        assert!(io.output_state().is_active(), "reopened at once again");
    }

    #[test]
    fn reopen_backoff_is_bounded() {
        assert_eq!(OutputWatch::backoff(1), REOPEN_BACKOFF_MIN);
        assert_eq!(OutputWatch::backoff(2), 2 * REOPEN_BACKOFF_MIN);
        assert_eq!(OutputWatch::backoff(u32::MAX), REOPEN_BACKOFF_MAX);
    }
    fn peer_config(listen_port: Option<u16>, connect_port: Option<u16>) -> zenoh::Config {
        let mut config = zenoh::Config::default();
        config.insert_json5("mode", r#""peer""#).expect("mode");
        config
            .insert_json5("scouting/multicast/enabled", "false")
            .expect("scouting");
        if let Some(p) = listen_port {
            config
                .insert_json5("listen/endpoints", &format!(r#"["tcp/127.0.0.1:{p}"]"#))
                .expect("listen");
        } else {
            config
                .insert_json5("listen/endpoints", "[]")
                .expect("no listen");
        }
        if let Some(p) = connect_port {
            config
                .insert_json5("connect/endpoints", &format!(r#"["tcp/127.0.0.1:{p}"]"#))
                .expect("connect");
        }
        config
    }

    /// Two loopback peers. The listener's port is probed and then bound by Zenoh itself; if
    /// another process grabs it in between, `open` fails and the next candidate is tried.
    fn local_pair() -> (zenoh::Session, zenoh::Session) {
        for _ in 0..8 {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("probe port");
            let port = probe.local_addr().expect("probe addr").port();
            drop(probe);
            if let Ok(sa) = zenoh::open(peer_config(Some(port), None)).wait() {
                let sb = zenoh::open(peer_config(None, Some(port)))
                    .wait()
                    .expect("zenoh open (connector)");
                return (sa, sb);
            }
        }
        panic!("no loopback port available for the Zenoh listener");
    }
    fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if f() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        f()
    }

    /// Mic → Opus → Ed25519 → AEAD → Zenoh → gate → jitter → mix → speaker between two local
    /// clients; Fast Discard on the live bus; Leave ends the threads and frees the ring.
    #[test]
    fn two_local_clients_hear_each_other_mute_and_leave() {
        let (sa, sb) = local_pair();
        let (a, b) = (
            MockEnv::as_client("alice-1", 0x21),
            MockEnv::as_client("bob-1", 0x22),
        );
        a.add_peer(&b.as_remote());
        b.add_peer(&a.as_remote());

        let dev_a = Arc::new(Mutex::new(NullAudioBackend::new()));
        let dev_b = Arc::new(Mutex::new(NullAudioBackend::new()));
        spawn_audio_bus_with(sa.clone(), Arc::clone(&a), factory(Arc::clone(&dev_a)))
            .expect("alice voice bus");
        spawn_audio_bus_with(sb.clone(), Arc::clone(&b), factory(Arc::clone(&dev_b)))
            .expect("bob voice bus");
        // A lifecycle start resets mute / approval (fresh closed gate), so unmute and ask once the bus is up.
        a.voice.control.set_mic_muted(false);
        a.voice.control.request_transmit_approval();

        let mut k = 0usize;
        let mut speak = |frames: usize| {
            for _ in 0..frames {
                dev_a.lock().unwrap().feed_capture(&speech(k));
                k += 1;
                thread::sleep(TICK);
            }
        };
        speak(200);

        assert!(
            b.ring_frames() > 20,
            "bob must have received alice's verified audio (got {})",
            b.ring_frames()
        );
        assert!(a.ring_frames() > 20, "alice mirrors what she sent");
        assert!(
            wait_until(Duration::from_secs(3), || dev_b
                .lock()
                .unwrap()
                .sunk_samples()
                > 0),
            "bob's speaker must have played audio"
        );

        // Fast Discard on the live bus: nothing more reaches bob's playback or report ring.
        b.voice.control.silence("alice-1", SilenceReason::Muted);
        thread::sleep(Duration::from_millis(100));
        let held = b.ring_frames();
        speak(50);
        assert_eq!(b.ring_frames(), held, "muted peer must not reach the ring");

        // The host sees the same gate verdicts through `on_rx_stats` (what the Compose probe reads).
        let silenced =
            || b.rx_dropped(DropReason::Silenced) + b.rx_dropped(DropReason::SilencedLate);
        assert!(
            wait_until(GATE_LOG_INTERVAL + Duration::from_secs(2), || {
                b.rx_played() > 20 && silenced() > 0
            }),
            "bob's env must receive played / silenced counts (played={} silenced={})",
            b.rx_played(),
            silenced()
        );

        // Leave: threads end, report ring is freed.
        a.voice.on_room_left();
        b.voice.on_room_left();
        assert_eq!(a.ring_frames(), 0);
        assert_eq!(b.ring_frames(), 0);
        assert!(
            wait_until(Duration::from_secs(5), || {
                Arc::strong_count(&a) == 1 && Arc::strong_count(&b) == 1
            }),
            "voice threads must exit on Leave"
        );
        let _ = sa.close().wait();
        let _ = sb.close().wait();
    }
}
