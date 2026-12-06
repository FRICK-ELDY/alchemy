//! Steady-state ingest (time eviction + payload recycling) performs no heap allocation.
//!
//! A counting global allocator tracks allocations **per thread**, so parallel tests in the same
//! process do not interfere. (This test crate may use `unsafe`; the library may not.)

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::{Duration, Instant};

use alchemy_protocol::audio_wire::{AudioFrameView, AudioStreamCtx};
use alchemy_protocol::wire_crypto::generate_signing_key;
use alchemy_protocol::AudioCodec;
use alchemy_voice_clip::{Origin, VoiceClipConfig, VoiceClipRingBuffer};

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

#[test]
fn counter_detects_allocation() {
    let before = allocs();
    let v = std::hint::black_box(vec![1u8; 128]);
    assert!(allocs() > before, "counting allocator is not wired up");
    drop(v);
}

/// `sizes[i % len]` is the payload length of frame `i`.
fn steady_state_allocs(sizes: &[usize]) -> (usize, usize) {
    let key = generate_signing_key();
    let pubkey = key.verifying_key().to_bytes();
    let ctx = AudioStreamCtx {
        room_id: "room",
        sender_sub: "alice",
        session_pub: &pubkey,
        epoch: 1,
    };
    let payload = [9u8; 1275];
    let sig = [3u8; 64];
    let t0 = Instant::now();

    let mut ring = VoiceClipRingBuffer::new(VoiceClipConfig::default());
    ring.set_room("room").unwrap();

    let mut seq = 0u64;
    let mut push = |ring: &mut VoiceClipRingBuffer| {
        let view = AudioFrameView {
            seq,
            capture_tick: seq,
            timestamp_ms: 0,
            codec: AudioCodec::Opus as i32,
            payload: &payload[..sizes[seq as usize % sizes.len()]],
            sig: &sig,
        };
        ring.push_frame(
            Origin::Received,
            &ctx,
            &view,
            t0 + Duration::from_millis(20) * seq as u32,
        )
        .unwrap();
        seq += 1;
    };

    // Warm-up: fill the 60 s window completely and roll it over once so the per-stream deque
    // and the recycled-buffer pool have reached their steady-state capacity.
    for _ in 0..6_500 {
        push(&mut ring);
    }
    let before = allocs();
    for _ in 0..3_000 {
        push(&mut ring);
    }
    (allocs() - before, ring.frame_count())
}

#[test]
fn steady_state_push_does_not_allocate() {
    let (allocated, held) = steady_state_allocs(&[60]);
    assert_eq!(allocated, 0, "steady-state ingest must not allocate");
    assert!(held > 2_000);
}

#[test]
fn steady_state_push_with_mixed_frame_sizes_does_not_allocate() {
    // 60 / 100 / 150 / 80 bytes: size classes 64 / 128 / 192 / 128 (about 24-48 kbps VBR).
    let (allocated, held) = steady_state_allocs(&[60, 100, 150, 80]);
    assert_eq!(allocated, 0, "steady-state ingest must not allocate");
    assert!(held > 2_000);
}

#[test]
fn steady_state_push_above_128_bytes_does_not_allocate() {
    // 64 kbps (160 bytes / frame) stays inside the per-stream byte cap for the whole window.
    let (allocated, held) = steady_state_allocs(&[160]);
    assert_eq!(allocated, 0, "steady-state ingest must not allocate");
    assert!(held > 2_000);
}
