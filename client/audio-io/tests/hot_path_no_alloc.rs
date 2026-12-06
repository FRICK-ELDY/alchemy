//! Hot-path calls perform no **Rust** heap allocation after warm-up.
//!
//! A counting global allocator tracks allocations per thread, so parallel tests do not interfere.
//! (This test crate may use `unsafe`; the library may not.) libopus allocates through C `malloc`
//! only at encoder / decoder creation, which this allocator does not see by design — what is
//! pinned here is the Rust side: rings, resamplers, sender, receiver and the engine step.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use alchemy_audio_core::jitter::JitterConfig;
use alchemy_audio_core::send::SendConfig;
use alchemy_audio_io::backend::{AudioBackend, BackendKind, DeviceEvent, DeviceSelector};
use alchemy_audio_io::codec::EncoderConfig;
use alchemy_audio_io::engine::{VoiceIo, VoiceIoConfig};
use alchemy_audio_io::null::SimulatedBackend;
use alchemy_audio_io::receive::PeerReceiver;
use alchemy_audio_io::resample::{LinearResampler, PullStereoResampler};
use alchemy_audio_io::ring::spsc_ring;
use alchemy_audio_io::send::{SendControl, SendOutcome, VoiceSender};
use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::decode_limits::MAX_AUDIO_PAYLOAD_BYTES;

thread_local! {
    // `const` init + no destructor: accessing this never allocates.
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAlloc;

// SAFETY: every method forwards unchanged to `System`, which upholds the `GlobalAlloc`
// contract; the only extra work is bumping a thread-local, non-allocating counter.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: caller guarantees `layout` is valid per `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` / `layout` come from a matching `alloc` call forwarded to `System`.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: forwarded unchanged; caller upholds `GlobalAlloc::realloc` requirements.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        // SAFETY: caller guarantees `layout` is valid per `GlobalAlloc::alloc_zeroed`.
        unsafe { System.alloc_zeroed(layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn allocs() -> usize {
    ALLOCS.with(Cell::get)
}

fn speech(k: usize) -> Vec<f32> {
    (0..FRAME_SAMPLES)
        .map(|i| {
            let t = (k * FRAME_SAMPLES + i) as f32 / 48_000.0;
            0.4 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
        })
        .collect()
}

#[test]
fn counter_detects_allocation() {
    let before = allocs();
    let v = std::hint::black_box(vec![1u8; 128]);
    assert!(allocs() > before, "counting allocator is not wired up");
    drop(v);
}

#[test]
fn ring_does_not_allocate() {
    let (mut p, mut c) = spsc_ring(4096);
    let src = [0.5f32; 960];
    let mut dst = [0.0f32; 960];
    let before = allocs();
    for _ in 0..100 {
        p.push_slice(&src);
        c.pop_slice(&mut dst);
        p.try_push_all(&src);
        c.pop_slice_or_silence(&mut dst);
    }
    assert_eq!(allocs(), before);
}

#[test]
fn resamplers_do_not_allocate() {
    let mut push = LinearResampler::new(44_100, 48_000).unwrap();
    let mut pull = PullStereoResampler::new(48_000, 44_100).unwrap();
    let input = [0.25f32; 441];
    let mut out = vec![0.0f32; push.max_output_len(441)];
    let mut src = || (0.1, -0.1);
    let before = allocs();
    for _ in 0..200 {
        push.process(&input, &mut out).unwrap();
        for _ in 0..441 {
            pull.next_frame(&mut src);
        }
    }
    assert_eq!(allocs(), before);
}

#[test]
fn sender_does_not_allocate_after_warm_up() {
    let mut s = VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap();
    let frames: Vec<Vec<f32>> = (0..40).map(speech).collect();
    let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    for f in &frames[..10] {
        s.process(f, SendControl::OPEN, &mut buf).unwrap();
    }
    let before = allocs();
    for f in &frames[10..] {
        let o = s.process(f, SendControl::OPEN, &mut buf).unwrap();
        assert!(matches!(o, SendOutcome::Encoded { .. }));
    }
    assert_eq!(allocs(), before);
}

#[test]
fn receiver_does_not_allocate_after_warm_up() {
    let mut s = VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap();
    let mut rx = PeerReceiver::new(JitterConfig::default()).unwrap();
    let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    let mut out = vec![0.0f32; FRAME_SAMPLES];
    let mut step = |k: usize, drop: bool, s: &mut VoiceSender, rx: &mut PeerReceiver| {
        if let SendOutcome::Encoded {
            seq,
            capture_tick,
            len,
            ..
        } = s.process(&speech(k), SendControl::OPEN, &mut buf).unwrap()
        {
            if !drop {
                let _ = rx.on_packet(capture_tick, seq, &buf[..len]);
            }
        }
        rx.pop_frame(&mut out);
    };
    for k in 0..20 {
        step(k, false, &mut s, &mut rx);
    }
    // `speech(k)` allocates the test's own input, so build it outside the measured region.
    let inputs: Vec<Vec<f32>> = (20..80).map(speech).collect();
    let mut measured = 0usize;
    for (i, f) in inputs.iter().enumerate() {
        let drop = i % 7 == 3; // single losses → FEC, plus PLC when late
        let b = allocs();
        if let SendOutcome::Encoded {
            seq,
            capture_tick,
            len,
            ..
        } = s.process(f, SendControl::OPEN, &mut buf).unwrap()
        {
            if !drop {
                let _ = rx.on_packet(capture_tick, seq, &buf[..len]);
            }
        }
        rx.pop_frame(&mut out);
        measured += allocs() - b;
    }
    assert_eq!(measured, 0, "send + receive + FEC + PLC allocated");
}

#[test]
fn engine_capture_step_does_not_allocate() {
    let dev = SimulatedBackend::new(BackendKind::Cpal);
    let (mut io, _r) = VoiceIo::open(
        Box::new(dev.clone()),
        DeviceSelector::Default,
        DeviceSelector::Default,
        VoiceIoConfig::default(),
    );
    io.approve_transmit().unwrap();
    io.set_mic_test(true);
    let mut s = VoiceSender::new(SendConfig::default(), EncoderConfig::default()).unwrap();
    let mut buf = [0u8; MAX_AUDIO_PAYLOAD_BYTES];
    let frame = speech(0);
    for _ in 0..5 {
        dev.with(|b| b.feed_capture(&frame));
        io.process_capture(&mut s, false, &mut buf).unwrap();
        dev.with(|b| b.poll_events(&mut Vec::new()));
    }
    // Warm up the cut-point paths too (event queue growth, first resets) outside the measured
    // region: route change, mic-test toggle, mute / unmute, re-approval.
    let cut_points = |io: &mut VoiceIo, s: &mut VoiceSender, buf: &mut [u8], i: usize| {
        dev.with(|b| b.feed_capture(&frame));
        let muted = i % 7 == 3;
        io.process_capture(s, muted, buf).unwrap();
        if i % 5 == 1 {
            io.set_mic_test(!io.mic_test());
        }
        if i % 11 == 4 {
            dev.with(|b| b.inject_event(DeviceEvent::InputRouteChanged));
            io.process_capture(s, false, buf).unwrap();
            let _ = io.approve_transmit();
        }
        io.service();
    };
    for i in 0..60 {
        cut_points(&mut io, &mut s, &mut buf, i);
    }
    let mut events = Vec::with_capacity(4);
    let before = allocs();
    for _ in 0..50 {
        dev.with(|b| b.feed_capture(&frame));
        io.process_capture(&mut s, false, &mut buf).unwrap();
        events.clear();
        dev.with(|b| b.poll_events(&mut events));
        io.service();
    }
    for i in 60..180 {
        cut_points(&mut io, &mut s, &mut buf, i);
    }
    assert_eq!(allocs() - before, 0);
}
