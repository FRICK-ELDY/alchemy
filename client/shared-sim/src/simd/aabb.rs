//! SIMD AABB merge (production) and overlap (test-only parity vs scalar).

use fearless_simd::dispatch;
use fearless_simd::f32x4;
use fearless_simd::prelude::*;

use crate::spatial::Aabb;

/// Scalar reference: NaN on any axis fails closed (no overlap).
#[cfg(test)]
pub(crate) fn aabb_overlaps_scalar(a: &Aabb, b: &Aabb) -> bool {
    a.min[0] <= b.max[0]
        && a.max[0] >= b.min[0]
        && a.min[1] <= b.max[1]
        && a.max[1] >= b.min[1]
        && a.min[2] <= b.max[2]
        && a.max[2] >= b.min[2]
}

/// Scalar reference merge (`f32::min` / `f32::max`: one-sided NaN yields the numeric operand).
#[cfg(test)]
pub(crate) fn aabb_merge_scalar(a: Aabb, b: Aabb) -> Aabb {
    Aabb {
        min: [
            a.min[0].min(b.min[0]),
            a.min[1].min(b.min[1]),
            a.min[2].min(b.min[2]),
        ],
        max: [
            a.max[0].max(b.max[0]),
            a.max[1].max(b.max[1]),
            a.max[2].max(b.max[2]),
        ],
    }
}

#[cfg(test)]
pub(crate) fn aabb_overlaps(a: &Aabb, b: &Aabb) -> bool {
    let level = super::simd_level();
    dispatch!(level, simd => aabb_overlaps_simd(simd, a, b))
}

pub(crate) fn aabb_merge(a: Aabb, b: Aabb) -> Aabb {
    let level = super::simd_level();
    dispatch!(level, simd => aabb_merge_simd(simd, a, b))
}

#[cfg(test)]
#[inline(always)]
fn aabb_overlaps_simd<S: Simd>(simd: S, a: &Aabb, b: &Aabb) -> bool {
    // Dummy 4th lane is 0 vs 0 so it never rejects a finite overlap.
    let a_min = f32x4::from_slice(simd, &[a.min[0], a.min[1], a.min[2], 0.0]);
    let a_max = f32x4::from_slice(simd, &[a.max[0], a.max[1], a.max[2], 0.0]);
    let b_min = f32x4::from_slice(simd, &[b.min[0], b.min[1], b.min[2], 0.0]);
    let b_max = f32x4::from_slice(simd, &[b.max[0], b.max[1], b.max[2], 0.0]);
    // Match scalar `<=` / `>=` (false when either side is NaN).
    let le = a_min.simd_le(b_max);
    let ge = a_max.simd_ge(b_min);
    (le & ge).all_true()
}

#[inline(always)]
fn aabb_merge_simd<S: Simd>(simd: S, a: Aabb, b: Aabb) -> Aabb {
    let a_min = f32x4::from_slice(simd, &[a.min[0], a.min[1], a.min[2], 0.0]);
    let a_max = f32x4::from_slice(simd, &[a.max[0], a.max[1], a.max[2], 0.0]);
    let b_min = f32x4::from_slice(simd, &[b.min[0], b.min[1], b.min[2], 0.0]);
    let b_max = f32x4::from_slice(simd, &[b.max[0], b.max[1], b.max[2], 0.0]);
    let min = a_min.min_precise(b_min);
    let max = a_max.max_precise(b_max);
    let mut min_a = [0.0f32; 4];
    let mut max_a = [0.0f32; 4];
    min.store_slice(&mut min_a);
    max.store_slice(&mut max_a);
    Aabb {
        min: [min_a[0], min_a[1], min_a[2]],
        max: [max_a[0], max_a[1], max_a[2]],
    }
}
