//! Quadratic Bezier curve helper for flexed interaction laser beams (s-554).
//!
//! Guarantees: finite sampled positions and non-degenerate tangents even for NaN/Inf/coincident inputs.
//! Non-guarantees: mesh tessellation or collision queries along the curve.

/// Fraction of `|target - origin|` placed along `raw_dir` for the quadratic Bezier control point.
///
/// At 0.5, when `raw_dir` aligns with `target - origin`, the curve reduces cleanly to a straight
/// line with uniform parameterization; when they diverge, the beam exits along `raw_dir` and
/// bends smoothly like a fishing rod into `target`.
const LASER_BEZIER_CONTROL_RATIO: f32 = 0.5;

/// 3D quadratic Bezier curve representing a flexed interaction laser beam (s-554).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuadraticBezier3 {
    /// Muzzle position (P0).
    pub origin: [f32; 3],
    /// Control point along raw aim direction (P1).
    pub control: [f32; 3],
    /// Smoothed hit point or locked grab anchor (P2).
    pub target: [f32; 3],
}

impl QuadraticBezier3 {
    /// Builds a curve that exits `origin` along `raw_dir` and lands at `target`.
    ///
    /// Falls back to a straight line (midpoint control) when `raw_dir` is near-zero or
    /// non-finite, or when `origin` and `target` coincide. Non-finite inputs are replaced
    /// with zero so downstream geometry never receives NaN/Inf.
    #[must_use]
    pub fn from_raw_aim(origin: [f32; 3], raw_dir: [f32; 3], target: [f32; 3]) -> Self {
        let origin = sanitize_vec3(origin);
        let target = sanitize_vec3(target);
        let midpoint = [
            origin[0] * 0.5 + target[0] * 0.5,
            origin[1] * 0.5 + target[1] * 0.5,
            origin[2] * 0.5 + target[2] * 0.5,
        ];
        let dx = target[0] - origin[0];
        let dy = target[1] - origin[1];
        let dz = target[2] - origin[2];
        let chord_len_sq = dx * dx + dy * dy + dz * dz;
        if !chord_len_sq.is_finite() || chord_len_sq < 1e-12 {
            return Self {
                origin,
                control: midpoint,
                target,
            };
        }
        let chord_len = chord_len_sq.sqrt();
        let dir_finite = raw_dir[0].is_finite() && raw_dir[1].is_finite() && raw_dir[2].is_finite();
        let dir_len_sq =
            raw_dir[0] * raw_dir[0] + raw_dir[1] * raw_dir[1] + raw_dir[2] * raw_dir[2];
        if !dir_finite || !dir_len_sq.is_finite() || dir_len_sq < 1e-12 {
            return Self {
                origin,
                control: midpoint,
                target,
            };
        }
        let scale = (chord_len * LASER_BEZIER_CONTROL_RATIO) / dir_len_sq.sqrt();
        let control = [
            origin[0] + raw_dir[0] * scale,
            origin[1] + raw_dir[1] * scale,
            origin[2] + raw_dir[2] * scale,
        ];
        let control = if control.iter().all(|c| c.is_finite()) {
            control
        } else {
            midpoint
        };
        Self {
            origin,
            control,
            target,
        }
    }

    /// Evaluates the curve at `t` clamped to `[0, 1]`.
    #[must_use]
    pub fn sample(self, t: f32) -> [f32; 3] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = 1.0 - t;
        let w0 = u * u;
        let w1 = 2.0 * u * t;
        let w2 = t * t;
        [
            w0 * self.origin[0] + w1 * self.control[0] + w2 * self.target[0],
            w0 * self.origin[1] + w1 * self.control[1] + w2 * self.target[1],
            w0 * self.origin[2] + w1 * self.control[2] + w2 * self.target[2],
        ]
    }

    /// Evaluates the unnormalized derivative `B'(t)` at `t` clamped to `[0, 1]`.
    ///
    /// Falls back to `target - origin` (or `[0, 0, -1]` if non-finite) when the local
    /// derivative is degenerate or overflows.
    #[must_use]
    pub fn tangent(self, t: f32) -> [f32; 3] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let u = 1.0 - t;
        let d0x = self.control[0] - self.origin[0];
        let d0y = self.control[1] - self.origin[1];
        let d0z = self.control[2] - self.origin[2];
        let d1x = self.target[0] - self.control[0];
        let d1y = self.target[1] - self.control[1];
        let d1z = self.target[2] - self.control[2];
        let tx = 2.0 * u * d0x + 2.0 * t * d1x;
        let ty = 2.0 * u * d0y + 2.0 * t * d1y;
        let tz = 2.0 * u * d0z + 2.0 * t * d1z;
        let len_sq = tx * tx + ty * ty + tz * tz;
        if tx.is_finite()
            && ty.is_finite()
            && tz.is_finite()
            && len_sq.is_finite()
            && len_sq >= 1e-12
        {
            return [tx, ty, tz];
        }
        let cx = self.target[0] - self.origin[0];
        let cy = self.target[1] - self.origin[1];
        let cz = self.target[2] - self.origin[2];
        let chord_sq = cx * cx + cy * cy + cz * cz;
        if cx.is_finite()
            && cy.is_finite()
            && cz.is_finite()
            && chord_sq.is_finite()
            && chord_sq >= 1e-12
        {
            [cx, cy, cz]
        } else {
            [0.0, 0.0, -1.0]
        }
    }
}

fn sanitize_vec3(v: [f32; 3]) -> [f32; 3] {
    [
        if v[0].is_finite() { v[0] } else { 0.0 },
        if v[1].is_finite() { v[1] } else { 0.0 },
        if v[2].is_finite() { v[2] } else { 0.0 },
    ]
}
