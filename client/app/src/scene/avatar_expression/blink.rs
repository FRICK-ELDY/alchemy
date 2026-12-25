//! Deterministic per-avatar auto-blink timer (s-1152).
//!
//! Guarantees:
//! - Deterministic interval sequence seeded per `entity_id` with zero external RNG dependencies
//!   and zero heap allocations.
//! - Smooth close -> hold -> open blink envelope strictly clamped to finite `[0.0, 1.0]`.
//! - Fail-closed handling of non-finite, negative, or huge `dt` spikes.

use super::binding::sanitize_weight;

/// Minimum wait interval between blinks (seconds).
const MIN_BLINK_INTERVAL_S: f32 = 2.5;
/// Maximum wait interval between blinks (seconds).
const MAX_BLINK_INTERVAL_S: f32 = 6.0;

/// Duration of eyelid closing phase (seconds).
const BLINK_CLOSE_S: f32 = 0.06;
/// Duration eyelids remain fully closed (seconds).
const BLINK_HOLD_S: f32 = 0.03;
/// Duration of eyelid opening phase (seconds).
const BLINK_OPEN_S: f32 = 0.10;
/// Total active blink duration (seconds).
const BLINK_TOTAL_S: f32 = BLINK_CLOSE_S + BLINK_HOLD_S + BLINK_OPEN_S;

/// Maximum per-frame `dt` accepted (seconds).
const MAX_BLINK_DT_S: f32 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
enum BlinkPhase {
    Waiting { remaining_s: f32 },
    Blinking { elapsed_s: f32 },
}

/// Deterministic auto-blink state machine for one avatar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoBlinkState {
    rng_state: u64,
    phase: BlinkPhase,
    current_weight: f32,
}

impl AutoBlinkState {
    /// Initialize a deterministic blink timer seeded by `seed` (typically `entity_id`).
    #[must_use]
    pub fn seeded(seed: u32) -> Self {
        let mut rng_state =
            (u64::from(seed) ^ 0x9E37_79B9_7F4A_7C15).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        if rng_state == 0 {
            rng_state = 0xD1B5_4A32_D192_ED03;
        }
        let first_wait = next_interval_s(&mut rng_state);
        Self {
            rng_state,
            phase: BlinkPhase::Waiting {
                remaining_s: first_wait,
            },
            current_weight: 0.0,
        }
    }

    /// Current blink weight in `[0.0, 1.0]`.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub const fn weight(&self) -> f32 {
        self.current_weight
    }

    /// Advance the blink state machine by `dt` seconds and return the new blink weight `[0.0, 1.0]`.
    pub fn step(&mut self, dt: f32) -> f32 {
        if !dt.is_finite() || dt <= 0.0 {
            return self.current_weight;
        }
        let safe_dt = dt.min(MAX_BLINK_DT_S);
        match self.phase {
            BlinkPhase::Waiting { remaining_s } => {
                let next = remaining_s - safe_dt;
                if next <= 0.0 {
                    let overshoot = (-next).min(BLINK_TOTAL_S);
                    self.phase = BlinkPhase::Blinking {
                        elapsed_s: overshoot,
                    };
                    self.current_weight = blink_envelope(overshoot);
                } else {
                    self.phase = BlinkPhase::Waiting { remaining_s: next };
                    self.current_weight = 0.0;
                }
            }
            BlinkPhase::Blinking { elapsed_s } => {
                let next = elapsed_s + safe_dt;
                if next >= BLINK_TOTAL_S {
                    let wait = next_interval_s(&mut self.rng_state);
                    self.phase = BlinkPhase::Waiting { remaining_s: wait };
                    self.current_weight = 0.0;
                } else {
                    self.phase = BlinkPhase::Blinking { elapsed_s: next };
                    self.current_weight = blink_envelope(next);
                }
            }
        }
        self.current_weight
    }
}

fn next_interval_s(state: &mut u64) -> f32 {
    // Xorshift64* deterministic generator (no external crate).
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    let mixed = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
    // Top 24 bits -> uniform [0.0, 1.0].
    let u = ((mixed >> 40) as u32) as f32 / ((1u32 << 24) - 1) as f32;
    MIN_BLINK_INTERVAL_S + u.clamp(0.0, 1.0) * (MAX_BLINK_INTERVAL_S - MIN_BLINK_INTERVAL_S)
}

fn blink_envelope(elapsed_s: f32) -> f32 {
    if !elapsed_s.is_finite() || elapsed_s <= 0.0 || elapsed_s >= BLINK_TOTAL_S {
        return 0.0;
    }
    if elapsed_s < BLINK_CLOSE_S {
        let t = (elapsed_s / BLINK_CLOSE_S).clamp(0.0, 1.0);
        sanitize_weight(smoothstep(t))
    } else if elapsed_s < BLINK_CLOSE_S + BLINK_HOLD_S {
        1.0
    } else {
        let t = ((elapsed_s - BLINK_CLOSE_S - BLINK_HOLD_S) / BLINK_OPEN_S).clamp(0.0, 1.0);
        sanitize_weight(1.0 - smoothstep(t))
    }
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}
