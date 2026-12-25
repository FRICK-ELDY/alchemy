//! Watertight ray–AABB (Ize 2013) and ray–triangle (Woop–Benthin–Wald 2013) intersection.
//!
//! Guarantees:
//! - Pure Rust, `#![forbid(unsafe_code)]`, zero external dependencies, Wasm-compatible.
//! - **Ize 2013 watertight AABB intersection**: multiplies `tmax` by `1 + 2 * gamma(3)` to
//!   prevent ULP-rounding misses on grazing hits, and handles `±0.0` / subnormal axis-parallel
//!   rays with exact closed-interval `[min, max]` containment without `0 * inf = NaN`.
//! - **Woop–Benthin–Wald watertight triangle intersection**: projects vertices into the
//!   ray-aligned sheared coordinate system (with `f64` fallback on zero edge functions) so
//!   shared edges and shared vertices between adjacent triangles never leak rays.
//! - **Fail-closed**: non-finite inputs (`NaN`/`±Inf`), zero-length or subnormal-overflow ray
//!   directions, inverted AABBs, degenerate triangles, and negative/non-finite `t_max` always
//!   return `None`.
//!
//! Non-guarantees:
//! - Cross-architecture bit-identical `f32` hit distance `t`.
//! - Backface culling (triangle intersection is double-sided).

use super::aabb::Aabb;

/// IEEE 754 binary32 unit roundoff `u = 2^-24` (`f32::EPSILON * 0.5`).
const F32_U: f32 = f32::EPSILON * 0.5;

/// `gamma(3) = 3u / (1 - 3u)` from Higham / Ize 2013 ("Robust BVH Ray Traversal", JCGT 2013).
const GAMMA_3: f32 = (3.0 * F32_U) / (1.0 - 3.0 * F32_U);

/// Conservative `tmax` multiplier `1 + 2 * gamma(3)` for watertight slab intersection.
const IZE_TMAX_MUL: f32 = 1.0 + 2.0 * GAMMA_3;

/// Result of a watertight ray–triangle intersection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TriangleHit {
    /// Ray parameter `t` along `origin + dir * t` (`0.0 <= t <= t_max`).
    pub t: f32,
    /// Barycentric weights `[u, v, w]` for vertices `[v0, v1, v2]` (`u + v + w ≈ 1.0`).
    pub barycentric: [f32; 3],
}

/// Precomputed ray representation shared across watertight AABB and triangle tests.
#[derive(Clone, Copy, Debug)]
pub struct WatertightRay {
    origin: [f32; 3],
    inv_dir: [f32; 3],
    dir_neg: [bool; 3],
    kx: usize,
    ky: usize,
    kz: usize,
    sx: f32,
    sy: f32,
    sz: f32,
}

impl WatertightRay {
    /// Precompute a watertight ray from `origin` and `dir`.
    ///
    /// Returns `None` (fail-closed) if `origin` or `dir` has any non-finite component,
    /// if `dir` is zero, or if the dominant axis reciprocal overflows to infinity.
    #[must_use]
    pub fn new(origin: [f32; 3], dir: [f32; 3]) -> Option<Self> {
        if !all_finite_3(origin) || !all_finite_3(dir) {
            return None;
        }
        let ax = dir[0].abs();
        let ay = dir[1].abs();
        let az = dir[2].abs();
        if ax == 0.0 && ay == 0.0 && az == 0.0 {
            return None;
        }

        let kz = if ax >= ay && ax >= az {
            0
        } else if ay >= az {
            1
        } else {
            2
        };
        let mut kx = (kz + 1) % 3;
        let mut ky = (kx + 1) % 3;
        if dir[kz] < 0.0 {
            std::mem::swap(&mut kx, &mut ky);
        }

        let sz = 1.0 / dir[kz];
        let sx = dir[kx] * sz;
        let sy = dir[ky] * sz;
        if !sz.is_finite() || !sx.is_finite() || !sy.is_finite() {
            return None;
        }

        Some(Self {
            origin,
            inv_dir: [1.0 / dir[0], 1.0 / dir[1], 1.0 / dir[2]],
            dir_neg: [dir[0] < 0.0, dir[1] < 0.0, dir[2] < 0.0],
            kx,
            ky,
            kz,
            sx,
            sy,
            sz,
        })
    }

    /// Ray origin.
    #[inline]
    #[must_use]
    pub fn origin(&self) -> [f32; 3] {
        self.origin
    }

    /// Watertight ray–AABB intersection (Ize 2013) against an [`Aabb`] within `[0.0, t_max]`.
    #[inline]
    #[must_use]
    pub fn intersect_aabb(&self, aabb: &Aabb, t_max: f32) -> Option<f32> {
        self.intersect_aabb_raw(aabb.min, aabb.max, t_max)
    }

    /// Watertight ray–AABB intersection (Ize 2013) against raw `[min, max]` corners.
    ///
    /// Returns entry parameter `t` (`0.0 <= t <= t_max`), or `None` on miss / invalid input.
    #[inline]
    #[must_use]
    pub fn intersect_aabb_raw(&self, min: [f32; 3], max: [f32; 3], t_max: f32) -> Option<f32> {
        if !t_max.is_finite() || t_max < 0.0 {
            return None;
        }
        let mut tmin = 0.0f32;
        let mut tmax = t_max;
        for i in 0..3 {
            let bmin = min[i];
            let bmax = max[i];
            if !bmin.is_finite() || !bmax.is_finite() || bmin > bmax {
                return None;
            }
            let inv = self.inv_dir[i];
            if !inv.is_finite() {
                // Axis-parallel ray (`±0.0` or subnormal reciprocal overflow):
                // exact closed-interval containment without `0.0 * inf = NaN`.
                if self.origin[i] < bmin || self.origin[i] > bmax {
                    return None;
                }
                continue;
            }
            let (near_b, far_b) = if self.dir_neg[i] {
                (bmax, bmin)
            } else {
                (bmin, bmax)
            };
            let t0 = (near_b - self.origin[i]) * inv;
            let t1 = (far_b - self.origin[i]) * inv;
            tmin = tmin.max(t0);
            tmax = tmax.min(t1);
        }

        let tmax_guarded = tmax * IZE_TMAX_MUL;
        if tmin <= tmax_guarded && tmax_guarded >= 0.0 && tmin <= t_max {
            Some(tmin)
        } else {
            None
        }
    }

    /// Watertight double-sided ray–triangle intersection (Woop–Benthin–Wald 2013)
    /// within `[0.0, t_max]`.
    #[must_use]
    pub fn intersect_triangle(
        &self,
        v0: [f32; 3],
        v1: [f32; 3],
        v2: [f32; 3],
        t_max: f32,
    ) -> Option<TriangleHit> {
        if !t_max.is_finite() || t_max < 0.0 {
            return None;
        }
        if !all_finite_3(v0) || !all_finite_3(v1) || !all_finite_3(v2) {
            return None;
        }

        let a = [
            v0[0] - self.origin[0],
            v0[1] - self.origin[1],
            v0[2] - self.origin[2],
        ];
        let b = [
            v1[0] - self.origin[0],
            v1[1] - self.origin[1],
            v1[2] - self.origin[2],
        ];
        let c = [
            v2[0] - self.origin[0],
            v2[1] - self.origin[1],
            v2[2] - self.origin[2],
        ];

        let ax = a[self.kx] - self.sx * a[self.kz];
        let ay = a[self.ky] - self.sy * a[self.kz];
        let bx = b[self.kx] - self.sx * b[self.kz];
        let by = b[self.ky] - self.sy * b[self.kz];
        let cx = c[self.kx] - self.sx * c[self.kz];
        let cy = c[self.ky] - self.sy * c[self.kz];

        let mut u = cx * by - cy * bx;
        let mut v = ax * cy - ay * cx;
        let mut w = bx * ay - by * ax;

        // Fall back to double precision when an edge function rounds to zero so adjacent
        // triangles sharing an edge compute exact opposite signs.
        if u == 0.0 || v == 0.0 || w == 0.0 {
            let cx_by = f64::from(cx) * f64::from(by);
            let cy_bx = f64::from(cy) * f64::from(bx);
            u = (cx_by - cy_bx) as f32;

            let ax_cy = f64::from(ax) * f64::from(cy);
            let ay_cx = f64::from(ay) * f64::from(cx);
            v = (ax_cy - ay_cx) as f32;

            let bx_ay = f64::from(bx) * f64::from(ay);
            let by_ax = f64::from(by) * f64::from(ax);
            w = (bx_ay - by_ax) as f32;
        }

        if (u < 0.0 || v < 0.0 || w < 0.0) && (u > 0.0 || v > 0.0 || w > 0.0) {
            return None;
        }

        let det = u + v + w;
        if det == 0.0 || !det.is_finite() {
            return None;
        }

        let az = self.sz * a[self.kz];
        let bz = self.sz * b[self.kz];
        let cz = self.sz * c[self.kz];
        let t_scaled = u * az + v * bz + w * cz;

        if det < 0.0 {
            if t_scaled > 0.0 {
                return None;
            }
        } else if t_scaled < 0.0 {
            return None;
        }

        let inv_det = 1.0 / det;
        let t = t_scaled * inv_det;
        if !t.is_finite() || t < 0.0 || t > t_max {
            return None;
        }

        let bu = u * inv_det;
        let bv = v * inv_det;
        let bw = w * inv_det;
        if !bu.is_finite() || !bv.is_finite() || !bw.is_finite() {
            return None;
        }

        Some(TriangleHit {
            t,
            barycentric: [bu, bv, bw],
        })
    }
}

/// One-shot watertight ray–AABB intersection (Ize 2013) within `[0.0, t_max]`.
#[inline]
#[must_use]
pub fn ray_aabb_watertight(
    origin: [f32; 3],
    dir: [f32; 3],
    aabb: &Aabb,
    t_max: f32,
) -> Option<f32> {
    WatertightRay::new(origin, dir)?.intersect_aabb(aabb, t_max)
}

/// One-shot watertight double-sided ray–triangle intersection (Woop–Benthin–Wald 2013)
/// within `[0.0, t_max]`.
#[inline]
#[must_use]
pub fn ray_triangle_watertight(
    origin: [f32; 3],
    dir: [f32; 3],
    v0: [f32; 3],
    v1: [f32; 3],
    v2: [f32; 3],
    t_max: f32,
) -> Option<TriangleHit> {
    WatertightRay::new(origin, dir)?.intersect_triangle(v0, v1, v2, t_max)
}

#[inline]
fn all_finite_3(v: [f32; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}
