//! x0149 完了条件 8: after warm-up, the voice hot path performs no heap allocation per frame —
//! sender (sign → encode → seal) **and** receiver (open → zero-copy checked view decode →
//! verify with a cached key → span digest). Counts allocations on the **current thread** only,
//! so other tests in this binary cannot perturb the measurement.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use alchemy_protocol::audio_wire::{
    open_audio_envelope_into, parse_session_pub, sign_audio_frame, test_vector as tv,
    AudioEnvelopeKind, AudioSpanDigest, AudioStreamCtx, AUDIO_AEAD_OVERHEAD,
};
use alchemy_protocol::decode_limits::decode_audio_frame_view_checked;
use alchemy_protocol::wire_aead::{seal_into, AeadKind};
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::Message;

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
fn audio_hot_path_does_not_allocate_after_warmup() {
    // Sanity: the counter really observes heap allocation.
    let probe = allocs();
    let v = std::hint::black_box(Vec::<u8>::with_capacity(64));
    assert!(allocs() > probe, "allocation counter is not counting");
    drop(v);

    let key = SigningKey::from_bytes(&tv::SEED);
    let pub_bytes = key.verifying_key().to_bytes();
    let ctx = AudioStreamCtx {
        room_id: tv::ROOM_ID,
        sender_sub: tv::SENDER_SUB,
        session_pub: &pub_bytes,
        epoch: tv::EPOCH,
    };
    let room_key = [0x42u8; 32];

    let vk = parse_session_pub(&pub_bytes).expect("session_pub");

    // Sender side.
    let mut frame = tv::frame(1, 1);
    let mut plain: Vec<u8> = Vec::with_capacity(2048);
    let mut sealed: Vec<u8> = Vec::with_capacity(2048 + AUDIO_AEAD_OVERHEAD);
    // Receiver side (all reused across frames).
    let mut opened: Vec<u8> = Vec::with_capacity(2048);
    let mut span = AudioSpanDigest::new();

    let mut run = |seq: u64, frame: &mut alchemy_protocol::AudioFrame| {
        frame.seq = seq;
        frame.capture_tick = seq;
        sign_audio_frame(&key, tv::ROOM_ID, tv::SENDER_SUB, tv::EPOCH, frame).expect("sign");
        plain.clear();
        frame.encode(&mut plain).expect("encode into reused buffer");
        seal_into(
            &room_key,
            tv::ROOM_ID,
            tv::EPOCH,
            AeadKind::Audio,
            &plain,
            &mut sealed,
        )
        .expect("seal");

        let (kind, epoch) = open_audio_envelope_into(
            &room_key,
            tv::EPOCH,
            None,
            tv::ROOM_ID,
            &sealed,
            &mut opened,
        )
        .expect("open");
        assert_eq!(kind, AudioEnvelopeKind::Frame);
        assert_eq!(epoch, tv::EPOCH);
        // Zero-copy view into the opened buffer (prost `decode` would allocate per bytes field).
        let rx = decode_audio_frame_view_checked(&opened).expect("decode");
        let rx_ctx = AudioStreamCtx { epoch, ..ctx };
        // Verify + absorb with a single canonical build.
        span.verify_and_push_frame_view(&vk, &rx_ctx, &rx)
            .expect("verify+digest");
        assert_eq!(rx.seq, seq);
    };
    // Warm-up: first calls size `frame.sig` and any lazy one-time state.
    run(1, &mut frame);
    run(2, &mut frame);

    let before = allocs();
    for seq in 3..=202 {
        run(seq, &mut frame);
    }
    let delta = allocs() - before;
    assert_eq!(delta, 0, "hot path allocated {delta} times over 200 frames");
}
