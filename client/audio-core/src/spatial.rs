//! 3D distance attenuation + constant-power stereo panning.
//!
//! Convention: right-handed, `Y` up; `right = forward × up` (OpenXR: forward `-Z` → right `+X`).
//!
//! # Guarantees
//! - Pure function of (config, listener pose, peer position); no allocation.
//! - Non-finite positions / poses fail closed (`distance_gain = 0`, pan gains `0`).
//! - Degenerate orientation (zero / parallel forward & up) pans to center.
//!
//! # Non-guarantees
//! - HRTF, occlusion, reverb, Doppler.
//! - The non-friend proximity shield (see [`crate::shield`]; it is applied separately).

pub type Vec3 = [f32; 3];

/// Listener head pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListenerPose {
    pub position: Vec3,
    /// Unit-ish forward direction (need not be normalized).
    pub forward: Vec3,
    pub up: Vec3,
}

/// Distance attenuation parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialConfig {
    /// Distance (m) up to which gain is `1.0`.
    pub ref_distance_m: f32,
    /// Beyond this distance the voice is inaudible (smooth fade over the last 20 %).
    pub max_distance_m: f32,
    /// Inverse-distance rolloff exponent (`1.0` = inverse distance).
    pub rolloff: f32,
}

impl Default for SpatialConfig {
    fn default() -> Self {
        Self {
            ref_distance_m: 1.0,
            max_distance_m: 30.0,
            rolloff: 1.0,
        }
    }
}

/// Spatialization result for one peer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialGains {
    pub distance_m: f32,
    /// Distance attenuation in `0.0..=1.0`.
    pub distance_gain: f32,
    /// Pan gains (constant power; each in `0.0..=1.0`).
    pub left: f32,
    pub right: f32,
}

impl SpatialGains {
    /// Inaudible result (used for invalid input).
    pub const SILENT: Self = Self {
        distance_m: f32::INFINITY,
        distance_gain: 0.0,
        left: 0.0,
        right: 0.0,
    };
}

#[inline]
fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Unit vector of `v`, or `None` for zero / non-finite input. Overflow-safe for any finite `v`.
fn normalize(v: Vec3) -> Option<Vec3> {
    if !finite3(v) {
        return None;
    }
    let m = v[0].abs().max(v[1].abs()).max(v[2].abs());
    if m == 0.0 {
        return None;
    }
    let s = [v[0] / m, v[1] / m, v[2] / m];
    let n = dot(s, s).sqrt(); // in [1, sqrt(3)]
    Some([s[0] / n, s[1] / n, s[2] / n])
}

#[inline]
fn finite3(v: Vec3) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Euclidean distance between two points (non-finite → `+Inf`).
pub fn distance(a: Vec3, b: Vec3) -> f32 {
    if !finite3(a) || !finite3(b) {
        return f32::INFINITY;
    }
    let d = sub(a, b);
    dot(d, d).sqrt()
}

/// Compute distance attenuation and stereo pan for a peer at `peer_pos`.
pub fn spatialize(cfg: &SpatialConfig, listener: &ListenerPose, peer_pos: Vec3) -> SpatialGains {
    if !finite3(listener.position) || !finite3(peer_pos) {
        return SpatialGains::SILENT;
    }
    let ref_d = if cfg.ref_distance_m.is_finite() {
        cfg.ref_distance_m.max(1.0e-3)
    } else {
        1.0
    };
    let max_d = if cfg.max_distance_m.is_finite() {
        cfg.max_distance_m.max(ref_d)
    } else {
        SpatialConfig::default().max_distance_m.max(ref_d)
    };
    let rolloff = if cfg.rolloff.is_finite() {
        cfg.rolloff.max(0.0)
    } else {
        1.0
    };

    let to_peer = sub(peer_pos, listener.position);
    let d = dot(to_peer, to_peer).sqrt();
    if !d.is_finite() {
        return SpatialGains::SILENT;
    }

    let base = if d <= ref_d {
        1.0
    } else {
        (ref_d / d).powf(rolloff)
    };
    let fade_start = max_d * 0.8;
    let edge = if d >= max_d {
        0.0
    } else if d <= fade_start {
        1.0
    } else {
        1.0 - smoothstep((d - fade_start) / (max_d - fade_start))
    };
    let distance_gain = (base * edge).clamp(0.0, 1.0);

    // Normalize each vector first (scaled by its max component) so huge-but-finite inputs
    // cannot overflow the dot / cross products into `Inf` / `NaN`.
    let pan = match (
        normalize(to_peer),
        normalize(listener.forward),
        normalize(listener.up),
    ) {
        (Some(dir), Some(fwd), Some(up)) if d > 1.0e-4 => {
            let right = cross(fwd, up);
            let rl = dot(right, right).sqrt();
            if rl > 1.0e-6 {
                let p = dot(dir, right) / rl;
                if p.is_finite() {
                    p.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    let theta = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
    SpatialGains {
        distance_m: d,
        distance_gain,
        // `cos(pi/2)` is a tiny negative in f32; keep the documented `0.0..=1.0` range.
        left: theta.cos().clamp(0.0, 1.0),
        right: theta.sin().clamp(0.0, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose() -> ListenerPose {
        ListenerPose {
            position: [0.0, 1.6, 0.0],
            forward: [0.0, 0.0, -1.0],
            up: [0.0, 1.0, 0.0],
        }
    }

    #[test]
    fn gain_is_monotone_non_increasing_with_distance() {
        let cfg = SpatialConfig::default();
        let mut prev = f32::INFINITY;
        for i in 0..400 {
            let d = i as f32 * 0.1;
            let g = spatialize(&cfg, &pose(), [d, 1.6, 0.0]).distance_gain;
            assert!(g <= prev + 1e-6);
            prev = g;
        }
        assert_eq!(
            spatialize(&cfg, &pose(), [31.0, 1.6, 0.0]).distance_gain,
            0.0
        );
        assert_eq!(
            spatialize(&cfg, &pose(), [0.5, 1.6, 0.0]).distance_gain,
            1.0
        );
    }

    #[test]
    fn pans_toward_the_peer_side() {
        let cfg = SpatialConfig::default();
        let r = spatialize(&cfg, &pose(), [2.0, 1.6, 0.0]);
        assert!(r.right > r.left);
        let l = spatialize(&cfg, &pose(), [-2.0, 1.6, 0.0]);
        assert!(l.left > l.right);
        let c = spatialize(&cfg, &pose(), [0.0, 1.6, -2.0]);
        assert!((c.left - c.right).abs() < 1e-6);
    }

    #[test]
    fn pan_is_constant_power() {
        let cfg = SpatialConfig::default();
        for x in [-3.0, -1.0, 0.0, 0.4, 2.0] {
            let g = spatialize(&cfg, &pose(), [x, 1.6, -1.0]);
            assert!((g.left * g.left + g.right * g.right - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn follows_listener_yaw() {
        let cfg = SpatialConfig::default();
        let mut p = pose();
        p.forward = [1.0, 0.0, 0.0]; // facing +X: peer at +X is dead ahead
        let g = spatialize(&cfg, &p, [2.0, 1.6, 0.0]);
        assert!((g.left - g.right).abs() < 1e-6);
    }

    #[test]
    fn invalid_input_fails_closed() {
        let cfg = SpatialConfig::default();
        assert_eq!(
            spatialize(&cfg, &pose(), [f32::NAN, 0.0, 0.0]),
            SpatialGains::SILENT
        );
        let mut p = pose();
        p.position = [f32::INFINITY, 0.0, 0.0];
        assert_eq!(spatialize(&cfg, &p, [0.0; 3]), SpatialGains::SILENT);
    }

    #[test]
    fn degenerate_orientation_centers() {
        let cfg = SpatialConfig::default();
        let mut p = pose();
        p.forward = [0.0, 1.0, 0.0]; // parallel to up
        let g = spatialize(&cfg, &p, [2.0, 1.6, 0.0]);
        assert!((g.left - g.right).abs() < 1e-6);
        assert!(g.distance_gain > 0.0);
    }

    #[test]
    fn huge_unnormalized_orientation_does_not_produce_nan() {
        let cfg = SpatialConfig::default();
        let p = ListenerPose {
            position: [0.0; 3],
            forward: [1.0e20, 0.0, 0.0],
            up: [0.0, 1.0e20, 0.0],
        };
        let g = spatialize(&cfg, &p, [0.0, 0.0, 2.0]);
        for v in [g.distance_gain, g.left, g.right, g.distance_m] {
            assert!(v.is_finite() && v >= 0.0);
        }
        assert!(g.left <= 1.0 && g.right <= 1.0);
        // forward +X, up +Y: right = +X × +Y... = +Z, so a peer on +Z pans right.
        assert!(g.right > g.left);
        // Huge peer offsets fail closed instead of overflowing.
        let far = spatialize(&cfg, &pose(), [3.0e38, 3.0e38, 3.0e38]);
        assert_eq!(far, SpatialGains::SILENT);
    }

    #[test]
    fn tiny_max_distance_is_inaudible_beyond_it() {
        let cfg = SpatialConfig {
            ref_distance_m: 0.0001,
            max_distance_m: 0.001,
            rolloff: 1.0,
        };
        let g = spatialize(&cfg, &pose(), [0.002, 1.6, 0.0]);
        assert_eq!(g.distance_gain, 0.0);
    }

    #[test]
    fn coincident_position_is_full_gain_centered() {
        let g = spatialize(&SpatialConfig::default(), &pose(), pose().position);
        assert_eq!(g.distance_gain, 1.0);
        assert!((g.left - g.right).abs() < 1e-6);
    }
}
