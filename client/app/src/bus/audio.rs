//! Zenoh voice bus: receive subscriber thread + 20 ms voice thread (x0151).
//!
//! Guarantees:
//! - One drop-oldest `RingChannel` subscriber on `…/audio/*` bounds the room-wide receive queue;
//!   overload loses the **oldest** audio first and never blocks space sync or the audio device
//!   (the subscriber thread only runs the gate in [`super::audio_rx`]; device callbacks are
//!   lock-free rings owned by `audio-io`).
//! - Publishing uses `CongestionControl::Drop` on `…/audio/{local_sub}`; the send path is
//!   [`super::audio_tx`] (mic unmuted + transmit gate open + armed only).
//! - Both threads hold Zenoh handles that only keep a `WeakSession` (the strong `Session` clone
//!   is dropped after declaring), so `close_zenoh` ends them; they also stop when the
//!   [`VoiceControl`] lifecycle moves on (Leave or a newer `spawn_audio_bus`), at which point
//!   the voice thread drops its audio streams. The report ring is cleared by
//!   `VoiceRuntime::on_room_left`.
//! - Audio failure never fails the room bus: [`spawn_audio_bus`] errors are logged by the caller.
//! - Rejections are aggregated and logged every [`GATE_LOG_INTERVAL`] (counts only; no audio,
//!   keys or URLs).
//!
//! Non-guarantees: delivery or ordering on the wire, latency over WAN (TCP), device selection UI
//! (x0152), that the OS grants microphone access, and `ZENOH` ACL decisions.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::engine::{VoiceIo, VoiceIoConfig};
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::{audio_key, audio_wildcard_key};
use anyhow::{Context, Result};
use zenoh::handlers::RingChannel;
use zenoh::qos::CongestionControl;
use zenoh::Wait;

use super::audio_env::VoiceEnv;
use super::audio_rx::{DropReason, RingSlot, RxConfig, RxPipeline};
use super::audio_tx::{AudioSink, SinkError, TxPath, TxStep};
use super::GATE_LOG_INTERVAL;
use crate::scene::SharedState;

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
pub(crate) type VoiceIoFactory = Box<dyn FnOnce() -> VoiceIo + Send>;

/// Production device layer: real `cpal` devices, or headless when `ALCHEMY_VOICE_BACKEND=null`
/// or the build is the `xr-emulator`.
pub(crate) fn default_io_factory() -> VoiceIoFactory {
    Box::new(|| {
        let headless = cfg!(feature = "xr-emulator")
            || std::env::var("ALCHEMY_VOICE_BACKEND")
                .map(|v| v.eq_ignore_ascii_case("null"))
                .unwrap_or(false);
        let (io, report) = if headless {
            VoiceIo::open_null(VoiceIoConfig::default())
        } else {
            VoiceIo::open_default(VoiceIoConfig::default())
        };
        log::info!(
            "voice io: backend={:?} input_active={} output_active={} fell_back={}",
            report.backend,
            report.input.is_active(),
            report.output.is_active(),
            report.fell_back_from.is_some()
        );
        io
    })
}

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

/// Typed signal first; Display substring is the last resort for wrapped Zenoh errors
/// (same policy as `bus::input`).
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

/// Start the voice bus for the room `shared` has just joined.
pub(crate) fn spawn_audio_bus(session: zenoh::Session, shared: Arc<SharedState>) -> Result<()> {
    spawn_audio_bus_with(session, shared, default_io_factory())
}

/// [`spawn_audio_bus`] with an injectable device layer (tests use a headless backend).
pub(crate) fn spawn_audio_bus_with<E: VoiceEnv>(
    session: zenoh::Session,
    env: Arc<E>,
    io_factory: VoiceIoFactory,
) -> Result<()> {
    let id = env.control().begin_lifecycle();
    let ident = env
        .identity()
        .context("voice bus: no room identity (not joined)")?;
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
    // Handles hold WeakSession only; do not keep a strong clone alive (see `close_zenoh`).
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
            run_voice_loop(&*voice_env, rx, io, &mut sink, id, &stop);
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
        if voice_tick(env, &rx, &mut io, &mut tx, sink, &mut out_l, &mut out_r) == TxStep::Closed {
            break;
        }
        ticks = ticks.wrapping_add(1);
        if ticks.is_multiple_of(MAINTENANCE_TICKS) {
            maintenance(env, &rx, &mut io);
        }
        if Instant::now() >= next_log {
            next_log = Instant::now() + GATE_LOG_INTERVAL;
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
    let step = tx.step(io, env, sink, Instant::now());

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
    step
}

fn maintenance(env: &dyn VoiceEnv, rx: &Mutex<RxPipeline>, io: &mut VoiceIo) {
    let _ = io.service();
    let now = Instant::now();
    rx.lock().unwrap_or_else(|p| p.into_inner()).gc(env, now);
    env.ring()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .prune(now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::audio_test_env::{speech, MockEnv};
    use crate::voice_control::SilenceReason;
    use alchemy_audio_io::backend::{
        AudioBackend, BackendKind, DeviceEvent, DeviceInfo, DeviceSelector, InputStream,
        OutputStream,
    };
    use alchemy_audio_io::error::AudioError;
    use alchemy_audio_io::null::NullAudioBackend;

    /// `Send` stand-in for a real device that claims to be hardware (so the transmit gate can be
    /// approved) while the test keeps a handle to feed the "microphone" and read the "speaker".
    struct SharedBackend(Arc<Mutex<NullAudioBackend>>);

    impl SharedBackend {
        fn with<R>(&self, f: impl FnOnce(&mut NullAudioBackend) -> R) -> R {
            f(&mut self.0.lock().unwrap_or_else(|p| p.into_inner()))
        }
    }

    impl AudioBackend for SharedBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Cpal
        }
        fn list_devices(&mut self) -> Result<Vec<DeviceInfo>, AudioError> {
            self.with(|b| b.list_devices())
        }
        fn open_input(
            &mut self,
            sel: &DeviceSelector,
            ring_samples: usize,
        ) -> Result<InputStream, AudioError> {
            self.with(|b| b.open_input(sel, ring_samples))
        }
        fn open_output(
            &mut self,
            sel: &DeviceSelector,
            ring_samples: usize,
        ) -> Result<OutputStream, AudioError> {
            self.with(|b| b.open_output(sel, ring_samples))
        }
        fn close_input(&mut self) {
            self.with(|b| b.close_input());
        }
        fn close_output(&mut self) {
            self.with(|b| b.close_output());
        }
        fn poll_faults(&mut self, out: &mut Vec<DeviceEvent>) {
            self.with(|b| b.poll_faults(out));
        }
        fn poll_events(&mut self, out: &mut Vec<DeviceEvent>) {
            self.with(|b| b.poll_events(out));
        }
        fn device_latency_ms(&self) -> (f32, f32) {
            (0.0, 0.0)
        }
    }

    fn factory(dev: Arc<Mutex<NullAudioBackend>>) -> VoiceIoFactory {
        Box::new(move || {
            let (io, _report) = VoiceIo::open(
                Box::new(SharedBackend(dev)),
                DeviceSelector::Default,
                DeviceSelector::Default,
                VoiceIoConfig::default(),
            );
            io
        })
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
