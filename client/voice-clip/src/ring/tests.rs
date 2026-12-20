use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alchemy_protocol::audio_wire::{AudioFrameView, AudioStreamCtx};
use alchemy_protocol::wire_crypto::generate_signing_key;
use alchemy_protocol::AudioCodec;

use crate::config::VoiceClipConfig;
use crate::stream::Origin;

use super::VoiceClipRingBuffer;

#[test]
fn drop_releases_live_ring_and_draft() {
    let key = generate_signing_key();
    let pubkey = key.verifying_key().to_bytes();
    let ctx = AudioStreamCtx {
        room_id: "room",
        sender_sub: "alice",
        session_pub: &pubkey,
        epoch: 1,
    };
    let t0 = Instant::now();
    let probe = Rc::new(Cell::new(None));

    let mut ring = VoiceClipRingBuffer::new(VoiceClipConfig::default());
    ring.set_drop_probe(Rc::clone(&probe));
    ring.set_room("room").unwrap();
    let payload = [7u8; 60];
    let sig = [1u8; 64];
    for seq in 0..10u64 {
        let view = AudioFrameView {
            seq,
            capture_tick: seq,
            timestamp_ms: 0,
            codec: AudioCodec::Opus as i32,
            payload: &payload,
            sig: &sig,
        };
        ring.push_frame(
            Origin::Received,
            &ctx,
            &view,
            t0 + Duration::from_millis(20 * seq),
        )
        .unwrap();
    }
    ring.begin_draft("alice", false, t0 + Duration::from_secs(1))
        .unwrap();
    assert_eq!(ring.frame_count(), 10);
    assert!(ring.has_draft(t0 + Duration::from_secs(1)));

    drop(ring);
    // (frames held, bytes held, draft freed) observed at the end of `Drop`.
    assert_eq!(probe.get(), Some((0, 0, true)));
}
