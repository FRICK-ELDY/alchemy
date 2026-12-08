//! Steady-state receive gate + mix allocate nothing (x0151).
//!
//! Lives as an integration test because it installs a counting `#[global_allocator]`, which
//! needs `unsafe` (the library itself is `forbid(unsafe_code)`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_voice_bus::test_support::{
    opus_packets, MockEnv, Remote, RingSlot, RxConfig, RxPipeline, RxVerdict,
};
use alchemy_voice_clip::VoiceClipConfig;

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

/// Allocations performed by **this thread** so far.
fn allocs() -> usize {
    ALLOCS.with(Cell::get)
}

const STEP: Duration = Duration::from_millis(20);

#[test]
fn steady_state_ingest_and_mix_do_not_allocate() {
    let env = MockEnv::with_ring(VoiceClipConfig {
        window: Duration::from_secs(1),
        ..VoiceClipConfig::default()
    });
    let mut rx = RxPipeline::new(RxConfig::default());
    let mut slot = RingSlot::new();
    let mut out_l = vec![0.0; FRAME_SAMPLES];
    let mut out_r = vec![0.0; FRAME_SAMPLES];
    let alice = Remote::new("alice", 1);
    env.add_peer(&alice);
    let t0 = Instant::now();
    let n = 800u64;
    let pkts = opus_packets(24);
    // One fixed-size packet: the report ring recycles buffers per size class, so a packet
    // that crosses a class boundary late would legitimately allocate once (ring behaviour,
    // not a gate property).
    let envs: Vec<Vec<u8>> = (0..n).map(|s| alice.envelope(s, &pkts[10])).collect();
    let key = env.key_expr("alice");

    let mut offenders: Vec<(usize, usize)> = Vec::with_capacity(16);
    for (k, envelope) in envs.iter().enumerate() {
        let now = t0 + STEP * k as u32;
        let before = allocs();
        let v = rx.ingest(&*env, &key, envelope, now, &mut slot);
        slot.push(&*env);
        rx.mix_frame(&*env, 1.0, &mut out_l, &mut out_r);
        let spent = allocs() - before;
        assert_eq!(v, RxVerdict::Played, "frame {k}");
        // Many ring windows fill pools and queues; afterwards nothing may allocate.
        if k >= 500 && spent > 0 && offenders.len() < 16 {
            offenders.push((k, spent));
        }
    }
    assert!(
        offenders.is_empty(),
        "steady-state ingest + mix allocated at (frame, allocs): {offenders:?}"
    );
}

/// Speaking / peer-volume SSoT reads+writes used by UI pull and mix must not allocate
/// once the peer row already exists (x0152 Phase 2).
#[test]
fn speaking_and_peer_volume_hot_path_do_not_allocate() {
    use alchemy_voice_bus::voice_control::VoiceControl;

    let control = VoiceControl::default();
    let t0 = Instant::now();
    // Warm: first note may insert into the speaking / policy maps.
    control.note_peer_speaking("bob", t0);
    control.set_peer_volume_pct("bob", 80);
    control.publish_self_mic(true, false, true);

    let before = allocs();
    for i in 0..256 {
        let now = t0 + STEP * i;
        let _ = control.peer_speaking("bob", now);
        let _ = control.peer_volume_pct("bob");
        let _ = control.peer_user_volume("bob");
        let _ = control.self_mic_state();
        let _ = control.local_speaking();
        control.set_local_speaking(i % 2 == 0);
        control.note_peer_speaking("bob", now);
        control.publish_self_mic(true, false, i % 3 == 0);
    }
    let spent = allocs() - before;
    assert_eq!(
        spent, 0,
        "speaking / volume hot path allocated {spent} times after warm-up"
    );
}
