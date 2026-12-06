//! Completion criterion 4/7: hot-path calls perform no heap allocation after warm-up.
//!
//! A counting global allocator tracks allocations **per thread**, so parallel tests in the
//! same process do not interfere. (This test crate may use `unsafe`; the library may not.)

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use alchemy_audio_core::jitter::{JitterBuffer, JitterConfig, NoConceal};
use alchemy_audio_core::limiter::LimiterConfig;
use alchemy_audio_core::mixer::{Mixer, MixerConfig, PeerFrame, PeerMixParams};
use alchemy_audio_core::send::{SendConfig, SendPreprocessor};
use alchemy_audio_core::shield::{proximity_shield, AgeTier, PeerTrust, ProximityShieldConfig};
use alchemy_audio_core::spatial::{spatialize, ListenerPose, SpatialConfig};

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

const N: usize = 960;

#[test]
fn counter_detects_allocation() {
    let before = allocs();
    let v = std::hint::black_box(vec![1u8; 128]);
    assert!(allocs() > before, "counting allocator is not wired up");
    drop(v);
}

#[test]
fn mix_frame_does_not_allocate() {
    let mut mixer = Mixer::new(
        MixerConfig {
            frame_len: N,
            max_peers: 8,
        },
        LimiterConfig::default(),
    );
    let listener = ListenerPose {
        position: [0.0, 1.6, 0.0],
        forward: [0.0, 0.0, -1.0],
        up: [0.0, 1.0, 0.0],
    };
    let pcm: [Vec<f32>; 4] = std::array::from_fn(|i| vec![0.4 + i as f32 * 0.1; N]);
    let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);

    // Fixed-size array of views: building it needs no heap.
    let pass = |mixer: &mut Mixer, l: &mut [f32], r: &mut [f32]| {
        let peers: [PeerFrame<'_>; 4] = std::array::from_fn(|slot| {
            let spatial = spatialize(
                &SpatialConfig::default(),
                &listener,
                [slot as f32 * 0.5, 1.6, -0.3],
            );
            let shield = proximity_shield(
                &ProximityShieldConfig::default(),
                AgeTier::Minor,
                PeerTrust::NonFriend,
                spatial.distance_m,
            );
            PeerFrame {
                slot,
                samples: &pcm[slot],
                params: PeerMixParams {
                    user_volume: 2.0,
                    spatial,
                    shield_gain: shield.voice_gain,
                    muted: slot == 3,
                },
            }
        });
        mixer.mix_frame(&peers, 1.5, l, r).unwrap();
    };

    pass(&mut mixer, &mut l, &mut r); // warm-up
    let before = allocs();
    for _ in 0..100 {
        pass(&mut mixer, &mut l, &mut r);
    }
    assert_eq!(allocs() - before, 0, "mix_frame hot path allocated");
}

#[test]
fn jitter_buffer_does_not_allocate() {
    let mut jb = JitterBuffer::new(JitterConfig::default()).unwrap();
    let pcm = vec![0.2; N];
    let mut out = vec![0.0; N];
    let before = allocs();
    for i in 0..500u64 {
        if i % 7 != 3 {
            jb.push(i, i, &pcm);
        }
        jb.pop_into(&mut out, &mut NoConceal);
    }
    assert_eq!(allocs() - before, 0, "jitter push/pop allocated");
}

#[test]
fn send_preprocessor_does_not_allocate() {
    let mut p = SendPreprocessor::new(SendConfig::default());
    let mut frame: Vec<f32> = (0..N).map(|i| 0.1 * (i as f32 * 0.2).sin()).collect();
    let before = allocs();
    for _ in 0..200 {
        p.process(&mut frame);
    }
    assert_eq!(allocs() - before, 0, "send preprocess allocated");
}
