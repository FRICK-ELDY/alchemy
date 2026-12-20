use super::*;

const N: usize = 8;

fn cfg() -> JitterConfig {
    JitterConfig {
        frame_len: N,
        capacity_frames: 8,
        target_delay_frames: 2,
        max_conceal_consecutive: 2,
        conceal_window_frames: 10,
        conceal_window_max: 3,
        idle_reset_frames: 6,
    }
}

fn frame(v: f32) -> Vec<f32> {
    vec![v; N]
}

struct Fill(f32, u32);
impl ConcealSource for Fill {
    fn conceal(&mut self, out: &mut [f32]) -> bool {
        self.1 += 1;
        out.fill(self.0);
        true
    }
}

fn pop(b: &mut JitterBuffer) -> (PopOutcome, Vec<f32>) {
    let mut out = vec![9.0; N];
    let o = b.pop_into(&mut out, &mut NoConceal);
    (o, out)
}

#[test]
fn rejects_bad_config() {
    let mut c = cfg();
    c.frame_len = 0;
    assert_eq!(
        JitterBuffer::new(c).unwrap_err(),
        JitterConfigError::ZeroFrameLen
    );
    let mut c = cfg();
    c.capacity_frames = 1;
    assert_eq!(
        JitterBuffer::new(c).unwrap_err(),
        JitterConfigError::CapacityTooSmall
    );
    let mut c = cfg();
    c.target_delay_frames = 8;
    assert_eq!(
        JitterBuffer::new(c).unwrap_err(),
        JitterConfigError::TargetDelayTooLarge
    );
}

#[test]
fn reorders_and_plays_after_preroll() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    assert_eq!(b.push(10, 0, &frame(1.0)), PushOutcome::Accepted);
    assert_eq!(b.push(12, 2, &frame(3.0)), PushOutcome::Accepted);
    assert_eq!(b.push(11, 1, &frame(2.0)), PushOutcome::Accepted);
    assert_eq!(pop(&mut b).0, PopOutcome::Priming);
    assert_eq!(pop(&mut b).0, PopOutcome::Priming);
    for want in [1.0, 2.0, 3.0] {
        let (o, out) = pop(&mut b);
        assert_eq!(o, PopOutcome::Frame);
        assert_eq!(out, frame(want));
    }
}

#[test]
fn rejects_late_duplicate_and_wrong_len() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    assert_eq!(b.push(5, 0, &frame(1.0)), PushOutcome::Accepted);
    assert_eq!(b.push(5, 0, &frame(1.0)), PushOutcome::Duplicate);
    assert_eq!(b.push(5, 0, &[0.0; 3]), PushOutcome::WrongLen);
    pop(&mut b);
    pop(&mut b);
    assert_eq!(pop(&mut b).0, PopOutcome::Frame);
    assert_eq!(b.push(5, 0, &frame(1.0)), PushOutcome::Late);
}

#[test]
fn overflow_evicts_oldest_and_caps_delay() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    for t in 0..20u64 {
        b.push(t, t, &frame(t as f32));
    }
    assert!(b.buffered_frames() <= 8);
    assert!(b.stats().evicted > 0);
    pop(&mut b);
    pop(&mut b);
    let (o, out) = pop(&mut b);
    assert_eq!(o, PopOutcome::Frame);
    assert_eq!(out, frame(12.0)); // newest 8 frames kept: 12..=19
}

#[test]
fn dtx_gap_with_consecutive_seq_is_silence_not_plc() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(0, 0, &frame(1.0));
    // capture_tick jumps 0 -> 3, seq stays consecutive: DTX.
    b.push(3, 1, &frame(2.0));
    pop(&mut b);
    pop(&mut b);
    let mut c = Fill(0.7, 0);
    let mut out = vec![0.0; N];
    assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::Frame);
    for _ in 0..2 {
        assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::DtxSilence);
        assert_eq!(out, frame(0.0));
    }
    assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::Frame);
    assert_eq!(c.1, 0, "PLC must not run across DTX");
}

#[test]
fn seq_gap_invokes_conceal_hook() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(0, 0, &frame(1.0));
    b.push(2, 2, &frame(3.0)); // seq 1 lost
    pop(&mut b);
    pop(&mut b);
    let mut c = Fill(0.5, 0);
    let mut out = vec![0.0; N];
    assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::Frame);
    assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::Concealed);
    assert_eq!(out, frame(0.5));
    assert_eq!(c.1, 1);
    assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::Frame);
    assert_eq!(out, frame(3.0));
}

#[test]
fn no_hook_falls_back_to_fade_then_silence() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(0, 0, &frame(1.0));
    b.push(3, 3, &frame(4.0)); // seq 1, 2 lost
    pop(&mut b);
    pop(&mut b);
    assert_eq!(pop(&mut b).0, PopOutcome::Frame);
    let (o, out) = pop(&mut b);
    assert_eq!(o, PopOutcome::Faded);
    assert!(out[0] < 1.0 && out[0] > 0.0);
    assert_eq!(out[N - 1], 0.0, "fade ends at zero (no click)");
    assert!(out.windows(2).all(|w| w[0] >= w[1]));
    let (o, out) = pop(&mut b);
    assert_eq!(o, PopOutcome::Silence);
    assert_eq!(out, frame(0.0));
}

#[test]
fn conceal_is_bounded_consecutively() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(0, 0, &frame(1.0));
    b.push(6, 6, &frame(7.0)); // 5 lost frames
    pop(&mut b);
    pop(&mut b);
    let mut c = Fill(0.5, 0);
    let mut out = vec![0.0; N];
    assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::Frame);
    let outcomes: Vec<_> = (0..5).map(|_| b.pop_into(&mut out, &mut c)).collect();
    assert_eq!(
        outcomes,
        [
            PopOutcome::Concealed,
            PopOutcome::Concealed,
            PopOutcome::Faded,
            PopOutcome::Silence,
            PopOutcome::Silence
        ]
    );
    assert_eq!(c.1, 2);
}

#[test]
fn tail_underrun_is_bounded_and_goes_idle() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(0, 0, &frame(1.0));
    pop(&mut b);
    pop(&mut b);
    let mut c = Fill(0.5, 0);
    let mut out = vec![0.0; N];
    assert_eq!(b.pop_into(&mut out, &mut c), PopOutcome::Frame);
    for _ in 0..20 {
        b.pop_into(&mut out, &mut c);
    }
    assert_eq!(c.1, 2, "PLC capped for an unbounded silence");
    assert!(b.is_idle());
    // New talk-spurt re-primes with a fresh tick base.
    assert_eq!(b.push(500, 1, &frame(2.0)), PushOutcome::Accepted);
    assert_eq!(pop(&mut b).0, PopOutcome::Priming);
}

#[test]
fn conceal_rate_limit_per_window() {
    let mut cfg = cfg();
    cfg.max_conceal_consecutive = 100;
    cfg.conceal_window_max = 2;
    cfg.conceal_window_frames = 100;
    cfg.idle_reset_frames = 100;
    let mut b = JitterBuffer::new(cfg).unwrap();
    // Alternating real/lost frames: consecutive counter resets, window budget does not.
    let mut c = Fill(0.5, 0);
    let mut out = vec![0.0; N];
    let mut tick = 0;
    let mut seq = 0;
    for _ in 0..3 {
        b.push(tick, seq, &frame(1.0));
        tick += 2;
        seq += 2; // one lost frame in between
    }
    b.push(tick, seq, &frame(1.0));
    let mut concealed = 0;
    for _ in 0..12 {
        if b.pop_into(&mut out, &mut c) == PopOutcome::Concealed {
            concealed += 1;
        }
    }
    assert_eq!(concealed, 2);
}

#[test]
fn extreme_ticks_are_rejected_without_overflow() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    assert_eq!(b.push(u64::MAX, 0, &frame(1.0)), PushOutcome::OutOfRange);
    assert_eq!(
        b.push(MAX_TICK + 1, 0, &frame(1.0)),
        PushOutcome::OutOfRange
    );
    assert!(b.is_idle(), "rejected frame must not start a stream");
    // Largest legal tick works end to end (push, overflow eviction, pop, seq scan).
    assert_eq!(b.push(MAX_TICK - 3, 0, &frame(1.0)), PushOutcome::Accepted);
    assert_eq!(b.push(MAX_TICK, 3, &frame(2.0)), PushOutcome::Accepted);
    let mut out = vec![0.0; N];
    for _ in 0..8 {
        b.pop_into(&mut out, &mut NoConceal);
    }
    // Far jump from tick 0: eviction arithmetic stays in range.
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(0, 0, &frame(1.0));
    assert_eq!(b.push(MAX_TICK, 1, &frame(2.0)), PushOutcome::Accepted);
}

#[test]
fn stale_packets_after_idle_are_rejected() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(100, 0, &frame(1.0));
    let mut out = vec![0.0; N];
    for _ in 0..30 {
        b.pop_into(&mut out, &mut NoConceal);
    }
    assert!(b.is_idle());
    // A packet from the span we already played through (or earlier) must not replay.
    assert_eq!(b.push(100, 0, &frame(1.0)), PushOutcome::Late);
    assert_eq!(b.push(90, 0, &frame(1.0)), PushOutcome::Late);
    assert!(b.is_idle());
    assert_eq!(b.push(200, 1, &frame(2.0)), PushOutcome::Accepted);
    // clear() forgets the floor (peer left / re-keyed).
    b.clear();
    assert_eq!(b.push(100, 0, &frame(1.0)), PushOutcome::Accepted);
}

#[test]
fn non_finite_pcm_is_zeroed_on_push() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    let mut pcm = frame(0.5);
    pcm[0] = f32::NAN;
    pcm[1] = f32::INFINITY;
    b.push(0, 0, &pcm);
    pop(&mut b);
    pop(&mut b);
    let (o, out) = pop(&mut b);
    assert_eq!(o, PopOutcome::Frame);
    assert_eq!(&out[..3], &[0.0, 0.0, 0.5]);
}

#[test]
fn fade_ends_exactly_at_zero_for_non_power_of_two_len() {
    let mut c = cfg();
    c.frame_len = 960;
    let mut b = JitterBuffer::new(c).unwrap();
    let pcm = vec![1.0; 960];
    b.push(0, 0, &pcm);
    b.push(2, 2, &pcm);
    let mut out = vec![0.0; 960];
    for _ in 0..3 {
        b.pop_into(&mut out, &mut NoConceal);
    }
    assert_eq!(b.pop_into(&mut out, &mut NoConceal), PopOutcome::Faded);
    assert_eq!(out[959], 0.0);
    assert!(out.iter().all(|s| (0.0..=1.0).contains(s)));
}

#[test]
fn conceal_windows_have_uniform_length_and_reset_on_clear() {
    let mut c = cfg();
    c.max_conceal_consecutive = 100;
    c.conceal_window_frames = 4;
    c.conceal_window_max = 1;
    c.idle_reset_frames = 100;
    let mut b = JitterBuffer::new(c).unwrap();
    let mut hook = Fill(0.5, 0);
    let mut out = vec![0.0; N];
    // Real frames only at even ticks (seq = tick, so odd ticks are losses).
    let mut concealed = 0;
    let pops = 2 + 24u64; // pre-roll + 24 playing pops = 6 full windows
    for step in 0..pops {
        if step % 2 == 0 {
            b.push(step, step, &frame(1.0));
        }
        if b.pop_into(&mut out, &mut hook) == PopOutcome::Concealed {
            concealed += 1;
        }
    }
    assert_eq!(concealed, 6, "exactly one conceal per 4-pop window");
    b.clear();
    assert_eq!(b.stats().concealed, 6);
    assert!(b.is_idle());
}

#[test]
fn fade_out_always_precedes_idle_even_with_tiny_idle_reset() {
    let mut c = cfg();
    c.idle_reset_frames = 1;
    c.max_conceal_consecutive = 2;
    let mut b = JitterBuffer::new(c).unwrap();
    b.push(0, 0, &frame(1.0));
    pop(&mut b);
    pop(&mut b);
    let mut hook = Fill(0.5, 0);
    let mut out = vec![0.0; N];
    assert_eq!(b.pop_into(&mut out, &mut hook), PopOutcome::Frame);
    let outcomes: Vec<_> = (0..4).map(|_| b.pop_into(&mut out, &mut hook)).collect();
    assert_eq!(
        outcomes,
        [
            PopOutcome::Concealed,
            PopOutcome::Concealed,
            PopOutcome::Faded,
            PopOutcome::Silence
        ]
    );
    assert!(b.is_idle());
}

#[test]
fn no_conceal_before_first_real_frame() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    // First frame lands far ahead; the earlier ticks were never heard.
    b.push(0, 0, &frame(1.0));
    b.push(7, 1, &frame(2.0)); // consecutive seq: DTX gap
    b.push(20, 2, &frame(3.0)); // evicts tick 0..=12
    let mut hook = Fill(0.5, 0);
    let mut out = vec![0.0; N];
    // 2 pre-roll pops + ticks 13..=19 (7 missing) precede the first real frame (tick 20).
    for _ in 0..9 {
        assert_ne!(b.pop_into(&mut out, &mut hook), PopOutcome::Concealed);
    }
    assert_eq!(hook.1, 0, "PLC must not run before a real frame was played");
    assert_eq!(b.pop_into(&mut out, &mut hook), PopOutcome::Frame);
}

#[test]
fn flush_keeps_floor_but_clear_forgets_stream() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(10, 0, &frame(1.0));
    b.push(12, 2, &frame(3.0));
    b.flush(); // mute / block of a continuing stream
    assert!(b.is_idle());
    assert_eq!(b.buffered_frames(), 0);
    assert_eq!(b.push(10, 0, &frame(1.0)), PushOutcome::Late);
    assert_eq!(b.push(12, 2, &frame(3.0)), PushOutcome::Late);
    assert_eq!(b.push(13, 3, &frame(4.0)), PushOutcome::Accepted);
    b.clear(); // stream replaced / peer left
    assert_eq!(b.push(10, 0, &frame(1.0)), PushOutcome::Accepted);
}

#[test]
fn flush_after_clear_does_not_resurrect_previous_stream_floor() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(1_000_000, 0, &frame(1.0));
    let mut out = vec![0.0; N];
    for _ in 0..5 {
        b.pop_into(&mut out, &mut NoConceal);
    }
    b.clear(); // re-keyed: new session may restart ticks low
    b.flush(); // user mutes before the new stream's first packet
    assert_eq!(b.push(5, 0, &frame(1.0)), PushOutcome::Accepted);
}

#[test]
fn rejects_oversized_buffers() {
    let mut c = cfg();
    c.frame_len = usize::MAX;
    assert_eq!(
        JitterBuffer::new(c).unwrap_err(),
        JitterConfigError::TooLarge
    );
    let mut c = cfg();
    c.frame_len = MAX_BUFFER_SAMPLES;
    assert_eq!(
        JitterBuffer::new(c).unwrap_err(),
        JitterConfigError::TooLarge
    );
}

#[test]
fn clear_returns_to_idle() {
    let mut b = JitterBuffer::new(cfg()).unwrap();
    b.push(0, 0, &frame(1.0));
    b.clear();
    assert!(b.is_idle());
    assert_eq!(b.buffered_frames(), 0);
    assert_eq!(pop(&mut b).0, PopOutcome::Silence);
}
