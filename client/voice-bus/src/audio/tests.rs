use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_audio_io::engine::VoiceIo;
use alchemy_audio_io::error::DeviceFault;
use alchemy_audio_io::null::NullAudioBackend;
use zenoh::Wait;

use crate::audio_rx::DropReason;
use crate::test_support::{shared_device_factory as factory, speech, MockEnv};
use crate::voice_control::SilenceReason;
use crate::GATE_LOG_INTERVAL;

use super::bus::{spawn_audio_bus_with, TICK};
use super::watch::{OutputWatch, REOPEN_BACKOFF_MAX, REOPEN_BACKOFF_MIN, REOPEN_STABLE};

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
    let silenced = || b.rx_dropped(DropReason::Silenced) + b.rx_dropped(DropReason::SilencedLate);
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
