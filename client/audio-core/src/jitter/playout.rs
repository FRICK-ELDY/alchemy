//! Hot-path ingest (`push`), ordered playout (`pop_into`), and bounded concealment hook.

use super::buffer::{JitterBuffer, Phase, MAX_TICK};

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

impl JitterBuffer {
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
