//! Per-peer ordered jitter buffer over decoded PCM frames, with a codec-agnostic
//! concealment hook.
//!
//! The buffer is indexed by the signed, stream-local `capture_tick` (20 ms units, advances
//! during DTX) and uses `seq` to tell DTX silence from real loss (x0149):
//! - missing tick, but the next buffered frame has `seq == last_played_seq + 1`
//!   → DTX silence (no concealment);
//! - missing tick with a `seq` gap (or nothing buffered after it) → loss → bounded concealment.
//!
//! # Guarantees
//! - Fixed capacity (= hard upper bound on playout delay); all storage is allocated in
//!   [`JitterBuffer::new`]. `push` / `pop_into` never allocate, lock, or block.
//! - Late and duplicate frames are rejected; frames beyond the window evict the oldest.
//! - Concealment is bounded in both count (`max_conceal_consecutive`) and rate
//!   (`conceal_window_max` per `conceal_window_frames`). When the hook is absent, refuses,
//!   or the budget is exhausted, a single click-free fade-out is played, then silence.
//! - Long underruns return the buffer to idle so the next talk-spurt re-primes.
//!
//! # Non-guarantees
//! - Decoding / authentication (callers push already verified, decoded PCM).
//! - Adaptive delay: the target delay is fixed per buffer.
//! - Detecting the end of a talk-spurt: with no later frame buffered, a missing frame is
//!   indistinguishable from a stall, so at most `max_conceal_consecutive` frames are
//!   concealed before fading out.

/// Largest accepted `capture_tick`. Ticks above this are rejected so that every cursor /
/// window computation in the buffer is overflow-free (≈ 2^63 × 20 ms is far beyond any session).
pub const MAX_TICK: u64 = u64::MAX / 2;

/// Upper bound for `frame_len * capacity_frames` (≈ 16 MiB of `f32`) per peer buffer.
pub const MAX_BUFFER_SAMPLES: usize = 1 << 22;

/// Codec-independent "fill the next frame by interpolation" request (e.g. Opus PLC).
pub trait ConcealSource {
    /// Fill `out` with a concealed frame. Return `false` when unable (buffer is then ignored).
    fn conceal(&mut self, out: &mut [f32]) -> bool;
}

/// A [`ConcealSource`] that always declines (fade-to-silence fallback only).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoConceal;

impl ConcealSource for NoConceal {
    #[inline]
    fn conceal(&mut self, _out: &mut [f32]) -> bool {
        false
    }
}

/// Jitter buffer parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JitterConfig {
    /// Samples per (mono) frame; `960` = 20 ms @ 48 kHz.
    pub frame_len: usize,
    /// Ring size in frames = maximum buffered delay (`>= 2`).
    pub capacity_frames: usize,
    /// Frames of pre-roll before playout starts (`< capacity_frames`).
    pub target_delay_frames: usize,
    /// Maximum consecutive concealed frames.
    pub max_conceal_consecutive: u32,
    /// Rate-limit window length in frames.
    pub conceal_window_frames: u32,
    /// Maximum concealed frames per window.
    pub conceal_window_max: u32,
    /// Consecutive empty pops after which the buffer goes idle (re-primes on next push).
    /// Raised internally to `max_conceal_consecutive + 2` so the one-shot fade-out always
    /// precedes going idle.
    pub idle_reset_frames: u32,
}

impl Default for JitterConfig {
    fn default() -> Self {
        Self {
            frame_len: 960,
            capacity_frames: 16,
            target_delay_frames: 3,
            max_conceal_consecutive: 3,
            conceal_window_frames: 50,
            conceal_window_max: 10,
            idle_reset_frames: 50,
        }
    }
}

/// Invalid [`JitterConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitterConfigError {
    ZeroFrameLen,
    CapacityTooSmall,
    TargetDelayTooLarge,
    ZeroWindow,
    /// `frame_len * capacity_frames` exceeds [`MAX_BUFFER_SAMPLES`].
    TooLarge,
}

impl std::fmt::Display for JitterConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::TooLarge => "frame_len * capacity_frames is too large",
            Self::ZeroFrameLen => "frame_len must be > 0",
            Self::CapacityTooSmall => "capacity_frames must be >= 2",
            Self::TargetDelayTooLarge => "target_delay_frames must be < capacity_frames",
            Self::ZeroWindow => "conceal_window_frames and idle_reset_frames must be > 0",
        };
        f.write_str(s)
    }
}

impl std::error::Error for JitterConfigError {}

/// Result of [`JitterBuffer::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    Accepted,
    /// A frame for this tick is already buffered.
    Duplicate,
    /// The tick has already been played out (or is behind the window).
    Late,
    /// `pcm.len() != frame_len`.
    WrongLen,
    /// `tick > MAX_TICK` (malformed / hostile stream).
    OutOfRange,
}

/// Result of [`JitterBuffer::pop_into`]; `out` is always fully written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopOutcome {
    /// Pre-roll in progress (silence).
    Priming,
    /// A real frame.
    Frame,
    /// Legitimate DTX gap (consecutive `seq`): silence, no concealment.
    DtxSilence,
    /// Frame produced by the [`ConcealSource`].
    Concealed,
    /// One-shot fade-out of the previous frame (concealment unavailable / exhausted).
    Faded,
    /// Silence (idle, or after a fade-out).
    Silence,
}

/// Counters for diagnostics and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JitterStats {
    pub accepted: u64,
    pub late: u64,
    pub duplicate: u64,
    pub evicted: u64,
    pub concealed: u64,
    pub faded: u64,
    pub dtx_silence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Priming { remaining: usize },
    Playing,
}

/// Fixed-capacity ordered jitter buffer for one peer stream.
#[derive(Debug)]
pub struct JitterBuffer {
    cfg: JitterConfig,
    // SoA slots; slot = tick % capacity.
    samples: Vec<f32>,
    ticks: Vec<u64>,
    seqs: Vec<u64>,
    occupied: Vec<bool>,
    buffered: usize,
    newest_tick: u64,
    next_tick: u64,
    /// Lowest acceptable tick; survives idle so stale packets of an already-played span
    /// are never replayed (reset only by [`JitterBuffer::clear`]).
    floor_tick: u64,
    phase: Phase,
    last_seq: Option<u64>,
    last_out: Vec<f32>,
    last_out_valid: bool,
    faded: bool,
    conceal_consecutive: u32,
    window_pos: u32,
    window_used: u32,
    empty_run: u32,
    /// Effective idle threshold (see [`JitterConfig::idle_reset_frames`]).
    idle_after: u32,
    stats: JitterStats,
}

impl JitterBuffer {
    pub fn new(cfg: JitterConfig) -> Result<Self, JitterConfigError> {
        if cfg.frame_len == 0 {
            return Err(JitterConfigError::ZeroFrameLen);
        }
        if cfg.capacity_frames < 2 {
            return Err(JitterConfigError::CapacityTooSmall);
        }
        if cfg.target_delay_frames >= cfg.capacity_frames {
            return Err(JitterConfigError::TargetDelayTooLarge);
        }
        if cfg.conceal_window_frames == 0 || cfg.idle_reset_frames == 0 {
            return Err(JitterConfigError::ZeroWindow);
        }
        let total = match cfg.frame_len.checked_mul(cfg.capacity_frames) {
            Some(t) if t <= MAX_BUFFER_SAMPLES => t,
            _ => return Err(JitterConfigError::TooLarge),
        };
        Ok(Self {
            cfg,
            samples: vec![0.0; total],
            ticks: vec![0; cfg.capacity_frames],
            seqs: vec![0; cfg.capacity_frames],
            occupied: vec![false; cfg.capacity_frames],
            buffered: 0,
            newest_tick: 0,
            next_tick: 0,
            floor_tick: 0,
            phase: Phase::Idle,
            last_seq: None,
            last_out: vec![0.0; cfg.frame_len],
            last_out_valid: false,
            faded: false,
            conceal_consecutive: 0,
            window_pos: 0,
            window_used: 0,
            empty_run: 0,
            idle_after: cfg
                .idle_reset_frames
                .max(cfg.max_conceal_consecutive.saturating_add(2)),
            stats: JitterStats::default(),
        })
    }

    pub fn config(&self) -> &JitterConfig {
        &self.cfg
    }

    pub fn stats(&self) -> JitterStats {
        self.stats
    }

    /// Frames currently buffered.
    pub fn buffered_frames(&self) -> usize {
        self.buffered
    }

    /// Tick the next [`JitterBuffer::pop_into`] plays out. Meaningful while a stream is active
    /// (not [`JitterBuffer::is_idle`]); a frame pushed for an earlier tick is rejected as late.
    pub fn next_playout_tick(&self) -> u64 {
        self.next_tick
    }

    /// Lowest tick [`JitterBuffer::push`] still accepts (raised by [`JitterBuffer::flush`] and by
    /// an idle reset). Valid whether or not a stream is active.
    pub fn floor_tick(&self) -> u64 {
        self.floor_tick
    }

    /// `true` when no stream is active (next push re-primes).
    pub fn is_idle(&self) -> bool {
        self.phase == Phase::Idle
    }

    /// Drop all audio and **forget the stream** (peer left, session re-keyed / replaced).
    ///
    /// The stale-tick floor is reset too, so a new stream may start at any tick. For mute /
    /// block of a stream that continues, use [`JitterBuffer::flush`] instead.
    pub fn clear(&mut self) {
        self.flush();
        // Forget the old stream's cursor entirely: a later `flush()` before the new stream's
        // first packet must not resurrect the previous stream's floor.
        self.next_tick = 0;
        self.newest_tick = 0;
        self.floor_tick = 0;
    }

    /// Drop all buffered audio and go idle, but keep rejecting every tick up to and including
    /// the newest one seen so far (mute / block / leave-and-resume of the *same* stream:
    /// capture ticks never reset within one `(room, epoch, sender, session_pub)`).
    pub fn flush(&mut self) {
        let mut floor = self.floor_tick.max(self.next_tick);
        if self.buffered > 0 {
            floor = floor.max(self.newest_tick + 1);
        }
        self.floor_tick = floor;
        self.occupied.fill(false);
        self.buffered = 0;
        self.phase = Phase::Idle;
        self.last_seq = None;
        self.last_out_valid = false;
        self.faded = false;
        self.conceal_consecutive = 0;
        self.window_pos = 0;
        self.window_used = 0;
        self.empty_run = 0;
    }

    #[inline]
    fn slot(&self, tick: u64) -> usize {
        (tick % self.cfg.capacity_frames as u64) as usize
    }

    /// Evict everything below `new_next` and move the playout cursor there.
    fn advance_to(&mut self, new_next: u64) {
        let cap = self.cfg.capacity_frames as u64;
        let end = new_next.min(self.next_tick.saturating_add(cap));
        let mut t = self.next_tick;
        while t < end {
            let s = self.slot(t);
            if self.occupied[s] {
                self.occupied[s] = false;
                self.buffered -= 1;
                self.stats.evicted += 1;
            }
            t += 1;
        }
        self.next_tick = new_next;
    }

    /// Insert one decoded frame.
    pub fn push(&mut self, tick: u64, seq: u64, pcm: &[f32]) -> PushOutcome {
        if pcm.len() != self.cfg.frame_len {
            return PushOutcome::WrongLen;
        }
        if tick > MAX_TICK {
            return PushOutcome::OutOfRange;
        }
        if tick < self.floor_tick {
            self.stats.late += 1;
            return PushOutcome::Late;
        }
        let cap = self.cfg.capacity_frames as u64;
        match self.phase {
            Phase::Idle => {
                self.occupied.fill(false);
                self.buffered = 0;
                self.next_tick = tick;
                self.last_seq = None;
                self.last_out_valid = false;
                self.faded = false;
                self.conceal_consecutive = 0;
                self.window_pos = 0;
                self.window_used = 0;
                self.empty_run = 0;
                self.phase = if self.cfg.target_delay_frames == 0 {
                    Phase::Playing
                } else {
                    Phase::Priming {
                        remaining: self.cfg.target_delay_frames,
                    }
                };
            }
            Phase::Priming { .. } if tick < self.next_tick => {
                // Out-of-order arrival before playout started: rebase if it still fits.
                if self.buffered > 0 && self.newest_tick >= tick.saturating_add(cap) {
                    self.stats.late += 1;
                    return PushOutcome::Late;
                }
                self.next_tick = tick;
            }
            _ => {}
        }
        if tick < self.next_tick {
            self.stats.late += 1;
            return PushOutcome::Late;
        }
        if tick - self.next_tick >= cap {
            // Sender is further ahead than our delay cap: evict the oldest to make room.
            self.advance_to(tick + 1 - cap);
        }
        let s = self.slot(tick);
        if self.occupied[s] {
            self.stats.duplicate += 1;
            return PushOutcome::Duplicate;
        }
        let n = self.cfg.frame_len;
        let dst = &mut self.samples[s * n..(s + 1) * n];
        dst.copy_from_slice(pcm);
        // Keep non-finite values out of the playout path (decoder bug / hostile payload).
        for v in dst.iter_mut() {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        self.ticks[s] = tick;
        self.seqs[s] = seq;
        self.occupied[s] = true;
        if self.buffered == 0 || tick > self.newest_tick {
            self.newest_tick = tick;
        }
        self.buffered += 1;
        self.stats.accepted += 1;
        PushOutcome::Accepted
    }

    /// `seq` of the nearest buffered frame after `tick`, if any.
    fn seq_after(&self, tick: u64) -> Option<u64> {
        if self.buffered == 0 {
            return None;
        }
        let mut t = tick + 1;
        while t <= self.newest_tick {
            let s = self.slot(t);
            if self.occupied[s] && self.ticks[s] == t {
                return Some(self.seqs[s]);
            }
            t += 1;
        }
        None
    }

    /// Produce the next 20 ms frame into `out` (`out.len() == frame_len`).
    ///
    /// On a length mismatch `out` is zeroed and [`PopOutcome::Silence`] is returned.
    pub fn pop_into<C: ConcealSource>(&mut self, out: &mut [f32], conceal: &mut C) -> PopOutcome {
        let n = self.cfg.frame_len;
        if out.len() != n {
            out.fill(0.0);
            return PopOutcome::Silence;
        }
        match self.phase {
            Phase::Idle => {
                out.fill(0.0);
                return PopOutcome::Silence;
            }
            Phase::Priming { remaining } => {
                out.fill(0.0);
                self.phase = if remaining <= 1 {
                    Phase::Playing
                } else {
                    Phase::Priming {
                        remaining: remaining - 1,
                    }
                };
                return PopOutcome::Priming;
            }
            Phase::Playing => {}
        }

        // Every window is exactly `conceal_window_frames` pops long (budget resets at its start).
        if self.window_pos == 0 {
            self.window_used = 0;
        }
        self.window_pos += 1;
        if self.window_pos >= self.cfg.conceal_window_frames {
            self.window_pos = 0;
        }

        let tick = self.next_tick;
        self.next_tick += 1;
        let s = self.slot(tick);
        if self.occupied[s] && self.ticks[s] == tick {
            out.copy_from_slice(&self.samples[s * n..(s + 1) * n]);
            self.occupied[s] = false;
            self.buffered -= 1;
            self.last_seq = Some(self.seqs[s]);
            self.last_out.copy_from_slice(out);
            self.last_out_valid = true;
            self.faded = false;
            self.conceal_consecutive = 0;
            self.empty_run = 0;
            return PopOutcome::Frame;
        }

        // Missing frame: DTX gap, loss, or tail underrun.
        match self.seq_after(tick) {
            Some(next_seq) => {
                self.empty_run = 0;
                if self
                    .last_seq
                    .is_some_and(|last| last.checked_add(1) == Some(next_seq))
                {
                    out.fill(0.0);
                    self.conceal_consecutive = 0;
                    self.last_out_valid = false;
                    self.faded = false;
                    self.stats.dtx_silence += 1;
                    return PopOutcome::DtxSilence;
                }
            }
            None => {
                self.empty_run = self.empty_run.saturating_add(1);
                if self.empty_run >= self.idle_after {
                    self.phase = Phase::Idle;
                    // Never accept ticks of the span we already played through.
                    self.floor_tick = self.next_tick;
                    self.last_seq = None;
                    self.last_out_valid = false;
                    self.faded = false;
                    self.conceal_consecutive = 0;
                    out.fill(0.0);
                    return PopOutcome::Silence;
                }
            }
        }

        // No PLC before the first real frame of a talk-spurt (nothing to extrapolate from).
        let allowed = self.last_seq.is_some()
            && !self.faded
            && self.conceal_consecutive < self.cfg.max_conceal_consecutive
            && self.window_used < self.cfg.conceal_window_max;
        if allowed && conceal.conceal(out) {
            for v in out.iter_mut() {
                if !v.is_finite() {
                    *v = 0.0;
                }
            }
            self.conceal_consecutive += 1;
            self.window_used += 1;
            self.last_out.copy_from_slice(out);
            self.last_out_valid = true;
            self.stats.concealed += 1;
            return PopOutcome::Concealed;
        }

        if self.last_out_valid && !self.faded {
            // Click-free fallback: ramp the previous frame down to zero once.
            // Gain `(n-1-i)/n`: exactly `0.0` on the last sample for any `n` (no overshoot).
            for (i, (o, p)) in out.iter_mut().zip(self.last_out.iter()).enumerate() {
                *o = *p * ((n - 1 - i) as f32 / n as f32);
            }
            self.faded = true;
            self.last_out_valid = false;
            self.stats.faded += 1;
            return PopOutcome::Faded;
        }
        out.fill(0.0);
        PopOutcome::Silence
    }
}

#[cfg(test)]
mod tests {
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
}
