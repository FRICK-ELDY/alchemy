//! Final stereo mix: per-peer volume × spatial pan/distance × proximity shield, master
//! volume, then the peak hard limiter.
//!
//! # Guarantees
//! - [`Mixer::mix_frame`] performs no heap allocation, locking, or I/O (all state is
//!   sized in [`Mixer::new`]).
//! - Output samples are always finite and `<= ` the limiter ceiling, regardless of input
//!   (`NaN` / `Inf` samples and gains are treated as `0`).
//! - User volume and master volume are clamped to `0.0..=2.0`.
//! - Gain changes are ramped linearly across the frame (no zipper noise), **except**
//!   `muted` peers, which are silenced immediately with no ramp (mute / block must not wait
//!   for smoothing) and whose gain state is reset to `0`.
//!
//! # Non-guarantees
//! - Peers not present in a call keep their last gain state until [`Mixer::reset_slot`].
//! - Real-world loudness; see [`crate::limiter`].

use crate::limiter::{LimitReport, LimiterConfig, PeakLimiter};
use crate::spatial::SpatialGains;

/// Maximum user / master volume multiplier.
pub const MAX_VOLUME: f32 = 2.0;
/// Per-sample magnitude clamp applied to peer input (nominal PCM is `±1.0`); far above any
/// legitimate value yet small enough that `peers * volume * sample` cannot overflow `f32`.
pub const MAX_INPUT_ABS: f32 = 1.0e6;

/// Mixer sizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerConfig {
    /// Samples per frame per channel.
    pub frame_len: usize,
    /// Number of stable peer slots (slot index is chosen by the caller).
    pub max_peers: usize,
}

impl Default for MixerConfig {
    fn default() -> Self {
        Self {
            frame_len: 960,
            max_peers: 64,
        }
    }
}

/// Per-peer mixing parameters for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PeerMixParams {
    /// User volume for this peer (`0.0..=2.0`).
    pub user_volume: f32,
    /// Distance + pan from [`crate::spatial::spatialize`].
    pub spatial: SpatialGains,
    /// Proximity shield voice gain from [`crate::shield::proximity_shield`] (`0.0..=1.0`).
    pub shield_gain: f32,
    /// Muted or blocked: applied immediately, without smoothing.
    pub muted: bool,
}

/// One peer's decoded mono frame for this mix.
#[derive(Debug, Clone, Copy)]
pub struct PeerFrame<'a> {
    pub slot: usize,
    pub samples: &'a [f32],
    pub params: PeerMixParams,
}

/// Output buffer length mismatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixLenError;

impl std::fmt::Display for MixLenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("output buffers must have exactly frame_len samples")
    }
}

impl std::error::Error for MixLenError {}

/// Result of one mix pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MixStats {
    /// Peers ignored (slot out of range, wrong length).
    pub skipped_peers: usize,
    /// Non-finite peer input samples zeroed before mixing (saturating).
    pub nonfinite_inputs: u32,
    pub limit: LimitReport,
}

/// Stereo mixer with persistent per-slot gain state.
#[derive(Debug)]
pub struct Mixer {
    cfg: MixerConfig,
    prev_l: Vec<f32>,
    prev_r: Vec<f32>,
    limiter: PeakLimiter,
}

#[inline]
fn volume(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, MAX_VOLUME)
    } else {
        0.0
    }
}

#[inline]
fn unit_gain(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

impl Mixer {
    pub fn new(cfg: MixerConfig, limiter: LimiterConfig) -> Self {
        Self {
            cfg,
            prev_l: vec![0.0; cfg.max_peers],
            prev_r: vec![0.0; cfg.max_peers],
            limiter: PeakLimiter::new(limiter),
        }
    }

    pub fn config(&self) -> &MixerConfig {
        &self.cfg
    }

    /// Forget gain state for a slot (peer joined / left) so it ramps in from silence.
    pub fn reset_slot(&mut self, slot: usize) {
        if slot < self.cfg.max_peers {
            self.prev_l[slot] = 0.0;
            self.prev_r[slot] = 0.0;
        }
    }

    /// Mix `peers` into `out_l` / `out_r` (each exactly `frame_len`), apply `master_volume`
    /// and the hard limiter.
    pub fn mix_frame(
        &mut self,
        peers: &[PeerFrame<'_>],
        master_volume: f32,
        out_l: &mut [f32],
        out_r: &mut [f32],
    ) -> Result<MixStats, MixLenError> {
        let n = self.cfg.frame_len;
        if out_l.len() != n || out_r.len() != n {
            out_l.fill(0.0);
            out_r.fill(0.0);
            return Err(MixLenError);
        }
        out_l.fill(0.0);
        out_r.fill(0.0);
        let mut stats = MixStats::default();

        for p in peers {
            if p.slot >= self.cfg.max_peers {
                stats.skipped_peers += 1;
                continue;
            }
            // Muted peers need no audio (callers may pass an empty slice): silence them first.
            if p.params.muted {
                self.prev_l[p.slot] = 0.0;
                self.prev_r[p.slot] = 0.0;
                continue;
            }
            if p.samples.len() != n {
                stats.skipped_peers += 1;
                continue;
            }
            let common = volume(p.params.user_volume)
                * unit_gain(p.params.spatial.distance_gain)
                * unit_gain(p.params.shield_gain);
            let target_l = common * unit_gain(p.params.spatial.left);
            let target_r = common * unit_gain(p.params.spatial.right);
            let start_l = self.prev_l[p.slot];
            let start_r = self.prev_r[p.slot];
            let step_l = (target_l - start_l) / n as f32;
            let step_r = (target_r - start_r) / n as f32;
            let (mut gl, mut gr) = (start_l, start_r);
            let mut nonfinite = 0u32;
            for ((s, l), r) in p.samples.iter().zip(out_l.iter_mut()).zip(out_r.iter_mut()) {
                gl += step_l;
                gr += step_r;
                // Clamp keeps every intermediate finite (no `Inf` / `NaN` from huge samples),
                // so the limiter sees real overshoot and reduces gain instead of zeroing.
                let x = if s.is_finite() {
                    s.clamp(-MAX_INPUT_ABS, MAX_INPUT_ABS)
                } else {
                    nonfinite += 1;
                    0.0
                };
                *l += x * gl;
                *r += x * gr;
            }
            self.prev_l[p.slot] = target_l;
            self.prev_r[p.slot] = target_r;
            stats.nonfinite_inputs = stats.nonfinite_inputs.saturating_add(nonfinite);
        }

        let master = volume(master_volume);
        for (l, r) in out_l.iter_mut().zip(out_r.iter_mut()) {
            *l *= master;
            *r *= master;
        }
        stats.limit = self.limiter.process_stereo(out_l, out_r);
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial::SpatialGains;

    const N: usize = 64;
    const CEIL: f32 = 0.891_250_9;

    fn center() -> SpatialGains {
        SpatialGains {
            distance_m: 1.0,
            distance_gain: 1.0,
            left: 1.0,
            right: 1.0,
        }
    }

    fn params() -> PeerMixParams {
        PeerMixParams {
            user_volume: 1.0,
            spatial: center(),
            shield_gain: 1.0,
            muted: false,
        }
    }

    fn mixer() -> Mixer {
        Mixer::new(
            MixerConfig {
                frame_len: N,
                max_peers: 4,
            },
            LimiterConfig::default(),
        )
    }

    fn settle(m: &mut Mixer, peers: &[PeerFrame<'_>], l: &mut [f32], r: &mut [f32]) {
        for _ in 0..3 {
            m.mix_frame(peers, 1.0, l, r).unwrap();
        }
    }

    #[test]
    fn many_loud_peers_stay_under_ceiling() {
        let mut m = mixer();
        let loud = vec![1.0; N];
        let peers: Vec<_> = (0..4)
            .map(|slot| PeerFrame {
                slot,
                samples: &loud,
                params: PeerMixParams {
                    user_volume: 2.0,
                    ..params()
                },
            })
            .collect();
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        for _ in 0..5 {
            let st = m.mix_frame(&peers, 2.0, &mut l, &mut r).unwrap();
            assert!(st.limit.engaged);
            for s in l.iter().chain(r.iter()) {
                assert!(s.is_finite() && s.abs() <= CEIL + 1e-6);
            }
        }
    }

    #[test]
    fn nonfinite_samples_and_gains_are_neutralized() {
        let mut m = mixer();
        let mut bad = vec![0.25; N];
        bad[3] = f32::NAN;
        bad[4] = f32::INFINITY;
        let peers = [
            PeerFrame {
                slot: 0,
                samples: &bad,
                params: params(),
            },
            PeerFrame {
                slot: 1,
                samples: &bad,
                params: PeerMixParams {
                    user_volume: f32::NAN,
                    shield_gain: f32::INFINITY,
                    ..params()
                },
            },
        ];
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        m.mix_frame(&peers, f32::NAN, &mut l, &mut r).unwrap();
        assert!(l.iter().chain(r.iter()).all(|s| *s == 0.0)); // NaN master → 0
        m.mix_frame(&peers, 1.0, &mut l, &mut r).unwrap();
        assert!(l.iter().chain(r.iter()).all(|s| s.is_finite()));
    }

    #[test]
    fn huge_finite_samples_are_limited_not_zeroed_and_nonfinite_is_counted() {
        let mut m = mixer();
        let mut huge = vec![3.0e38; N];
        huge[0] = f32::NAN;
        let peers: Vec<_> = (0..4)
            .map(|slot| PeerFrame {
                slot,
                samples: &huge,
                params: PeerMixParams {
                    user_volume: 2.0,
                    ..params()
                },
            })
            .collect();
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        let mut st = MixStats::default();
        for _ in 0..3 {
            st = m.mix_frame(&peers, 2.0, &mut l, &mut r).unwrap();
        }
        assert_eq!(st.nonfinite_inputs, 4);
        assert_eq!(st.limit.nonfinite_zeroed, 0, "intermediates stayed finite");
        assert!(st.limit.engaged);
        assert!(l[N - 1] > 0.5, "limited to the ceiling, not zeroed");
        for s in l.iter().chain(r.iter()) {
            assert!(s.is_finite() && s.abs() <= CEIL + 1e-6);
        }
    }

    #[test]
    fn user_volume_scales_and_is_clamped() {
        let mut m = mixer();
        let x = vec![0.1; N];
        let mk = |v| {
            [PeerFrame {
                slot: 0,
                samples: &x,
                params: PeerMixParams {
                    user_volume: v,
                    ..params()
                },
            }]
        };
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        settle(&mut m, &mk(0.5), &mut l, &mut r);
        assert!((l[N - 1] - 0.05).abs() < 1e-5);
        settle(&mut m, &mk(2.0), &mut l, &mut r);
        assert!((l[N - 1] - 0.2).abs() < 1e-5);
        settle(&mut m, &mk(50.0), &mut l, &mut r);
        assert!((l[N - 1] - 0.2).abs() < 1e-5, "clamped to 2.0");
    }

    #[test]
    fn mute_is_immediate_not_smoothed() {
        let mut m = mixer();
        let x = vec![0.3; N];
        let on = [PeerFrame {
            slot: 0,
            samples: &x,
            params: params(),
        }];
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        settle(&mut m, &on, &mut l, &mut r);
        assert!(l[0] > 0.2);
        let off = [PeerFrame {
            slot: 0,
            samples: &x,
            params: PeerMixParams {
                muted: true,
                ..params()
            },
        }];
        m.mix_frame(&off, 1.0, &mut l, &mut r).unwrap();
        assert!(
            l.iter().chain(r.iter()).all(|s| *s == 0.0),
            "first sample already silent"
        );
        // Un-muting ramps in from silence rather than jumping to full gain.
        m.mix_frame(&on, 1.0, &mut l, &mut r).unwrap();
        assert!(l[0] < 0.05 && l[N - 1] > 0.25);
    }

    #[test]
    fn muted_peer_without_samples_still_resets_gain_state() {
        let mut m = mixer();
        let x = vec![0.3; N];
        let on = [PeerFrame {
            slot: 0,
            samples: &x,
            params: params(),
        }];
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        settle(&mut m, &on, &mut l, &mut r);
        let muted_empty = [PeerFrame {
            slot: 0,
            samples: &[],
            params: PeerMixParams {
                muted: true,
                ..params()
            },
        }];
        let st = m.mix_frame(&muted_empty, 1.0, &mut l, &mut r).unwrap();
        assert_eq!(st.skipped_peers, 0);
        // Un-mute: ramps in from silence rather than from the stale gain.
        m.mix_frame(&on, 1.0, &mut l, &mut r).unwrap();
        assert!(l[0] < 0.05 && l[N - 1] > 0.25);
    }

    #[test]
    fn gain_changes_are_ramped_within_the_frame() {
        let mut m = mixer();
        let x = vec![0.5; N];
        let full = [PeerFrame {
            slot: 0,
            samples: &x,
            params: params(),
        }];
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        settle(&mut m, &full, &mut l, &mut r);
        let shielded = [PeerFrame {
            slot: 0,
            samples: &x,
            params: PeerMixParams {
                shield_gain: 0.0,
                ..params()
            },
        }];
        m.mix_frame(&shielded, 1.0, &mut l, &mut r).unwrap();
        assert!(l[0] > 0.4 && l[N - 1] < 1e-5);
        assert!(l.windows(2).all(|w| w[0] >= w[1]));
    }

    #[test]
    fn panning_applies_per_channel() {
        let mut m = mixer();
        let x = vec![0.4; N];
        let peers = [PeerFrame {
            slot: 0,
            samples: &x,
            params: PeerMixParams {
                spatial: SpatialGains {
                    left: 0.0,
                    right: 1.0,
                    ..center()
                },
                ..params()
            },
        }];
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        settle(&mut m, &peers, &mut l, &mut r);
        assert_eq!(l[N - 1], 0.0);
        assert!((r[N - 1] - 0.4).abs() < 1e-5);
    }

    #[test]
    fn invalid_slot_or_len_is_skipped_and_wrong_output_len_errors() {
        let mut m = mixer();
        let x = vec![0.4; N];
        let short = vec![0.4; N - 1];
        let peers = [
            PeerFrame {
                slot: 99,
                samples: &x,
                params: params(),
            },
            PeerFrame {
                slot: 0,
                samples: &short,
                params: params(),
            },
        ];
        let (mut l, mut r) = (vec![0.0; N], vec![0.0; N]);
        let st = m.mix_frame(&peers, 1.0, &mut l, &mut r).unwrap();
        assert_eq!(st.skipped_peers, 2);
        let mut bad = vec![1.0; N + 1];
        assert!(m.mix_frame(&peers, 1.0, &mut bad, &mut r).is_err());
        assert!(bad.iter().all(|s| *s == 0.0));
    }
}
