//! Zenoh voice subscriber/publisher wiring and the 20 ms voice loop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::engine::VoiceIo;
use alchemy_audio_io::gate::BlockReason;
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::{
    audio_key, audio_wildcard_key, validate_audio_sender_sub, validate_room_id, validate_wire_cap,
};
use anyhow::{Context, Result};
use zenoh::handlers::RingChannel;
use zenoh::qos::CongestionControl;
use zenoh::Wait;

use crate::audio_env::VoiceEnv;
use crate::audio_rx::{DropReason, RingSlot, RxConfig, RxPipeline};
use crate::audio_tx::{AudioSink, SinkError, TxPath, TxStep};
use crate::GATE_LOG_INTERVAL;

#[cfg(any(test, feature = "test-support"))]
use super::tx_hook::{HookedZenohSink, TxHook};
use super::watch::{maintenance, publish_self_mic_from_io, OutputWatch, RelayWatch};

/// Room-wide receive queue (samples). Full ⇒ the oldest sample is dropped.
const RX_QUEUE_SAMPLES: usize = 256;
/// Voice tick: one Opus frame.
pub(super) const TICK: Duration = Duration::from_millis(20);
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
        put_zenoh(&self.publisher, envelope)
    }
}

pub(super) fn put_zenoh(
    publisher: &zenoh::pubsub::Publisher<'static>,
    envelope: &[u8],
) -> Result<(), SinkError> {
    match publisher.put(envelope).wait() {
        Ok(()) => Ok(()),
        Err(err) if error_chain_has_session_closed(err.as_ref()) => Err(SinkError::Closed),
        Err(err) => {
            log::debug!("voice put failed: {err}");
            Err(SinkError::Failed)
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

enum BusSink {
    Plain(ZenohSink),
    #[cfg(any(test, feature = "test-support"))]
    Hooked(HookedZenohSink),
}

impl AudioSink for BusSink {
    fn put(&mut self, envelope: &[u8]) -> Result<(), SinkError> {
        match self {
            Self::Plain(s) => s.put(envelope),
            #[cfg(any(test, feature = "test-support"))]
            Self::Hooked(s) => s.put(envelope),
        }
    }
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
    spawn_audio_bus_inner(
        session,
        env,
        io_factory,
        #[cfg(any(test, feature = "test-support"))]
        None,
    )
}

/// Like [`spawn_audio_bus_with`], with an application-boundary TX fault hook (synthetic loss /
/// jitter injection for E2E load measurement).
#[cfg(any(test, feature = "test-support"))]
pub fn spawn_audio_bus_with_tx_hook<E: VoiceEnv>(
    session: zenoh::Session,
    env: Arc<E>,
    io_factory: VoiceIoFactory,
    tx_hook: TxHook,
) -> Result<()> {
    spawn_audio_bus_inner(session, env, io_factory, Some(tx_hook))
}

fn spawn_audio_bus_inner<E: VoiceEnv>(
    session: zenoh::Session,
    env: Arc<E>,
    io_factory: VoiceIoFactory,
    #[cfg(any(test, feature = "test-support"))] tx_hook: Option<TxHook>,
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

    // Build the optional TX fault worker before spawning any background threads so a spawn
    // failure returns an error cleanly without leaving `zenoh-audio-rx` running.
    #[cfg(any(test, feature = "test-support"))]
    let mut sink = match tx_hook {
        Some(hook) => BusSink::Hooked(HookedZenohSink::spawn(publisher, hook)?),
        None => BusSink::Plain(ZenohSink { publisher }),
    };
    #[cfg(not(any(test, feature = "test-support")))]
    let mut sink = BusSink::Plain(ZenohSink { publisher });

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
