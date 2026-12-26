//! Batch Euclidean distances (listener → peers) and inverse-distance attenuation.

use crate::spatial::SpatialConfig;

/// Write `||peers[i] - listener||` into `out[i]`. Non-finite inputs become `+Inf`.
///
/// Processes `min(peers.len(), out.len())` entries. Extra `out` slots are left unchanged.
pub fn distances_batch(listener: [f32; 3], peers: &[[f32; 3]], out: &mut [f32]) {
    // Production stays scalar: AoS gather SIMD was slower than scalar on x86-64 release.
    distances_batch_scalar(listener, peers, out);
}

/// Scalar reference for [`distances_batch`].
pub fn distances_batch_scalar(listener: [f32; 3], peers: &[[f32; 3]], out: &mut [f32]) {
    let n = peers.len().min(out.len());
    let finite_l = listener[0].is_finite() && listener[1].is_finite() && listener[2].is_finite();
    for i in 0..n {
        let p = peers[i];
        if !finite_l || !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            out[i] = f32::INFINITY;
            continue;
        }
        let dx = p[0] - listener[0];
        let dy = p[1] - listener[1];
        let dz = p[2] - listener[2];
        out[i] = (dx * dx + dy * dy + dz * dz).sqrt();
    }
}

/// Inverse-distance + far-edge fade used by [`crate::spatial::spatialize`], for a batch of ranges.
pub fn attenuate_distances(cfg: &SpatialConfig, distances: &[f32], out_gains: &mut [f32]) {
    let n = distances.len().min(out_gains.len());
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
    let fade_start = max_d * 0.8;
    for i in 0..n {
        let d = distances[i];
        if !d.is_finite() {
            out_gains[i] = 0.0;
            continue;
        }
        let base = if d <= ref_d {
            1.0
        } else {
            (ref_d / d).powf(rolloff)
        };
        let edge = if d >= max_d {
            0.0
        } else if d <= fade_start {
            1.0
        } else {
            let t = ((d - fade_start) / (max_d - fade_start)).clamp(0.0, 1.0);
            1.0 - t * t * (3.0 - 2.0 * t)
        };
        out_gains[i] = (base * edge).clamp(0.0, 1.0);
    }
}

/// SIMD batch distances kept for parity tests (not used on the production path).
#[cfg(all(test, feature = "simd"))]
pub(crate) fn distances_batch_simd_for_test(
    listener: [f32; 3],
    peers: &[[f32; 3]],
    out: &mut [f32],
) {
    simd_distances_batch(listener, peers, out);
}

#[cfg(all(test, feature = "simd"))]
fn simd_distances_batch(listener: [f32; 3], peers: &[[f32; 3]], out: &mut [f32]) {
    use fearless_simd::dispatch;
    let level = super::simd_level();
    dispatch!(level, simd => distances_batch_simd(simd, listener, peers, out));
}

#[cfg(all(test, feature = "simd"))]
#[inline(always)]
fn distances_batch_simd<S: fearless_simd::Simd>(
    simd: S,
    listener: [f32; 3],
    peers: &[[f32; 3]],
    out: &mut [f32],
) {
    use fearless_simd::f32x4;
    use fearless_simd::prelude::*;
    let n = peers.len().min(out.len());
    let finite_l = listener[0].is_finite() && listener[1].is_finite() && listener[2].is_finite();
    if !finite_l {
        for slot in out.iter_mut().take(n) {
            *slot = f32::INFINITY;
        }
        return;
    }
    let lx = f32x4::splat(simd, listener[0]);
    let ly = f32x4::splat(simd, listener[1]);
    let lz = f32x4::splat(simd, listener[2]);
    let mut i = 0usize;
    while i + 4 <= n {
        let mut px = [0.0f32; 4];
        let mut py = [0.0f32; 4];
        let mut pz = [0.0f32; 4];
        let mut finite = [true; 4];
        for lane in 0..4 {
            let p = peers[i + lane];
            px[lane] = p[0];
            py[lane] = p[1];
            pz[lane] = p[2];
            finite[lane] = p[0].is_finite() && p[1].is_finite() && p[2].is_finite();
        }
        let dx = f32x4::from_slice(simd, &px) - lx;
        let dy = f32x4::from_slice(simd, &py) - ly;
        let dz = f32x4::from_slice(simd, &pz) - lz;
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        dist.store_slice(&mut out[i..i + 4]);
        for lane in 0..4 {
            if !finite[lane] {
                out[i + lane] = f32::INFINITY;
            }
        }
        i += 4;
    }
    distances_batch_scalar(listener, &peers[i..n], &mut out[i..n]);
}
