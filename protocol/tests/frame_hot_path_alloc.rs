//! s-897: after warm-up, the 60Hz `FrameDelta` hot path performs zero heap allocations per frame —
//! sender (`FlatBufferBuilder::reset` → domain-separated outer Ed25519 sign → `seal_into`)
//! **and** receiver (`open_into_current_or_prev` → domain + Ed25519 verify with cached key →
//! FlatBuffers Verifier + `decode_limits` zero-copy read).
//! Counts allocations on the **current thread** only, so other tests cannot perturb the count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::error::Error;

use alchemy_protocol::frame_delta::{
    encode_signed_frame_delta_into, parse_host_pub, test_vector as tv,
    verify_and_decode_frame_delta_with_key, FrameDeltaInput,
};
use alchemy_protocol::wire_aead::{open_into_current_or_prev, seal_into, AeadKind, AEAD_OVERHEAD};
use alchemy_protocol::wire_crypto::public_key_bytes;
use flatbuffers::FlatBufferBuilder;

thread_local! {
    // `const` init + no destructor: accessing it never allocates.
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAlloc;

// SAFETY: every method forwards unchanged to `System`, which upholds the `GlobalAlloc`
// contract; the only extra work is a thread-local counter bump that does not allocate.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        System.alloc_zeroed(layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn allocs() -> usize {
    ALLOCS.with(Cell::get)
}

#[test]
fn frame_delta_hot_path_does_not_allocate_after_warmup() -> Result<(), Box<dyn Error>> {
    // Sanity: the counter really observes heap allocation.
    let probe = allocs();
    let v = std::hint::black_box(Vec::<u8>::with_capacity(64));
    assert!(allocs() > probe, "allocation counter is not counting");
    drop(v);

    let key = tv::key();
    let pub_bytes = public_key_bytes(&key);
    let vk = parse_host_pub(&pub_bytes)?;
    let room_key = [0x42u8; 32];
    let room_id = "room-s897-hot";
    let epoch = 7u64;

    let upserts = [tv::sample_pose_primary(), tv::sample_pose_secondary()];
    let removes = [99u32, 100u32];
    let acked = [10u64, 0u64, 42u64];
    let overrides = tv::sample_visual_overrides();

    // Sender reusable buffers.
    let mut builder = FlatBufferBuilder::with_capacity(2048);
    let mut plain: Vec<u8> = Vec::with_capacity(2048);
    let mut sealed: Vec<u8> = Vec::with_capacity(2048 + AEAD_OVERHEAD);
    // Receiver reusable buffer.
    let mut opened: Vec<u8> = Vec::with_capacity(2048);

    let mut run = |tick: u64| -> Result<(), Box<dyn Error>> {
        let input = FrameDeltaInput {
            tick,
            host_time_ms: 1_700_000_000_000 + tick * 16,
            sim_tick: tick * 2,
            scene_rev: 7,
            redundancy: 1,
            upserts: &upserts,
            removes: &removes,
            acked_intent_seq: &acked,
            visual_overrides: &overrides,
        };
        encode_signed_frame_delta_into(&key, &mut builder, &input, &mut plain)?;
        seal_into(
            &room_key,
            room_id,
            epoch,
            AeadKind::Frame,
            &plain,
            &mut sealed,
        )?;

        let opened_epoch = open_into_current_or_prev(
            &room_key,
            epoch,
            None,
            room_id,
            AeadKind::Frame,
            &sealed,
            &mut opened,
        )?;
        assert_eq!(opened_epoch, epoch);

        let delta = verify_and_decode_frame_delta_with_key(&vk, &opened)?;
        assert_eq!(delta.tick(), tick);
        let rx_upserts = delta.upserts().ok_or("missing upserts")?;
        assert_eq!(rx_upserts.len(), 2);
        std::hint::black_box(rx_upserts.get(0).pos().x());
        let rx_overrides = delta.visual_overrides().ok_or("missing visual_overrides")?;
        assert_eq!(rx_overrides.len(), 2);
        std::hint::black_box(rx_overrides.get(0).v0());
        Ok(())
    };

    // Warm-up: stabilize FlatBufferBuilder internal scratch and any lazy one-time state.
    run(1)?;
    run(2)?;

    let before = allocs();
    for tick in 3..=202 {
        run(tick)?;
    }
    let delta_allocs = allocs() - before;
    assert_eq!(
        delta_allocs, 0,
        "hot path allocated {delta_allocs} times over 200 frames"
    );
    Ok(())
}
