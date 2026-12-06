//! Non-friend proximity ("personal space") shield: voice gain + avatar opacity factors.
//!
//! # Guarantees
//! - Pure function; no allocation.
//! - Friends are never attenuated. Non-friends within `threshold_m` get a continuous,
//!   monotonically decreasing factor (smoothstep; `1.0` at the threshold, no step).
//! - [`AgeTier::Minor`] cannot disable the shield: it is forced ON, the threshold cannot be
//!   set below [`DEFAULT_THRESHOLD_M`], and the attenuation floors are capped
//!   ([`MINOR_MAX_VOICE_FLOOR`] / [`MINOR_MAX_OPACITY_FLOOR`]).
//! - The threshold is capped at [`MAX_THRESHOLD_M`] so normal VR conversation distance
//!   (≈ 1 m) is never attenuated.
//! - A non-finite distance fails closed (treated as distance `0`).
//!
//! # Non-guarantees
//! - Friend status itself (caller passes [`PeerTrust`]) and age verification.
//! - Rendering of the opacity (x0152) and temporal smoothing (done by the mixer's gain ramp).
//! - Normal distance attenuation (see [`crate::spatial`]); the two are intentionally separate.

/// Default shield radius (metres).
pub const DEFAULT_THRESHOLD_M: f32 = 0.6;
/// Upper bound for any configured radius (conversation distance ≈ 1 m stays unaffected).
pub const MAX_THRESHOLD_M: f32 = 0.9;
/// Lower bound for an adult's configured radius.
pub const MIN_THRESHOLD_M: f32 = 0.1;
/// Highest voice-gain floor a minor may configure.
pub const MINOR_MAX_VOICE_FLOOR: f32 = 0.2;
/// Highest avatar-opacity floor a minor may configure.
pub const MINOR_MAX_OPACITY_FLOOR: f32 = 0.2;

/// Age tier of the local user (mirror of the client/world claim; mapped by the caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgeTier {
    /// Safe default.
    #[default]
    Minor,
    Adult,
}

/// Relationship of a peer to the local user (supplied by the caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeerTrust {
    Friend,
    /// Safe default (includes "unknown").
    #[default]
    NonFriend,
}

/// Shield configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProximityShieldConfig {
    /// Ignored for [`AgeTier::Minor`] (always ON).
    pub enabled: bool,
    pub threshold_m: f32,
    /// Voice gain at distance `0` (`0.0..=1.0`).
    pub voice_min_gain: f32,
    /// Avatar opacity at distance `0` (`0.0..=1.0`).
    pub avatar_min_opacity: f32,
}

impl Default for ProximityShieldConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_m: DEFAULT_THRESHOLD_M,
            voice_min_gain: 0.0,
            avatar_min_opacity: 0.0,
        }
    }
}

impl ProximityShieldConfig {
    /// Whether the shield is active for `tier` (minors cannot opt out).
    #[inline]
    pub fn effective_enabled(&self, tier: AgeTier) -> bool {
        tier == AgeTier::Minor || self.enabled
    }
}

/// Attenuation factors in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProximityShield {
    pub voice_gain: f32,
    pub avatar_opacity: f32,
}

impl ProximityShield {
    pub const IDENTITY: Self = Self {
        voice_gain: 1.0,
        avatar_opacity: 1.0,
    };
}

#[inline]
fn unit_or(v: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        default
    }
}

/// Compute shield factors for one peer.
pub fn proximity_shield(
    cfg: &ProximityShieldConfig,
    tier: AgeTier,
    trust: PeerTrust,
    distance_m: f32,
) -> ProximityShield {
    if trust == PeerTrust::Friend || !cfg.effective_enabled(tier) {
        return ProximityShield::IDENTITY;
    }
    let mut threshold = if cfg.threshold_m.is_finite() && cfg.threshold_m > 0.0 {
        cfg.threshold_m
    } else {
        DEFAULT_THRESHOLD_M
    };
    let mut voice_floor = unit_or(cfg.voice_min_gain, 0.0);
    let mut opacity_floor = unit_or(cfg.avatar_min_opacity, 0.0);
    threshold = threshold.clamp(MIN_THRESHOLD_M, MAX_THRESHOLD_M);
    if tier == AgeTier::Minor {
        threshold = threshold.max(DEFAULT_THRESHOLD_M);
        voice_floor = voice_floor.min(MINOR_MAX_VOICE_FLOOR);
        opacity_floor = opacity_floor.min(MINOR_MAX_OPACITY_FLOOR);
    }
    let d = if distance_m.is_finite() {
        distance_m.max(0.0)
    } else {
        0.0
    };
    if d >= threshold {
        return ProximityShield::IDENTITY;
    }
    let t = d / threshold;
    let s = t * t * (3.0 - 2.0 * t);
    ProximityShield {
        voice_gain: voice_floor + (1.0 - voice_floor) * s,
        avatar_opacity: opacity_floor + (1.0 - opacity_floor) * s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nf(cfg: &ProximityShieldConfig, tier: AgeTier, d: f32) -> ProximityShield {
        proximity_shield(cfg, tier, PeerTrust::NonFriend, d)
    }

    #[test]
    fn monotone_attenuation_inside_threshold() {
        let cfg = ProximityShieldConfig::default();
        // Walking outward the factors never decrease (inward: never increase).
        let mut last = ProximityShield {
            voice_gain: 0.0,
            avatar_opacity: 0.0,
        };
        for i in 0..=60 {
            let g = nf(&cfg, AgeTier::Adult, i as f32 * 0.01);
            assert!((0.0..=1.0).contains(&g.voice_gain));
            assert!((0.0..=1.0).contains(&g.avatar_opacity));
            assert!(g.voice_gain >= last.voice_gain - 1e-6, "voice at {i}");
            assert!(
                g.avatar_opacity >= last.avatar_opacity - 1e-6,
                "opacity at {i}"
            );
            last = g;
        }
        assert_eq!(nf(&cfg, AgeTier::Adult, 0.0).voice_gain, 0.0);
        assert_eq!(nf(&cfg, AgeTier::Adult, 0.0).avatar_opacity, 0.0);
    }

    #[test]
    fn continuous_at_threshold_and_none_at_one_metre() {
        let cfg = ProximityShieldConfig::default();
        let just_in = nf(&cfg, AgeTier::Adult, 0.5999);
        assert!(just_in.voice_gain > 0.999);
        assert_eq!(nf(&cfg, AgeTier::Adult, 0.6), ProximityShield::IDENTITY);
        assert_eq!(nf(&cfg, AgeTier::Adult, 1.0), ProximityShield::IDENTITY);
        assert_eq!(nf(&cfg, AgeTier::Minor, 1.0), ProximityShield::IDENTITY);
    }

    #[test]
    fn friends_are_never_attenuated() {
        let cfg = ProximityShieldConfig::default();
        for tier in [AgeTier::Minor, AgeTier::Adult] {
            assert_eq!(
                proximity_shield(&cfg, tier, PeerTrust::Friend, 0.0),
                ProximityShield::IDENTITY
            );
        }
    }

    #[test]
    fn adult_can_disable_but_minor_cannot() {
        let cfg = ProximityShieldConfig {
            enabled: false,
            ..ProximityShieldConfig::default()
        };
        assert!(!cfg.effective_enabled(AgeTier::Adult));
        assert_eq!(nf(&cfg, AgeTier::Adult, 0.1), ProximityShield::IDENTITY);
        assert!(cfg.effective_enabled(AgeTier::Minor));
        assert!(nf(&cfg, AgeTier::Minor, 0.1).voice_gain < 1.0);
    }

    #[test]
    fn minor_cannot_weaken_via_threshold_or_floor() {
        let weak = ProximityShieldConfig {
            enabled: false,
            threshold_m: 0.001,
            voice_min_gain: 1.0,
            avatar_min_opacity: 1.0,
        };
        let s = nf(&weak, AgeTier::Minor, 0.0);
        assert!(s.voice_gain <= MINOR_MAX_VOICE_FLOOR + 1e-6);
        assert!(s.avatar_opacity <= MINOR_MAX_OPACITY_FLOOR + 1e-6);
        assert!(nf(&weak, AgeTier::Minor, 0.5).voice_gain < 1.0);
    }

    #[test]
    fn threshold_is_capped_below_conversation_distance() {
        let cfg = ProximityShieldConfig {
            threshold_m: 5.0,
            ..ProximityShieldConfig::default()
        };
        assert_eq!(nf(&cfg, AgeTier::Adult, 1.0), ProximityShield::IDENTITY);
        assert_eq!(nf(&cfg, AgeTier::Minor, 1.0), ProximityShield::IDENTITY);
    }

    #[test]
    fn non_finite_distance_fails_closed() {
        let cfg = ProximityShieldConfig::default();
        assert_eq!(nf(&cfg, AgeTier::Adult, f32::NAN).voice_gain, 0.0);
        assert_eq!(nf(&cfg, AgeTier::Adult, f32::INFINITY).voice_gain, 0.0);
    }
}
