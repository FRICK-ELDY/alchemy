//! x014f completion criteria 2–6 against the public API, using real Ed25519 signatures.

use std::time::{Duration, Instant};

use alchemy_protocol::audio_wire::{
    audit_checkpoint, sign_audio_checkpoint, sign_audio_frame, verify_audio_checkpoint,
    verify_audio_frame, AudioSpanDigest, AudioStreamCtx, CheckpointAudit,
};
use alchemy_protocol::decode_limits::{check_voice_report_clip, MAX_VOICE_REPORT_BYTES};
use alchemy_protocol::wire_crypto::{generate_signing_key, SigningKey};
use alchemy_protocol::{AudioCheckpoint, AudioCodec, AudioFrame, Message, VoiceReportClip};
use alchemy_voice_clip::{
    DraftError, Origin, RingError, VoiceClipConfig, VoiceClipRingBuffer, DRAFT_TTL_CEILING,
    WINDOW_CEILING,
};

const ROOM: &str = "room-1";
const TICK: Duration = Duration::from_millis(20);

struct Speaker {
    key: SigningKey,
    sub: &'static str,
    epoch: u64,
}

impl Speaker {
    fn new(sub: &'static str, epoch: u64) -> Self {
        Self {
            key: generate_signing_key(),
            sub,
            epoch,
        }
    }

    fn pubkey(&self) -> [u8; 32] {
        self.key.verifying_key().to_bytes()
    }

    fn frame(&self, seq: u64, timestamp_ms: u64, payload_len: usize) -> AudioFrame {
        let mut f = AudioFrame {
            seq,
            capture_tick: seq,
            timestamp_ms,
            codec: AudioCodec::Opus as i32,
            payload: vec![(seq % 251) as u8; payload_len],
            sig: Vec::new(),
        };
        sign_audio_frame(&self.key, ROOM, self.sub, self.epoch, &mut f).unwrap();
        f
    }

    fn push(&self, ring: &mut VoiceClipRingBuffer, origin: Origin, f: &AudioFrame, at: Instant) {
        self.try_push(ring, origin, f, at).unwrap();
    }

    fn try_push(
        &self,
        ring: &mut VoiceClipRingBuffer,
        origin: Origin,
        f: &AudioFrame,
        at: Instant,
    ) -> Result<(), RingError> {
        let pk = self.pubkey();
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: self.sub,
            session_pub: &pk,
            epoch: self.epoch,
        };
        ring.push_frame(origin, &ctx, &f.view(), at)
    }

    /// Signed checkpoint over `frames` (contiguous seq).
    fn checkpoint(&self, frames: &[AudioFrame]) -> AudioCheckpoint {
        let pk = self.pubkey();
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: self.sub,
            session_pub: &pk,
            epoch: self.epoch,
        };
        let mut digest = AudioSpanDigest::new();
        for f in frames {
            digest.push_frame(&ctx, f).unwrap();
        }
        let mut c = digest.to_checkpoint().unwrap();
        sign_audio_checkpoint(&self.key, ROOM, self.sub, self.epoch, &mut c).unwrap();
        c
    }

    fn push_checkpoint(
        &self,
        ring: &mut VoiceClipRingBuffer,
        origin: Origin,
        c: &AudioCheckpoint,
        at: Instant,
    ) -> Result<(), RingError> {
        let pk = self.pubkey();
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: self.sub,
            session_pub: &pk,
            epoch: self.epoch,
        };
        ring.push_checkpoint(origin, &ctx, c, at)
    }
}

fn ring() -> VoiceClipRingBuffer {
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig::default());
    r.set_room(ROOM).unwrap();
    r
}

fn at(t0: Instant, ms: u64) -> Instant {
    t0 + Duration::from_millis(ms)
}

fn seqs(clip: &VoiceReportClip, stream: usize) -> Vec<u64> {
    clip.streams[stream].frames.iter().map(|f| f.seq).collect()
}

#[test]
fn old_frames_are_pushed_out_after_60s_by_local_time() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    // 70 s of 20 ms frames.
    for seq in 0..3500u64 {
        let f = a.frame(seq, seq * 20, 60);
        a.push(&mut r, Origin::Received, &f, t0 + TICK * seq as u32);
    }
    let now = t0 + TICK * 3499;
    let clip = r.extract("alice", false, now).unwrap();
    let s = seqs(&clip, 0);
    // Age <= 60 s at 20 ms spacing: 3001 frames, the oldest being seq 499.
    assert_eq!(s.len(), 3001);
    assert_eq!(s[0], 499);
    assert_eq!(*s.last().unwrap(), 3499);
    assert_eq!(r.frame_count(), 3001);
}

#[test]
fn nothing_arriving_still_expires_by_extract_and_prune() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    for seq in 0..50u64 {
        let f = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    // "Muted" at ~1 s: no more ingest. Still available inside the 60 s window ...
    assert!(r.extract("alice", false, at(t0, 30_000)).is_some());
    // ... and gone after it, even without a prune.
    assert!(r.extract("alice", false, at(t0, 62_000)).is_none());
    r.prune(at(t0, 62_000));
    assert!(r.is_empty());
    assert_eq!(r.byte_count(), 0);
}

#[test]
fn only_the_last_60s_before_the_mute_remain() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    // 100 s of speech then mute (no further ingest).
    for seq in 0..5000u64 {
        let f = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &f, t0 + TICK * seq as u32);
    }
    let mute_at = t0 + TICK * 4999;
    let clip = r
        .extract("alice", false, mute_at + Duration::from_secs(10))
        .unwrap();
    // 10 s after the mute the window reaches back to 50 s of speech.
    assert_eq!(clip.streams[0].frames.len(), 2501);
}

#[test]
fn sender_timestamp_ms_never_controls_retention() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    // Future, past, and zero sender clocks all age purely by local arrival time.
    let stamps = [u64::MAX, 0, 1, u64::MAX / 2, 1_000];
    for (i, ts) in stamps.iter().enumerate() {
        let f = a.frame(i as u64, *ts, 60);
        a.push(&mut r, Origin::Received, &f, at(t0, i as u64 * 20));
    }
    let clip = r.extract("alice", false, at(t0, 59_000)).unwrap();
    assert_eq!(clip.streams[0].frames.len(), 5);
    // Frames age out one by one in arrival order, whatever their `timestamp_ms` said.
    let clip = r.extract("alice", false, at(t0, 60_050)).unwrap();
    assert_eq!(seqs(&clip, 0), vec![3, 4]);
    assert!(r.extract("alice", false, at(t0, 60_200)).is_none());
}

#[test]
fn backwards_clock_never_extends_the_window() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let f0 = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f0, at(t0, 100_000));
    // An older `now` is clamped to the latest seen: the frame is treated as arriving at 100 s.
    let f1 = a.frame(1, 0, 60);
    a.push(&mut r, Origin::Received, &f1, at(t0, 0));
    assert!(r.extract("alice", false, at(t0, 0)).is_some());
    assert!(r.extract("alice", false, at(t0, 161_000)).is_none());
}

#[test]
fn byte_cap_evicts_oldest_first() {
    let t0 = Instant::now();
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig {
        max_bytes: 64 * 1024, // clamp floor
        ..VoiceClipConfig::default()
    });
    r.set_room(ROOM).unwrap();
    let a = Speaker::new("alice", 1);
    for seq in 0..300u64 {
        let f = a.frame(seq, 0, 1000);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    assert!(r.byte_count() <= 64 * 1024, "bytes {}", r.byte_count());
    let clip = r.extract("alice", false, at(t0, 6_000)).unwrap();
    let s = seqs(&clip, 0);
    assert!(s.len() < 300 && s.len() > 20);
    assert_eq!(*s.last().unwrap(), 299, "newest must survive");
    assert_eq!(s.len(), r.frame_count());
    // Contiguous tail, i.e. strictly the oldest were dropped.
    assert!(s.windows(2).all(|w| w[1] == w[0] + 1));
}

#[test]
fn frame_cap_evicts_oldest_across_streams() {
    let t0 = Instant::now();
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig {
        max_frames: 10,
        ..VoiceClipConfig::default()
    });
    r.set_room(ROOM).unwrap();
    let a = Speaker::new("alice", 1);
    let b = Speaker::new("bob", 1);
    for seq in 0..10u64 {
        let fa = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &fa, at(t0, seq * 40));
        let fb = b.frame(seq, 0, 60);
        b.push(&mut r, Origin::Received, &fb, at(t0, seq * 40 + 20));
    }
    assert_eq!(r.frame_count(), 10);
    let ca = r.extract("alice", false, at(t0, 1_000)).unwrap();
    let cb = r.extract("bob", false, at(t0, 1_000)).unwrap();
    // Interleaved arrivals: the newest five of each survive.
    assert_eq!(seqs(&ca, 0), vec![5, 6, 7, 8, 9]);
    assert_eq!(seqs(&cb, 0), vec![5, 6, 7, 8, 9]);
}

#[test]
fn per_stream_cap_stops_a_flooder_from_evicting_others() {
    let t0 = Instant::now();
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig {
        max_frames_per_stream: 20,
        ..VoiceClipConfig::default()
    });
    r.set_room(ROOM).unwrap();
    let victim = Speaker::new("victim", 1);
    let flood = Speaker::new("flood", 1);
    for seq in 0..10u64 {
        let f = victim.frame(seq, 0, 60);
        victim.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    for seq in 0..5_000u64 {
        let f = flood.frame(seq, 0, 60);
        flood.push(&mut r, Origin::Received, &f, at(t0, 200 + seq));
    }
    assert_eq!(
        r.extract("victim", false, at(t0, 6_000)).unwrap().streams[0]
            .frames
            .len(),
        10
    );
    assert_eq!(
        r.extract("flood", false, at(t0, 6_000)).unwrap().streams[0]
            .frames
            .len(),
        20
    );
}

#[test]
fn stream_cap_evicts_the_least_recently_active_stream() {
    let t0 = Instant::now();
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig {
        max_streams: 2,
        ..VoiceClipConfig::default()
    });
    r.set_room(ROOM).unwrap();
    let speakers = [
        Speaker::new("s0", 1),
        Speaker::new("s1", 1),
        Speaker::new("s2", 1),
    ];
    for (i, s) in speakers.iter().enumerate() {
        let f = s.frame(0, 0, 60);
        s.push(&mut r, Origin::Received, &f, at(t0, i as u64 * 100));
    }
    assert_eq!(r.stream_count(), 2);
    assert!(r.extract("s0", false, at(t0, 300)).is_none());
    assert!(r.extract("s1", false, at(t0, 300)).is_some());
    assert!(r.extract("s2", false, at(t0, 300)).is_some());
}

#[test]
fn extract_targets_one_user_and_own_audio_is_an_independent_choice() {
    let t0 = Instant::now();
    let mut r = ring();
    let target = Speaker::new("target", 1);
    let other = Speaker::new("other", 1);
    let me = Speaker::new("me", 1);
    for seq in 0..5u64 {
        let ft = target.frame(seq, 0, 60);
        target.push(&mut r, Origin::Received, &ft, at(t0, seq * 60));
        let fo = other.frame(seq, 0, 60);
        other.push(&mut r, Origin::Received, &fo, at(t0, seq * 60 + 20));
        let fm = me.frame(seq, 0, 60);
        me.push(&mut r, Origin::Sent, &fm, at(t0, seq * 60 + 40));
    }
    let now = at(t0, 1_000);

    let without = r.extract("target", false, now).unwrap();
    assert_eq!(without.room_id, ROOM);
    assert_eq!(without.streams.len(), 1);
    assert_eq!(without.streams[0].sender_sub, "target");

    let with = r.extract("target", true, now).unwrap();
    let subs: Vec<&str> = with.streams.iter().map(|s| s.sender_sub.as_str()).collect();
    assert_eq!(subs, vec!["target", "me"]);

    // Own audio is never selected as the *target* of a received cut.
    assert!(r.extract("me", false, now).is_none());
    // Unknown target but own audio requested: only own.
    let only_own = r.extract("nobody", true, now).unwrap();
    assert_eq!(only_own.streams.len(), 1);
    assert_eq!(only_own.streams[0].sender_sub, "me");
}

#[test]
fn keys_and_epochs_are_separate_chronological_streams() {
    let t0 = Instant::now();
    let mut r = ring();
    // Same sub: epoch 1 / key A, then rejoin with epoch 2 / key B, then key C on epoch 2.
    let a1 = Speaker::new("alice", 1);
    let a2 = Speaker::new("alice", 2);
    let a3 = Speaker::new("alice", 2);
    // Same sub, three distinct (session_pub, epoch) identities: never merged.
    for (i, sp) in [&a1, &a2, &a3].into_iter().enumerate() {
        for seq in 0..3u64 {
            let f = sp.frame(seq, 0, 60);
            sp.push(
                &mut r,
                Origin::Received,
                &f,
                at(t0, i as u64 * 1_000 + seq * 20),
            );
        }
    }
    assert_eq!(r.stream_count(), 3);
    let clip = r.extract("alice", false, at(t0, 5_000)).unwrap();
    let ids: Vec<(u64, Vec<u8>)> = clip
        .streams
        .iter()
        .map(|s| (s.epoch, s.session_pub.clone()))
        .collect();
    assert_eq!(
        ids,
        vec![
            (1, a1.pubkey().to_vec()),
            (2, a2.pubkey().to_vec()),
            (2, a3.pubkey().to_vec())
        ]
    );
    for s in &clip.streams {
        assert_eq!(s.frames.len(), 3);
    }
}

#[test]
fn cut_keeps_signature_context_and_checkpoint_audit_works() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 7);
    let frames: Vec<AudioFrame> = (0..50u64).map(|s| a.frame(s, 123, 60)).collect();
    for (i, f) in frames.iter().enumerate() {
        a.push(&mut r, Origin::Received, f, at(t0, i as u64 * 20));
    }
    let ckpt = a.checkpoint(&frames);
    a.push_checkpoint(&mut r, Origin::Received, &ckpt, at(t0, 1_000))
        .unwrap();

    let clip = r.extract("alice", false, at(t0, 1_100)).unwrap();
    let s = &clip.streams[0];
    let pk = s.session_pub.clone();
    let ctx = AudioStreamCtx {
        room_id: &clip.room_id,
        sender_sub: &s.sender_sub,
        session_pub: &pk,
        epoch: s.epoch,
    };
    let mut digest = AudioSpanDigest::new();
    for f in &s.frames {
        verify_audio_frame(&ctx, f).expect("cut frames must still verify");
        digest.push_frame(&ctx, f).unwrap();
    }
    assert_eq!(s.checkpoints.len(), 1);
    let c = &s.checkpoints[0];
    verify_audio_checkpoint(&ctx, c).expect("cut checkpoint must still verify");
    assert_eq!(
        audit_checkpoint(Some(c), &digest, &ctx),
        CheckpointAudit::Verified
    );

    // Wrong room / epoch in the reconstructed context does not verify (context is preserved).
    let bad = AudioStreamCtx { epoch: 8, ..ctx };
    assert!(verify_audio_frame(&bad, &s.frames[0]).is_err());
}

#[test]
fn checkpoints_outside_the_cut_are_left_out() {
    let t0 = Instant::now();
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig {
        max_frames_per_stream: 10,
        ..VoiceClipConfig::default()
    });
    r.set_room(ROOM).unwrap();
    let a = Speaker::new("alice", 1);
    let frames: Vec<AudioFrame> = (0..30u64).map(|s| a.frame(s, 0, 60)).collect();
    for (i, f) in frames.iter().enumerate() {
        a.push(&mut r, Origin::Received, f, at(t0, i as u64 * 20));
    }
    // Early span fully evicted (cap keeps seq 20..=29), late span overlaps.
    a.push_checkpoint(
        &mut r,
        Origin::Received,
        &a.checkpoint(&frames[0..10]),
        at(t0, 700),
    )
    .unwrap();
    a.push_checkpoint(
        &mut r,
        Origin::Received,
        &a.checkpoint(&frames[20..30]),
        at(t0, 800),
    )
    .unwrap();
    let clip = r.extract("alice", false, at(t0, 900)).unwrap();
    let c = &clip.streams[0].checkpoints;
    assert_eq!(c.len(), 1);
    assert_eq!((c[0].start_seq, c[0].end_seq), (20, 29));
}

#[test]
fn rejects_bad_input_and_stores_nothing() {
    let t0 = Instant::now();
    let a = Speaker::new("alice", 1);
    let f = a.frame(5, 0, 60);

    // No room yet.
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig::default());
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &f, t0),
        Err(RingError::NoRoom)
    );

    // Wrong room.
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig::default());
    r.set_room("other-room").unwrap();
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &f, t0),
        Err(RingError::RoomMismatch)
    );

    let mut r = ring();
    // Duplicate / reordered seq.
    a.push(&mut r, Origin::Received, &f, t0);
    let older = a.frame(4, 0, 60);
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &older, t0),
        Err(RingError::NotIncreasing { last: 5, next: 4 })
    );
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &f, t0),
        Err(RingError::NotIncreasing { last: 5, next: 5 })
    );
    // Bad sig length / codec / payload size.
    let mut bad = a.frame(6, 0, 60);
    bad.sig.pop();
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &bad, t0),
        Err(RingError::BadSigLen(63))
    );
    let mut bad = a.frame(6, 0, 60);
    bad.codec = AudioCodec::Unspecified as i32;
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &bad, t0),
        Err(RingError::UnknownCodec(0))
    );
    // Signing refuses oversize payloads, so grow a validly signed frame after the fact.
    let mut bad = a.frame(6, 0, 60);
    bad.payload = vec![0; 1276];
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &bad, t0),
        Err(RingError::PayloadTooLarge(1276))
    );
    // Short session_pub, then a weak key. Only the Ed25519 identity point (y = 1) is probed here:
    // other small-order points are covered by `parse_session_pub`'s own tests in the protocol.
    let ctx = AudioStreamCtx {
        room_id: ROOM,
        sender_sub: "alice",
        session_pub: &[1u8; 31],
        epoch: 1,
    };
    assert_eq!(
        r.push_frame(Origin::Received, &ctx, &f.view(), t0),
        Err(RingError::BadSessionPub)
    );
    let mut identity = [0u8; 32];
    identity[0] = 1; // the identity point: small order, must never be trusted
    let ctx = AudioStreamCtx {
        session_pub: &identity,
        ..ctx
    };
    assert_eq!(
        r.push_frame(Origin::Received, &ctx, &f.view(), t0),
        Err(RingError::BadSessionPub)
    );
    // Empty sender.
    let pk = a.pubkey();
    let ctx = AudioStreamCtx {
        room_id: ROOM,
        sender_sub: "",
        session_pub: &pk,
        epoch: 1,
    };
    assert_eq!(
        r.push_frame(Origin::Received, &ctx, &f.view(), t0),
        Err(RingError::BadSenderSub)
    );
    // Only the one good frame was ever stored.
    assert_eq!(r.frame_count(), 1);
    assert_eq!(r.stream_count(), 1);

    // Checkpoint structure.
    let frames: Vec<AudioFrame> = (0..3u64).map(|s| a.frame(s, 0, 60)).collect();
    let mut c = a.checkpoint(&frames);
    c.frame_count = 4;
    assert_eq!(
        a.push_checkpoint(&mut r, Origin::Received, &c, t0),
        Err(RingError::BadCheckpoint)
    );
    let mut c = a.checkpoint(&frames);
    c.frames_digest.pop();
    assert_eq!(
        a.push_checkpoint(&mut r, Origin::Received, &c, t0),
        Err(RingError::BadCheckpoint)
    );
}

#[test]
fn set_room_to_another_room_frees_the_live_ring() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let f = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f, t0);
    r.set_room(ROOM).unwrap(); // same room: kept
    assert_eq!(r.frame_count(), 1);
    r.set_room("room-2").unwrap();
    assert!(r.is_empty());
    assert_eq!(r.room_id(), Some("room-2"));
    assert_eq!(r.set_room(""), Err(RingError::BadRoomId));
}

#[test]
fn clear_and_leave_room_empty_the_ring() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    for seq in 0..20u64 {
        let f = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    let frames: Vec<AudioFrame> = (0..20u64).map(|s| a.frame(s, 0, 60)).collect();
    a.push_checkpoint(
        &mut r,
        Origin::Received,
        &a.checkpoint(&frames),
        at(t0, 500),
    )
    .unwrap();
    assert!(r.frame_count() > 0 && r.byte_count() > 0);
    r.clear();
    assert!(r.is_empty());
    assert_eq!(
        (r.frame_count(), r.byte_count(), r.stream_count()),
        (0, 0, 0)
    );
    assert!(r.extract("alice", false, at(t0, 600)).is_none());

    // Still bound to the room after clear; usable again (seq state is also fresh).
    let f = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f, at(t0, 700));
    r.leave_room();
    assert!(r.is_empty());
    assert_eq!(r.room_id(), None);
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &a.frame(1, 0, 60), at(t0, 800)),
        Err(RingError::NoRoom)
    );
}

#[test]
fn leaving_without_a_draft_leaves_no_audio_behind() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    for seq in 0..20u64 {
        let f = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    r.leave_room();
    assert!(!r.has_draft(at(t0, 1_000)));
    assert!(r.draft(at(t0, 1_000)).is_none());
    assert!(r.extract("alice", true, at(t0, 1_000)).is_none());
}

#[test]
fn explicit_draft_survives_leave_until_expiry_and_is_independent_of_the_ring() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let me = Speaker::new("me", 1);
    for seq in 0..20u64 {
        let f = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
        let m = me.frame(seq, 0, 60);
        me.push(&mut r, Origin::Sent, &m, at(t0, seq * 20 + 10));
    }
    // No draft until the user asks for one.
    assert!(!r.has_draft(at(t0, 500)));
    r.begin_draft("alice", false, at(t0, 1_000)).unwrap();
    assert_eq!(
        r.begin_draft("alice", false, at(t0, 1_001)),
        Err(DraftError::AlreadyActive)
    );

    r.leave_room();
    assert!(r.is_empty());
    let d = r.draft(at(t0, 2_000)).expect("draft survives leave");
    assert_eq!(d.room_id, ROOM);
    assert_eq!(d.streams.len(), 1, "own audio was not selected");
    assert_eq!(d.streams[0].sender_sub, "alice");
    assert_eq!(d.streams[0].frames.len(), 20);

    // Still there just before 5 minutes after creation, gone after.
    let created = at(t0, 1_000);
    assert!(r.draft(created + DRAFT_TTL_CEILING).is_some());
    assert!(r
        .draft(created + DRAFT_TTL_CEILING + Duration::from_millis(1))
        .is_none());
    assert!(!r.has_draft(created + DRAFT_TTL_CEILING + Duration::from_secs(1)));
}

#[test]
fn has_draft_reports_unexpired_only_and_ingest_frees_an_expired_draft() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let f = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f, t0);
    r.begin_draft("alice", false, at(t0, 10)).unwrap();
    let created = at(t0, 10);
    assert!(r.has_draft(created + DRAFT_TTL_CEILING));
    let late = created + DRAFT_TTL_CEILING + Duration::from_millis(1);
    // Expired but not yet freed: reported as no draft.
    assert!(!r.has_draft(late));
    // Any ingest frees it.
    let f = a.frame(1, 0, 60);
    a.push(&mut r, Origin::Received, &f, late);
    assert!(!r.has_draft(created));
    assert_eq!(r.begin_draft("alice", false, late), Ok(()));
}

#[test]
fn draft_can_include_own_audio_and_is_released_explicitly() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let me = Speaker::new("me", 1);
    let f = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f, t0);
    let m = me.frame(0, 0, 60);
    me.push(&mut r, Origin::Sent, &m, t0);
    r.begin_draft("alice", true, at(t0, 100)).unwrap();
    assert_eq!(r.draft(at(t0, 200)).unwrap().streams.len(), 2);

    // Live ring keeps rolling without touching the draft.
    r.clear();
    assert!(r.has_draft(at(t0, 250)));

    r.release_draft(); // send success / discard
    assert!(!r.has_draft(at(t0, 250)));
    // A fresh draft can start once the previous is released (needs audio again).
    assert_eq!(
        r.begin_draft("alice", false, at(t0, 300)),
        Err(DraftError::Empty)
    );
}

#[test]
fn sign_out_frees_the_draft_too() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let f = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f, t0);
    r.begin_draft("alice", false, at(t0, 10)).unwrap();
    r.sign_out();
    assert!(!r.has_draft(at(t0, 20)));
    assert!(r.is_empty());
    assert_eq!(r.room_id(), None);
}

#[test]
fn draft_is_empty_error_when_nothing_selectable() {
    let t0 = Instant::now();
    let mut r = ring();
    assert_eq!(r.begin_draft("alice", true, t0), Err(DraftError::Empty));
    let mut no_room = VoiceClipRingBuffer::new(VoiceClipConfig::default());
    assert_eq!(
        no_room.begin_draft("alice", true, t0),
        Err(DraftError::Empty)
    );
}

#[test]
fn config_cannot_exceed_wire_ceilings() {
    let c = VoiceClipConfig {
        window: Duration::from_secs(3600),
        draft_ttl: Duration::from_secs(86_400),
        max_frames: usize::MAX,
        max_bytes: usize::MAX,
        max_streams: usize::MAX,
        max_frames_per_stream: usize::MAX,
        max_bytes_per_stream: usize::MAX,
        max_checkpoints_per_stream: usize::MAX,
    }
    .clamped();
    assert_eq!(c.window, WINDOW_CEILING);
    assert_eq!(c.draft_ttl, DRAFT_TTL_CEILING);
    assert!(c.max_bytes <= 8 * 1024 * 1024);
    assert!(c.max_bytes_per_stream <= c.max_bytes);
    assert!(c.max_streams <= 64);
    assert!(c.max_frames_per_stream <= 3_100);
    assert!(c.max_checkpoints_per_stream <= 70);
    let low = VoiceClipConfig {
        window: Duration::ZERO,
        max_frames: 0,
        ..VoiceClipConfig::default()
    }
    .clamped();
    assert!(low.window >= Duration::from_secs(1));
    assert_eq!(low.max_frames, 1);
}

#[test]
fn byte_flood_from_one_stream_cannot_evict_another_streams_evidence() {
    let t0 = Instant::now();
    let mut r = ring();
    let victim = Speaker::new("victim", 1);
    let flood = Speaker::new("flood", 1);
    for seq in 0..10u64 {
        let f = victim.frame(seq, 0, 60);
        victim.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    // 55 s of maximum-size payloads at 50 fps from a single stream (about 3.7 MB if unbounded).
    for seq in 0..2_750u64 {
        let f = flood.frame(seq, 0, 1275);
        flood.push(&mut r, Origin::Received, &f, at(t0, 1_000 + seq * 20));
    }
    let now = at(t0, 58_000);
    assert_eq!(
        r.extract("victim", false, now).unwrap().streams[0]
            .frames
            .len(),
        10
    );
    let flood_frames = r.extract("flood", false, now).unwrap().streams[0]
        .frames
        .len();
    assert!(
        flood_frames < 2_750,
        "flooder must be bounded by its own byte cap"
    );
    assert!(r.byte_count() <= r.config().max_bytes_per_stream + 64 * 1024);

    // No accounting drift: everything ages out to exactly zero.
    r.prune(at(t0, 200_000));
    assert_eq!(
        (r.frame_count(), r.byte_count(), r.stream_count()),
        (0, 0, 0)
    );
}

#[test]
fn byte_cap_evicts_oldest_across_streams_including_checkpoints() {
    let t0 = Instant::now();
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig {
        max_bytes: 64 * 1024,
        max_bytes_per_stream: 64 * 1024,
        ..VoiceClipConfig::default()
    });
    r.set_room(ROOM).unwrap();
    let bob = Speaker::new("bob", 1);
    let bob_frames: Vec<AudioFrame> = (0..3u64).map(|s| bob.frame(s, 0, 60)).collect();
    for (i, f) in bob_frames.iter().enumerate() {
        bob.push(&mut r, Origin::Received, f, at(t0, i as u64 * 10));
    }
    bob.push_checkpoint(
        &mut r,
        Origin::Received,
        &bob.checkpoint(&bob_frames),
        at(t0, 40),
    )
    .unwrap();
    assert!(
        r.extract("bob", false, at(t0, 50)).unwrap().streams[0]
            .checkpoints
            .len()
            == 1
    );

    // Newer traffic from two other streams pushes the total over the byte cap: bob's older
    // frames, then his checkpoint, go first (the checkpoint branch of oldest-first eviction).
    let alice = Speaker::new("alice", 1);
    let carol = Speaker::new("carol", 1);
    for seq in 0..60u64 {
        let f = alice.frame(seq, 0, 1275);
        alice.push(&mut r, Origin::Received, &f, at(t0, 100 + seq * 20));
    }
    for seq in 0..60u64 {
        let f = carol.frame(seq, 0, 1275);
        carol.push(&mut r, Origin::Received, &f, at(t0, 1_400 + seq * 20));
    }
    assert!(r.byte_count() <= 64 * 1024);
    assert!(r.extract("bob", false, at(t0, 3_000)).is_none());
    let clip = r.extract("carol", false, at(t0, 3_000)).unwrap();
    assert_eq!(*seqs(&clip, 0).last().unwrap(), 59, "newest must survive");
}

#[test]
fn draft_succeeds_even_when_the_whole_ring_at_its_byte_cap_is_cut() {
    let t0 = Instant::now();
    // Per-stream cap == total cap: the cut (alice + own) is exactly the ring's contents.
    let mut r = VoiceClipRingBuffer::new(VoiceClipConfig {
        max_bytes: 64 * 1024,
        max_bytes_per_stream: 64 * 1024,
        ..VoiceClipConfig::default()
    });
    r.set_room(ROOM).unwrap();
    let alice = Speaker::new("alice", 1);
    let me = Speaker::new("me", 1);
    for seq in 0..200u64 {
        let f = alice.frame(seq, 0, 1275);
        alice.push(&mut r, Origin::Received, &f, at(t0, seq * 40));
        let m = me.frame(seq, 0, 1275);
        me.push(&mut r, Origin::Sent, &m, at(t0, seq * 40 + 20));
    }
    assert!(r.byte_count() > 60 * 1024, "ring should be at its cap");
    r.begin_draft("alice", true, at(t0, 8_100)).unwrap();
    let draft = r.draft(at(t0, 8_100)).unwrap();
    assert_eq!(draft.streams.len(), 2);

    // Default config, one stream of maximum-size payloads for the whole window.
    let mut r = ring();
    for seq in 0..3_000u64 {
        let f = alice.frame(seq, 0, 1275);
        alice.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    r.begin_draft("alice", false, at(t0, 60_000)).unwrap();
}

#[test]
fn extracted_clip_passes_report_intake_limits() {
    let t0 = Instant::now();
    let mut r = ring();
    let alice = Speaker::new("alice", 1);
    let me = Speaker::new("me", 2);
    let frames: Vec<AudioFrame> = (0..100u64).map(|s| alice.frame(s, 0, 60)).collect();
    for (i, f) in frames.iter().enumerate() {
        alice.push(&mut r, Origin::Received, f, at(t0, i as u64 * 20));
        let m = me.frame(i as u64, 0, 60);
        me.push(&mut r, Origin::Sent, &m, at(t0, i as u64 * 20 + 5));
    }
    alice
        .push_checkpoint(
            &mut r,
            Origin::Received,
            &alice.checkpoint(&frames),
            at(t0, 2_100),
        )
        .unwrap();
    let clip = r.extract("alice", true, at(t0, 2_200)).unwrap();
    check_voice_report_clip(&clip).expect("a cut must be submittable as-is");
    assert!(clip.encoded_len() <= MAX_VOICE_REPORT_BYTES);
}

#[test]
fn rejects_sender_sub_outside_the_report_charset() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let f = a.frame(0, 0, 60);
    let pk = a.pubkey();
    for bad in ["bad/sub", "a b", "wild*", "", "\u{fc}"] {
        let ctx = AudioStreamCtx {
            room_id: ROOM,
            sender_sub: bad,
            session_pub: &pk,
            epoch: 1,
        };
        assert_eq!(
            r.push_frame(Origin::Received, &ctx, &f.view(), t0),
            Err(RingError::BadSenderSub),
            "{bad:?}"
        );
    }
    assert!(r.is_empty());
}

#[test]
fn rejections_that_fail_structure_checks_do_not_advance_the_clock() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let f = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f, t0);
    // A malformed frame claiming to arrive 200 s later must not age out held audio.
    let mut bad = a.frame(1, 0, 60);
    bad.sig.pop();
    assert_eq!(
        a.try_push(&mut r, Origin::Received, &bad, at(t0, 200_000)),
        Err(RingError::BadSigLen(63))
    );
    assert!(r.extract("alice", false, at(t0, 1_000)).is_some());
    assert_eq!(r.frame_count(), 1);
}

#[test]
fn a_max_size_flooder_cannot_degrade_another_streams_retention_through_shared_buffers() {
    let t0 = Instant::now();
    let mut r = ring();
    let flood = Speaker::new("flood", 1);
    let victim = Speaker::new("victim", 1);
    // Chronological: the flooder (maximum-size payloads, 0-30 s) reaches its own byte cap and keeps
    // recycling 1275-byte buffers; a quiet 60-byte stream joins at 16 s and talks past 60 s.
    for step in 0..3_900u64 {
        let t = at(t0, step * 20);
        if step < 1_500 {
            let f = flood.frame(step, 0, 1275);
            flood.push(&mut r, Origin::Received, &f, t);
        }
        if step >= 800 {
            let f = victim.frame(step - 800, 0, 60);
            victim.push(&mut r, Origin::Received, &f, t);
        }
    }
    let clip = r.extract("victim", false, at(t0, 3_899 * 20)).unwrap();
    assert_eq!(
        clip.streams[0].frames.len(),
        3_001,
        "a full 60 s window must be kept"
    );
}

#[test]
fn a_burst_of_big_frames_does_not_permanently_shrink_the_streams_own_window() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    // 5 s of maximum-size frames, then ordinary 60-byte frames for 70 s.
    for seq in 0..250u64 {
        let f = a.frame(seq, 0, 1275);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    for seq in 250..3_750u64 {
        let f = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    let clip = r.extract("alice", false, at(t0, 3_749 * 20)).unwrap();
    assert_eq!(clip.streams[0].frames.len(), 3_001);
    assert!(r.byte_count() < r.config().max_bytes_per_stream);
}

#[test]
fn documented_per_stream_byte_cap_bound_holds_at_192_bytes_and_not_at_256() {
    let t0 = Instant::now();
    let a = Speaker::new("alice", 1);
    // Default per-stream cap: a full 60 s window (3001 frames at 20 ms) of 192-byte payloads fits.
    let mut r = ring();
    for seq in 0..3_001u64 {
        let f = a.frame(seq, 0, 192);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    assert_eq!(r.frame_count(), 3_001);
    // One class up (193..=256 bytes, about 77-102 kbps) no longer fits 60 s: the newest are kept.
    let mut r = ring();
    for seq in 0..3_001u64 {
        let f = a.frame(seq, 0, 256);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    assert!(r.frame_count() < 3_001);
    let clip = r.extract("alice", false, at(t0, 3_000 * 20)).unwrap();
    assert_eq!(*seqs(&clip, 0).last().unwrap(), 3_000);
}

#[test]
fn held_frames_counts_target_and_own_within_the_window_without_copying() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let b = Speaker::new("bob", 1);
    let me = Speaker::new("me", 1);
    for seq in 0..10u64 {
        let f = a.frame(seq, 0, 60);
        a.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
    }
    for seq in 0..4u64 {
        let f = b.frame(seq, 0, 60);
        b.push(&mut r, Origin::Received, &f, at(t0, seq * 20));
        let m = me.frame(seq, 0, 60);
        me.push(&mut r, Origin::Sent, &m, at(t0, seq * 20 + 10));
    }
    assert_eq!(r.held_frames("alice", at(t0, 500)), (10, 4));
    assert_eq!(r.held_frames("bob", at(t0, 500)), (4, 4));
    assert_eq!(r.held_frames("carol", at(t0, 500)), (0, 4));
    // Same window rule as `extract`: past 60 s after arrival nothing is counted.
    assert_eq!(r.held_frames("alice", at(t0, 61_000)), (0, 0));
    // Leaving unbinds the room: nothing is held for a report.
    r.leave_room();
    assert_eq!(r.held_frames("alice", at(t0, 500)), (0, 0));
}

#[test]
fn draft_remaining_counts_down_and_ends_at_expiry() {
    let t0 = Instant::now();
    let mut r = ring();
    let a = Speaker::new("alice", 1);
    let f = a.frame(0, 0, 60);
    a.push(&mut r, Origin::Received, &f, t0);
    assert_eq!(r.draft_remaining(t0), None, "no draft yet");
    r.begin_draft("alice", false, at(t0, 10)).unwrap();
    let created = at(t0, 10);
    assert_eq!(r.draft_remaining(created), Some(DRAFT_TTL_CEILING));
    assert_eq!(
        r.draft_remaining(created + Duration::from_secs(100)),
        Some(DRAFT_TTL_CEILING - Duration::from_secs(100))
    );
    assert_eq!(
        r.draft_remaining(created + DRAFT_TTL_CEILING),
        Some(Duration::ZERO)
    );
    assert_eq!(
        r.draft_remaining(created + DRAFT_TTL_CEILING + Duration::from_millis(1)),
        None
    );
}
