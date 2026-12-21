//! s-899 micro-benchmark: Protobuf `RenderFrame` delta vs FlatBuffers `FrameDelta`
//! (16 / 128 / 1024 entities) — wire size, roundtrip latency, and heap allocations.
//!
//! Run in release mode:
//!   cargo test --release --manifest-path protocol/Cargo.toml --test frame_delta_bench -- --ignored --nocapture

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::error::Error;
use std::hint::black_box;
use std::time::Instant;

use alchemy_protocol::decode_limits::check_frame;
use alchemy_protocol::frame_delta::{
    encode_signed_frame_delta_into, entity_to_pose, parse_host_pub, test_vector as tv,
    verify_and_decode_frame_delta_with_key, visual_override_from_proto, FlatBufferBuilder,
    FrameDeltaInput,
};
use alchemy_protocol::wire_aead::{
    open, open_into_current_or_prev, seal, seal_into, AeadKind, AEAD_OVERHEAD,
};
use alchemy_protocol::wire_crypto::{
    frame_entities_finite, public_key_bytes, sign_frame, verify_frame,
};
use alchemy_protocol::{entity_trs, Entity, Message, RenderFrame, VolatileVisualOverride};

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAlloc;

// SAFETY: forwards to System allocator; only bumps a thread-local counter without allocating.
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

fn make_entities(count: usize) -> Vec<Entity> {
    (0..count)
        .map(|i| {
            let f = i as f64;
            entity_trs(
                (i + 1) as u32,
                f * 0.5,
                1.25,
                -f * 0.25,
                [0.0, 0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                0.5,
                0.75,
                0.25,
                1.0,
            )
        })
        .collect()
}

fn make_overrides() -> Vec<VolatileVisualOverride> {
    vec![
        VolatileVisualOverride {
            component_id: 1001,
            kind: 1,
            v0: 3.5,
            v1: 0.0,
            v2: 0.0,
        },
        VolatileVisualOverride {
            component_id: 2002,
            kind: 2,
            v0: 0.1,
            v1: 0.6,
            v2: 0.9,
        },
    ]
}

#[test]
#[ignore = "manual release benchmark for s-899"]
fn bench_protobuf_vs_flatbuffers_frame_delta() -> Result<(), Box<dyn Error>> {
    let key = tv::key();
    let host_pub = public_key_bytes(&key);
    let vk = parse_host_pub(&host_pub)?;
    let room_key = [0x42u8; 32];
    let room_id = "bench-room";
    let epoch = 7u64;
    let removes = [9001u32, 9002, 9003, 9004];
    let acked = [10u64, 20, 30, 40];
    let proto_overrides = make_overrides();
    let fb_overrides: Vec<_> = proto_overrides
        .iter()
        .map(visual_override_from_proto)
        .collect();

    println!(
        "| entities | codec | plain_bytes | aead_bytes | tx_us | rx_us | total_us | allocs/frame |"
    );
    println!("|---:|:---|---:|---:|---:|---:|---:|---:|");

    for &(count, iters) in &[(16usize, 2000usize), (128, 1000), (1024, 200)] {
        let proto_entities = make_entities(count);
        let fb_entities: Vec<_> = proto_entities.iter().map(entity_to_pose).collect();

        // --- Protobuf baseline (pre-built frame + warmup for symmetric comparison) ---
        let mut pb_plain_len = 0usize;
        let mut pb_aead_len = 0usize;
        let mut pb_tx_ns = 0u128;
        let mut pb_rx_ns = 0u128;

        let mut pb_frame = RenderFrame {
            tick: 1,
            host_time_ms: 1_700_000_000_000,
            sim_tick: 2,
            scene_rev: 7,
            redundancy: 1,
            upserts: proto_entities.clone(),
            removes: removes.to_vec(),
            acked_intent_seq: acked.to_vec(),
            visual_overrides: proto_overrides.clone(),
            ..Default::default()
        };
        sign_frame(&key, &mut pb_frame);
        let warm_pb_plain = pb_frame.encode_to_vec();
        let warm_pb_env = seal(&room_key, room_id, epoch, AeadKind::Frame, &warm_pb_plain)?;
        let warm_pb_open = open(&room_key, room_id, epoch, AeadKind::Frame, &warm_pb_env)?;
        let warm_pb_dec = RenderFrame::decode(warm_pb_open.as_slice())?;
        check_frame(&warm_pb_dec)?;
        verify_frame(&host_pub, &warm_pb_dec)?;

        let pb_alloc_before = allocs();
        for i in 0..iters {
            let t0 = Instant::now();
            pb_frame.tick = (i + 1) as u64;
            pb_frame.host_time_ms = 1_700_000_000_000 + i as u64 * 16;
            pb_frame.sim_tick = (i + 1) as u64 * 2;
            sign_frame(&key, &mut pb_frame);
            let plain = pb_frame.encode_to_vec();
            pb_plain_len = plain.len();
            let env = seal(&room_key, room_id, epoch, AeadKind::Frame, &plain)?;
            pb_aead_len = env.len();
            pb_tx_ns += t0.elapsed().as_nanos();

            let t1 = Instant::now();
            let opened = open(&room_key, room_id, epoch, AeadKind::Frame, &env)?;
            let dec = RenderFrame::decode(opened.as_slice())?;
            check_frame(&dec)?;
            verify_frame(&host_pub, &dec)?;
            if !frame_entities_finite(&dec) {
                return Err("non-finite proto frame".into());
            }
            black_box(dec.upserts.len());
            pb_rx_ns += t1.elapsed().as_nanos();
        }
        let pb_allocs = (allocs() - pb_alloc_before) as f64 / iters as f64;
        let pb_tx_us = pb_tx_ns as f64 / (iters as f64 * 1000.0);
        let pb_rx_us = pb_rx_ns as f64 / (iters as f64 * 1000.0);
        println!(
            "| {count} | Protobuf | {pb_plain_len} | {pb_aead_len} | {pb_tx_us:.2} | {pb_rx_us:.2} | {:.2} | {pb_allocs:.1} |",
            pb_tx_us + pb_rx_us
        );

        // --- FlatBuffers reused-buffer zero-copy path ---
        let cap = count * 128 + 1024;
        let mut builder = FlatBufferBuilder::with_capacity(cap);
        let mut plain = Vec::with_capacity(cap);
        let mut sealed = Vec::with_capacity(cap + AEAD_OVERHEAD);
        let mut opened = Vec::with_capacity(cap);

        let warm_input = FrameDeltaInput {
            tick: 1,
            host_time_ms: 1_700_000_000_000,
            sim_tick: 2,
            scene_rev: 7,
            redundancy: 1,
            upserts: &fb_entities,
            removes: &removes,
            acked_intent_seq: &acked,
            visual_overrides: &fb_overrides,
        };
        encode_signed_frame_delta_into(&key, &mut builder, &warm_input, &mut plain)?;
        seal_into(
            &room_key,
            room_id,
            epoch,
            AeadKind::Frame,
            &plain,
            &mut sealed,
        )?;
        let _ = open_into_current_or_prev(
            &room_key,
            epoch,
            None,
            room_id,
            AeadKind::Frame,
            &sealed,
            &mut opened,
        )?;
        let _ = verify_and_decode_frame_delta_with_key(&vk, &opened)?;

        let fb_plain_len = plain.len();
        let fb_aead_len = sealed.len();
        let mut fb_tx_ns = 0u128;
        let mut fb_rx_ns = 0u128;

        let fb_alloc_before = allocs();
        for i in 0..iters {
            let t0 = Instant::now();
            let input = FrameDeltaInput {
                tick: (i + 2) as u64,
                host_time_ms: 1_700_000_000_000 + i as u64 * 16,
                sim_tick: (i + 2) as u64 * 2,
                scene_rev: 7,
                redundancy: 1,
                upserts: &fb_entities,
                removes: &removes,
                acked_intent_seq: &acked,
                visual_overrides: &fb_overrides,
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
            fb_tx_ns += t0.elapsed().as_nanos();

            let t1 = Instant::now();
            let _ = open_into_current_or_prev(
                &room_key,
                epoch,
                None,
                room_id,
                AeadKind::Frame,
                &sealed,
                &mut opened,
            )?;
            let dec = verify_and_decode_frame_delta_with_key(&vk, &opened)?;
            black_box(dec.upserts().map(|u| u.len()));
            fb_rx_ns += t1.elapsed().as_nanos();
        }
        let fb_allocs = (allocs() - fb_alloc_before) as f64 / iters as f64;
        let fb_tx_us = fb_tx_ns as f64 / (iters as f64 * 1000.0);
        let fb_rx_us = fb_rx_ns as f64 / (iters as f64 * 1000.0);
        println!(
            "| {count} | FlatBuffers | {fb_plain_len} | {fb_aead_len} | {fb_tx_us:.2} | {fb_rx_us:.2} | {:.2} | {fb_allocs:.1} |",
            fb_tx_us + fb_rx_us
        );
    }

    Ok(())
}
