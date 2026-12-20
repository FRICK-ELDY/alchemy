use std::sync::Arc;
use std::time::{Duration, Instant};

use alchemy_audio_io::FRAME_SAMPLES;
use alchemy_protocol::audio_key;

use crate::audio_env::VoiceEnv;
use crate::test_support::{opus_packets, MockEnv, Remote, EPOCH, LOCAL_SUB, ROOM, WIRE_CAP};
use crate::voice_control::SilenceReason;

use super::*;

const STEP: Duration = Duration::from_millis(20);

struct Rig {
    env: Arc<MockEnv>,
    rx: RxPipeline,
    t0: Instant,
    pkts: Vec<Vec<u8>>,
    out_l: Vec<f32>,
    out_r: Vec<f32>,
    slot: RingSlot,
}

impl Rig {
    fn new() -> Self {
        Self::with(RxConfig::default(), MockEnv::new())
    }

    fn with(cfg: RxConfig, env: Arc<MockEnv>) -> Self {
        Self {
            env,
            rx: RxPipeline::new(cfg),
            t0: Instant::now(),
            pkts: opus_packets(24),
            out_l: vec![0.0; FRAME_SAMPLES],
            out_r: vec![0.0; FRAME_SAMPLES],
            slot: RingSlot::new(),
        }
    }

    fn at(&self, k: u32) -> Instant {
        self.t0 + STEP * k
    }

    fn ingest(&mut self, sub: &str, envelope: &[u8], k: u32) -> RxVerdict {
        let key = self.env.key_expr(sub);
        let at = self.at(k);
        let v = self
            .rx
            .ingest(&*self.env, &key, envelope, at, &mut self.slot);
        self.slot.push(&*self.env);
        v
    }

    fn peer(&self, sub: &str, seed: u8) -> Remote {
        let r = Remote::new(sub, seed);
        self.env.add_peer(&r);
        r
    }

    fn play(&mut self, r: &Remote, seqs: std::ops::Range<u64>) {
        for seq in seqs {
            let env = r.envelope(seq, &self.pkts[seq as usize]);
            let v = self.ingest(&r.sub, &env, seq as u32);
            assert_eq!(v, RxVerdict::Played, "seq {seq}");
        }
    }

    /// Mix `n` frames and return the largest absolute sample seen.
    fn mix_peak(&mut self, n: usize) -> f32 {
        let mut peak = 0.0f32;
        for _ in 0..n {
            self.rx
                .mix_frame(&*self.env, 1.0, &mut self.out_l, &mut self.out_r);
            for v in self.out_l.iter().chain(self.out_r.iter()) {
                peak = peak.max(v.abs());
            }
        }
        peak
    }

    fn dropped(&mut self, reason: DropReason) -> u64 {
        let s = self.rx.stats;
        s.dropped(reason)
    }
}

#[test]
fn drop_reason_count_matches_the_enum() {
    assert_eq!(DropReason::TooLarge.index() + 1, DropReason::COUNT);
}

#[test]
fn verified_frames_are_played_and_recorded() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..6);
    assert_eq!(rig.rx.stream_count(), 1);
    assert_eq!(rig.env.ring_frames(), 6, "played audio is report evidence");
    assert!(rig.mix_peak(6) > 0.01, "playback must carry audio");
}

#[test]
fn checkpoint_extends_a_verified_stream_only() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    let frames: Vec<_> = (0..3u64)
        .map(|s| alice.frame(s, &rig.pkts[s as usize]))
        .collect();
    // No frame verified yet → no stream.
    let ckpt = alice.seal_checkpoint(&frames);
    assert_eq!(
        rig.ingest("alice", &ckpt, 0),
        RxVerdict::Dropped(DropReason::NoStream)
    );
    rig.play(&alice, 0..3);
    assert_eq!(rig.ingest("alice", &ckpt, 3), RxVerdict::Checkpoint);
    assert_eq!(rig.rx.stats.checkpoints, 1);
}

#[test]
fn fast_discard_runs_before_aead_and_creates_no_state() {
    let mut rig = Rig::new();
    let _alice = rig.peer("alice", 1);
    rig.env.control().silence("alice", SilenceReason::Muted);
    // Not even a valid envelope: Fast Discard must not reach AEAD.
    let v = rig.ingest("alice", &[0xde, 0xad, 0xbe, 0xef], 0);
    assert_eq!(v, RxVerdict::Dropped(DropReason::Silenced));
    assert_eq!(rig.dropped(DropReason::Aead), 0);
    assert_eq!(rig.rx.stream_count(), 0);
    assert_eq!(rig.env.ring_frames(), 0);
}

#[test]
fn unknown_peer_is_dropped_before_any_crypto() {
    let mut rig = Rig::new();
    let v = rig.ingest("stranger", &[1, 2, 3], 0);
    assert_eq!(v, RxVerdict::Dropped(DropReason::UnknownPeer));
    assert_eq!(rig.dropped(DropReason::Aead), 0);
}

#[test]
fn key_segment_and_own_echo_are_filtered() {
    let mut rig = Rig::new();
    let own = audio_key(ROOM, WIRE_CAP, LOCAL_SUB);
    let at = rig.at(0);
    let v = rig.rx.ingest(&*rig.env, &own, &[0], at, &mut rig.slot);
    assert_eq!(v, RxVerdict::Dropped(DropReason::OwnEcho));
    let v = rig.rx.ingest(
        &*rig.env,
        "alchemy/dev/room/x/y/audio/z",
        &[0],
        at,
        &mut rig.slot,
    );
    assert_eq!(v, RxVerdict::Dropped(DropReason::BadKey));
}

#[test]
fn frame_signed_by_someone_else_is_rejected() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    let mallory = rig.peer("mallory", 2);
    let _bob = rig.peer("bob", 3);
    let pkt = rig.pkts[0].clone();

    // Mallory signs as alice and publishes on alice's key.
    let f = mallory.frame_signed_as(&mallory.signer, "alice", 0, &pkt);
    let env = alice.seal_frame(&f);
    assert_eq!(
        rig.ingest("alice", &env, 0),
        RxVerdict::Dropped(DropReason::BadSig)
    );
    // Alice's valid frame replayed under bob's key expression: bound to bob's Presence key.
    let env = alice.envelope(0, &pkt);
    assert_eq!(
        rig.ingest("bob", &env, 0),
        RxVerdict::Dropped(DropReason::BadSig)
    );
    assert_eq!(rig.rx.stream_count(), 0, "no state for unverified frames");
    assert_eq!(rig.env.ring_frames(), 0);
}

#[test]
fn muted_peer_cannot_bypass_through_another_key_expression() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    let mallory = rig.peer("mallory", 2);
    rig.env.control().silence("alice", SilenceReason::Muted);
    let pkt = rig.pkts[0].clone();

    // (a) On alice's own key: Fast Discard.
    let env = alice.envelope(0, &pkt);
    assert_eq!(
        rig.ingest("alice", &env, 0),
        RxVerdict::Dropped(DropReason::Silenced)
    );
    // (b) Alice's signed frame smuggled in on mallory's key: verified against mallory's key.
    assert_eq!(
        rig.ingest("mallory", &env, 0),
        RxVerdict::Dropped(DropReason::BadSig)
    );
    // (c) Mallory signing "as alice" on mallory's key: signature context is alice's sub.
    let f = mallory.frame_signed_as(&mallory.signer, "alice", 0, &pkt);
    let env = mallory.seal_frame(&f);
    assert_eq!(
        rig.ingest("mallory", &env, 0),
        RxVerdict::Dropped(DropReason::BadSig)
    );
    assert_eq!(rig.rx.stream_count(), 0);
    assert!(rig.mix_peak(4) == 0.0);
}

#[test]
fn quick_mute_unmute_never_revives_queued_audio() {
    // Control run: without a mute the queued audio plays.
    let mut control = Rig::new();
    let alice = control.peer("alice", 1);
    control.play(&alice, 0..6);
    assert!(control.mix_peak(6) > 0.01, "control must be audible");

    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..6);
    rig.env.control().silence("alice", SilenceReason::Muted);
    rig.env.control().restore("alice", SilenceReason::Muted);
    assert_eq!(
        rig.mix_peak(6),
        0.0,
        "audio queued before the mute must not come back after unmute"
    );
    // New audio after the unmute flows again.
    let env = alice.envelope(6, &rig.pkts[6]);
    assert_eq!(rig.ingest("alice", &env, 6), RxVerdict::Played);
}

#[test]
fn a_delayed_pre_mute_frame_is_not_admitted_after_unmute() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..1);
    // Frame 1 is delayed in the network; frame 2 overtakes it and is played.
    let e2 = alice.envelope(2, &rig.pkts[2]);
    assert_eq!(rig.ingest("alice", &e2, 2), RxVerdict::Played);
    rig.env.control().silence("alice", SilenceReason::Muted);
    rig.env.control().restore("alice", SilenceReason::Muted);
    let late = alice.envelope(1, &rig.pkts[1]);
    assert_eq!(
        rig.ingest("alice", &late, 3),
        RxVerdict::Dropped(DropReason::Replay),
        "the flush closes the replay window behind the high-water mark"
    );
    let fresh = alice.envelope(3, &rig.pkts[3]);
    assert_eq!(rig.ingest("alice", &fresh, 4), RxVerdict::Played);
}

#[test]
fn a_flush_asks_the_voice_thread_to_retract_mixed_playback_once() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..3);
    assert!(!rig.rx.take_playback_flush(), "nothing invalidated yet");
    rig.env.control().silence("alice", SilenceReason::Muted);
    rig.mix_peak(1);
    assert!(rig.rx.take_playback_flush());
    assert!(!rig.rx.take_playback_flush(), "reported once");
}

#[test]
fn a_retired_stream_cannot_be_revived_by_a_replayed_frame() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..3);
    rig.env.remove_peer("alice");
    rig.rx.gc(&*rig.env, rig.at(4));
    assert_eq!(rig.rx.stream_count(), 0);
    rig.env.add_peer(&alice);
    let old = alice.envelope(1, &rig.pkts[1]);
    assert_eq!(
        rig.ingest("alice", &old, 5),
        RxVerdict::Dropped(DropReason::Replay)
    );
    assert_eq!(rig.rx.stream_count(), 0, "no decoder / slot for a replay");
}

#[test]
fn a_mute_or_leave_after_the_gate_keeps_the_frame_out_of_the_ring() {
    for leave in [false, true] {
        let mut rig = Rig::new();
        let alice = rig.peer("alice", 1);
        let env = alice.envelope(0, &rig.pkts[0]);
        let key = rig.env.key_expr("alice");
        let mut slot = RingSlot::new();
        let at = rig.at(0);
        let v = rig.rx.ingest(&*rig.env, &key, &env, at, &mut slot);
        assert_eq!(v, RxVerdict::Played);
        // Between the gate and the ring write the user mutes / leaves.
        if leave {
            rig.env.control().end_lifecycle();
        } else {
            rig.env.control().silence("alice", SilenceReason::Muted);
        }
        slot.push(&*rig.env);
        assert_eq!(rig.env.ring_frames(), 0, "leave={leave}");
    }
}

#[test]
fn a_quick_mute_unmute_after_the_gate_keeps_the_frame_out_of_the_ring() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    let env = alice.envelope(0, &rig.pkts[0]);
    let key = rig.env.key_expr("alice");
    let mut slot = RingSlot::new();
    let at = rig.at(0);
    let v = rig.rx.ingest(&*rig.env, &key, &env, at, &mut slot);
    assert_eq!(v, RxVerdict::Played);
    rig.env.control().silence("alice", SilenceReason::Muted);
    rig.env.control().restore("alice", SilenceReason::Muted);
    slot.push(&*rig.env);
    assert_eq!(
        rig.env.ring_frames(),
        0,
        "pre-mute audio must not be recorded after the unmute"
    );
}

#[test]
fn silencing_buffered_audio_removes_it_from_the_final_mix() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..6);
    rig.env.control().silence("alice", SilenceReason::Blocked);
    assert_eq!(rig.mix_peak(6), 0.0);
}

/// Peak of the final mix of one speaker `bob` standing `distance_m` away (`None` = unknown),
/// after `tweak` adjusted the viewer / friend state.
fn shielded_peak(distance_m: Option<f32>, tweak: impl FnOnce(&MockEnv)) -> f32 {
    let mut rig = Rig::new();
    let bob = rig.peer("bob", 2);
    match distance_m {
        Some(d) => rig.env.set_distance("bob", d),
        None => rig.env.set_unknown_distance("bob"),
    }
    tweak(&rig.env);
    rig.play(&bob, 0..12);
    rig.mix_peak(12)
}

fn make_friend(env: &MockEnv, sub: &str) {
    let c = &env.voice.control;
    let tok = c.friends.begin_fetch();
    assert!(c
        .friends
        .commit(tok, &[sub.to_owned()], &[sub.to_owned()], Instant::now()));
}

#[test]
fn a_non_friend_inside_personal_space_is_attenuated_in_the_final_mix() {
    let reference = shielded_peak(Some(1.0), |_| {});
    assert!(reference > 0.01, "conversation distance is audible");
    let near = shielded_peak(Some(0.3), |_| {});
    assert!(
        near < reference * 0.6,
        "near non-friend must be quieter: {near} vs {reference}"
    );
    let touching = shielded_peak(Some(0.0), |_| {});
    assert!(
        touching < 0.01,
        "inside the body the voice is gone: {touching}"
    );
}

#[test]
fn conversation_distance_and_friends_are_not_attenuated() {
    let reference = shielded_peak(Some(2.0), |_| {});
    let at_0_6 = shielded_peak(Some(0.6), |_| {});
    let at_1_0 = shielded_peak(Some(1.0), |_| {});
    assert!((at_0_6 - reference).abs() < reference * 0.02, "0.6 m edge");
    assert!((at_1_0 - reference).abs() < reference * 0.02, "1.0 m");
    let friend = shielded_peak(Some(0.0), |e| make_friend(e, "bob"));
    assert!(
        (friend - reference).abs() < reference * 0.02,
        "friends are never attenuated: {friend} vs {reference}"
    );
}

#[test]
fn an_unknown_position_is_silent_for_non_friends_and_audible_for_friends() {
    // A host that withholds positions must not switch the shield off.
    let unknown = shielded_peak(None, |_| {});
    assert!(unknown < 0.01, "non-friend, unknown position: {unknown}");
    let reference = shielded_peak(Some(2.0), |_| {});
    let friend = shielded_peak(None, |e| make_friend(e, "bob"));
    assert!(
        (friend - reference).abs() < reference * 0.02,
        "friend: {friend} vs {reference}"
    );
}

#[test]
fn an_expired_friend_answer_attenuates_again_while_the_peer_is_close() {
    // Friend answer older than MAX_AGE (committed in the past): fail-closed.
    let stale = shielded_peak(Some(0.0), |e| {
        let c = &e.voice.control;
        let tok = c.friends.begin_fetch();
        let long_ago = Instant::now()
            .checked_sub(crate::friend_cache::MAX_AGE + Duration::from_secs(1))
            .expect("monotonic clock has enough history");
        assert!(c
            .friends
            .commit(tok, &["bob".to_owned()], &["bob".to_owned()], long_ago));
    });
    assert!(stale < 0.01, "stale friend answer must not exempt: {stale}");
}

#[test]
fn a_minor_keeps_the_shield_even_after_an_opt_out_request() {
    let minor = shielded_peak(Some(0.0), |e| {
        e.voice.control.set_shield_enabled(false);
    });
    assert!(minor < 0.01, "minor lock: {minor}");
    let adult = shielded_peak(Some(0.0), |e| {
        e.voice
            .control
            .set_viewer_tier(crate::voice_control::AgeTier::Adult);
        e.voice.control.set_shield_enabled(false);
    });
    assert!(adult > 0.01, "an adult may opt out: {adult}");
}

#[test]
fn output_volume_scales_the_final_mix() {
    fn peak_at(pct: u8) -> f32 {
        let mut rig = Rig::new();
        let bob = rig.peer("bob", 2);
        rig.play(&bob, 0..12);
        rig.env.control().set_output_volume_pct(pct);
        let master = rig.env.control().master_volume();
        let mut peak = 0.0f32;
        for _ in 0..12 {
            rig.rx
                .mix_frame(&*rig.env, master, &mut rig.out_l, &mut rig.out_r);
            for v in rig.out_l.iter().chain(rig.out_r.iter()) {
                peak = peak.max(v.abs());
            }
        }
        peak
    }
    let full = peak_at(100);
    let half = peak_at(50);
    assert!(full > 0.01, "full {full}");
    assert!(
        half < full * 0.75,
        "half {half} must be well below full {full}"
    );
    assert_eq!(peak_at(0), 0.0, "volume 0 is silence");
}

#[test]
fn peer_volume_scales_the_final_mix() {
    fn peak_at(pct: u8) -> f32 {
        let mut rig = Rig::new();
        let bob = rig.peer("bob", 2);
        rig.play(&bob, 0..12);
        rig.env.control().set_peer_volume_pct("bob", pct);
        let master = rig.env.control().master_volume();
        let mut peak = 0.0f32;
        for _ in 0..12 {
            rig.rx
                .mix_frame(&*rig.env, master, &mut rig.out_l, &mut rig.out_r);
            for v in rig.out_l.iter().chain(rig.out_r.iter()) {
                peak = peak.max(v.abs());
            }
        }
        peak
    }
    let full = peak_at(100);
    let half = peak_at(50);
    assert!(full > 0.01, "full {full}");
    assert!(
        half < full * 0.75,
        "half {half} must be well below full {full}"
    );
    assert_eq!(peak_at(0), 0.0, "peer volume 0 is silence");
}

#[test]
fn replayed_and_tombstoned_frames_are_rejected() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..4);
    let dup = alice.envelope(2, &rig.pkts[2]);
    assert_eq!(
        rig.ingest("alice", &dup, 5),
        RxVerdict::Dropped(DropReason::Replay)
    );

    // Peer leaves Presence → stream released; a delayed signed duplicate stays rejected.
    rig.env.remove_peer("alice");
    rig.rx.gc(&*rig.env, rig.at(6));
    assert_eq!(rig.rx.stream_count(), 0);
    rig.env.add_peer(&alice);
    assert_eq!(
        rig.ingest("alice", &dup, 7),
        RxVerdict::Dropped(DropReason::Replay)
    );
    let fresh = alice.envelope(10, &rig.pkts[10]);
    assert_eq!(rig.ingest("alice", &fresh, 8), RxVerdict::Played);
}

#[test]
fn per_peer_budget_rejects_before_crypto() {
    let cfg = RxConfig {
        peer_frames_per_sec: 10,
        ..RxConfig::default()
    };
    let mut rig = Rig::with(cfg, MockEnv::new());
    let alice = rig.peer("alice", 1);
    let mut over = 0;
    for seq in 0..20u64 {
        let env = alice.envelope(seq, &rig.pkts[seq as usize]);
        // Same instant: no tokens are refilled between frames.
        if rig.ingest("alice", &env, 0) == RxVerdict::Dropped(DropReason::BudgetPeer) {
            over += 1;
        }
    }
    assert!(over >= 15, "burst must be capped, rejected {over}");
    assert_eq!(rig.dropped(DropReason::Aead), 0);
}

#[test]
fn room_budget_bounds_work_across_peers() {
    let cfg = RxConfig {
        room_frames_per_sec: 8,
        ..RxConfig::default()
    };
    let mut rig = Rig::with(cfg, MockEnv::new());
    let _alice = rig.peer("alice", 1);
    for _ in 0..10 {
        rig.ingest("alice", &[9, 9, 9], 0);
    }
    assert_eq!(
        rig.dropped(DropReason::Aead),
        2,
        "burst capacity = 2 frames"
    );
    assert_eq!(rig.dropped(DropReason::BudgetRoom), 8);
}

#[test]
fn peer_count_is_capped() {
    let cfg = RxConfig {
        peer_frames_per_sec: 1_000,
        room_frames_per_sec: 100_000,
        stranger_frames_per_sec: 100_000,
        ..RxConfig::default()
    };
    let mut rig = Rig::with(cfg, MockEnv::new());
    let pkt = rig.pkts[0].clone();
    let mut last = RxVerdict::Played;
    for i in 0..=MAX_PEERS {
        let r = rig.peer(&format!("p{i}"), (i + 1) as u8);
        last = rig.ingest(&r.sub, &r.envelope(0, &pkt), 0);
        if i < MAX_PEERS {
            assert_eq!(last, RxVerdict::Played, "peer {i}");
        }
    }
    assert_eq!(last, RxVerdict::Dropped(DropReason::PeerCap));
    assert_eq!(rig.rx.stream_count(), MAX_PEERS);
}

#[test]
fn generation_change_drops_every_stream() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..3);
    assert_eq!(rig.rx.stream_count(), 1);

    rig.env.bump_generation();
    rig.rx.refresh(&*rig.env);
    assert_eq!(rig.rx.stream_count(), 0, "no audio crosses a generation");
    assert_eq!(rig.mix_peak(3), 0.0);

    // The old lineage stays rejected, new audio plays under the new generation.
    let old = alice.envelope(1, &rig.pkts[1]);
    assert_eq!(
        rig.ingest("alice", &old, 4),
        RxVerdict::Dropped(DropReason::Replay)
    );
    let new = alice.envelope(8, &rig.pkts[8]);
    assert_eq!(rig.ingest("alice", &new, 5), RxVerdict::Played);
}

#[test]
fn unarmed_voice_drops_everything() {
    let mut rig = Rig::new();
    let alice = rig.peer("alice", 1);
    rig.play(&alice, 0..2);
    rig.env.set_armed(false);
    let env = alice.envelope(5, &rig.pkts[5]);
    assert_eq!(
        rig.ingest("alice", &env, 5),
        RxVerdict::Dropped(DropReason::NotArmed)
    );
    assert_eq!(rig.rx.stream_count(), 0);
    let _ = EPOCH;
}
