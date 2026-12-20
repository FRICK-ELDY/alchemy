//! Fixed-capacity ring storage, configuration validation, and stream lifecycle for
//! [`JitterBuffer`].

/// Largest accepted `capture_tick`. Ticks above this are rejected so that every cursor /
/// window computation in the buffer is overflow-free (≈ 2^63 × 20 ms is far beyond any session).
pub const MAX_TICK: u64 = u64::MAX / 2;

/// Upper bound for `frame_len * capacity_frames` (≈ 16 MiB of `f32`) per peer buffer.
pub const MAX_BUFFER_SAMPLES: usize = 1 << 22;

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
pub(super) enum Phase {
    Idle,
    Priming { remaining: usize },
    Playing,
}

/// Fixed-capacity ordered jitter buffer for one peer stream.
#[derive(Debug)]
pub struct JitterBuffer {
    pub(super) cfg: JitterConfig,
    // SoA slots; slot = tick % capacity.
    pub(super) samples: Vec<f32>,
    pub(super) ticks: Vec<u64>,
    pub(super) seqs: Vec<u64>,
    pub(super) occupied: Vec<bool>,
    pub(super) buffered: usize,
    pub(super) newest_tick: u64,
    pub(super) next_tick: u64,
    /// Lowest acceptable tick; survives idle so stale packets of an already-played span
    /// are never replayed (reset only by [`JitterBuffer::clear`]).
    pub(super) floor_tick: u64,
    pub(super) phase: Phase,
    pub(super) last_seq: Option<u64>,
    pub(super) last_out: Vec<f32>,
    pub(super) last_out_valid: bool,
    pub(super) faded: bool,
    pub(super) conceal_consecutive: u32,
    pub(super) window_pos: u32,
    pub(super) window_used: u32,
    pub(super) empty_run: u32,
    /// Effective idle threshold (see [`JitterConfig::idle_reset_frames`]).
    pub(super) idle_after: u32,
    pub(super) stats: JitterStats,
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
    pub(super) fn slot(&self, tick: u64) -> usize {
        (tick % self.cfg.capacity_frames as u64) as usize
    }

    /// Evict everything below `new_next` and move the playout cursor there.
    pub(super) fn advance_to(&mut self, new_next: u64) {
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

    /// `seq` of the nearest buffered frame after `tick`, if any.
    pub(super) fn seq_after(&self, tick: u64) -> Option<u64> {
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
}
