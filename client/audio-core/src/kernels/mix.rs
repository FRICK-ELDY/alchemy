//! Per-peer mix accumulate (ramped L/R gains) and master volume.

use crate::mixer::MAX_INPUT_ABS;

/// Accumulate one peer into stereo outs. Returns the saturating count of non-finite inputs.
pub fn mix_peer_accumulate(
    samples: &[f32],
    start_l: f32,
    start_r: f32,
    step_l: f32,
    step_r: f32,
    out_l: &mut [f32],
    out_r: &mut [f32],
) -> u32 {
    #[cfg(feature = "simd")]
    {
        simd_mix_peer_accumulate(samples, start_l, start_r, step_l, step_r, out_l, out_r)
    }
    #[cfg(not(feature = "simd"))]
    {
        mix_peer_accumulate_scalar(samples, start_l, start_r, step_l, step_r, out_l, out_r)
    }
}

/// Scalar reference for [`mix_peer_accumulate`].
#[cfg(any(test, not(feature = "simd")))]
pub fn mix_peer_accumulate_scalar(
    samples: &[f32],
    start_l: f32,
    start_r: f32,
    step_l: f32,
    step_r: f32,
    out_l: &mut [f32],
    out_r: &mut [f32],
) -> u32 {
    let n = samples.len().min(out_l.len()).min(out_r.len());
    let mut nonfinite = 0u32;
    for i in 0..n {
        // Closed form matches the SIMD ramp (`start + (i+1)*step`) and avoids iterated drift.
        let gl = start_l + ((i + 1) as f32) * step_l;
        let gr = start_r + ((i + 1) as f32) * step_r;
        let s = samples[i];
        let x = if s.is_finite() {
            s.clamp(-MAX_INPUT_ABS, MAX_INPUT_ABS)
        } else {
            nonfinite = nonfinite.saturating_add(1);
            0.0
        };
        out_l[i] += x * gl;
        out_r[i] += x * gr;
    }
    nonfinite
}

/// Multiply stereo outs by a (already sanitized) master gain.
pub fn apply_master(master: f32, out_l: &mut [f32], out_r: &mut [f32]) {
    #[cfg(feature = "simd")]
    {
        simd_apply_master(master, out_l, out_r);
    }
    #[cfg(not(feature = "simd"))]
    {
        apply_master_scalar(master, out_l, out_r);
    }
}

/// Scalar reference for [`apply_master`].
#[cfg(any(test, not(feature = "simd")))]
pub fn apply_master_scalar(master: f32, out_l: &mut [f32], out_r: &mut [f32]) {
    let n = out_l.len().min(out_r.len());
    for i in 0..n {
        out_l[i] *= master;
        out_r[i] *= master;
    }
}

#[cfg(feature = "simd")]
fn simd_apply_master(master: f32, out_l: &mut [f32], out_r: &mut [f32]) {
    use fearless_simd::dispatch;
    let level = super::simd_level();
    dispatch!(level, simd => apply_master_simd(simd, master, out_l, out_r));
}

#[cfg(feature = "simd")]
struct MixPeerArgs<'a> {
    samples: &'a [f32],
    start_l: f32,
    start_r: f32,
    step_l: f32,
    step_r: f32,
    out_l: &'a mut [f32],
    out_r: &'a mut [f32],
}

#[cfg(feature = "simd")]
fn simd_mix_peer_accumulate(
    samples: &[f32],
    start_l: f32,
    start_r: f32,
    step_l: f32,
    step_r: f32,
    out_l: &mut [f32],
    out_r: &mut [f32],
) -> u32 {
    use fearless_simd::dispatch;
    let level = super::simd_level();
    let mut args = MixPeerArgs {
        samples,
        start_l,
        start_r,
        step_l,
        step_r,
        out_l,
        out_r,
    };
    dispatch!(level, simd => mix_peer_accumulate_simd(simd, &mut args))
}

#[cfg(feature = "simd")]
#[inline(always)]
fn mix_peer_accumulate_simd<S: fearless_simd::Simd>(simd: S, args: &mut MixPeerArgs<'_>) -> u32 {
    let samples = args.samples;
    let start_l = args.start_l;
    let start_r = args.start_r;
    let step_l = args.step_l;
    let step_r = args.step_r;
    let out_l = &mut *args.out_l;
    let out_r = &mut *args.out_r;
    use fearless_simd::f32x4;
    use fearless_simd::prelude::*;
    let n = samples.len().min(out_l.len()).min(out_r.len());
    let mut i = 0usize;
    let mut nonfinite = 0u32;
    let zero = f32x4::splat(simd, 0.0);
    let lo = f32x4::splat(simd, -MAX_INPUT_ABS);
    let hi = f32x4::splat(simd, MAX_INPUT_ABS);
    while i + 4 <= n {
        let v = f32x4::from_slice(simd, &samples[i..i + 4]);
        let finite = v.is_finite();
        nonfinite = nonfinite.saturating_add((!finite).to_bitmask().count_ones());
        let clean = finite.select(v, zero);
        let x = clean.max_precise(lo).min_precise(hi);
        let gl = f32x4::from_fn(simd, |lane| start_l + ((i + 1 + lane) as f32) * step_l);
        let gr = f32x4::from_fn(simd, |lane| start_r + ((i + 1 + lane) as f32) * step_r);
        let mut left = f32x4::from_slice(simd, &out_l[i..i + 4]);
        let mut right = f32x4::from_slice(simd, &out_r[i..i + 4]);
        left += x * gl;
        right += x * gr;
        left.store_slice(&mut out_l[i..i + 4]);
        right.store_slice(&mut out_r[i..i + 4]);
        i += 4;
    }
    while i < n {
        let gl = start_l + ((i + 1) as f32) * step_l;
        let gr = start_r + ((i + 1) as f32) * step_r;
        let s = samples[i];
        let x = if s.is_finite() {
            s.clamp(-MAX_INPUT_ABS, MAX_INPUT_ABS)
        } else {
            nonfinite = nonfinite.saturating_add(1);
            0.0
        };
        out_l[i] += x * gl;
        out_r[i] += x * gr;
        i += 1;
    }
    nonfinite
}

#[cfg(feature = "simd")]
#[inline(always)]
fn apply_master_simd<S: fearless_simd::Simd>(
    simd: S,
    master: f32,
    out_l: &mut [f32],
    out_r: &mut [f32],
) {
    use fearless_simd::f32x4;
    use fearless_simd::prelude::*;
    let n = out_l.len().min(out_r.len());
    let g = f32x4::splat(simd, master);
    let mut i = 0usize;
    while i + 4 <= n {
        let mut left = f32x4::from_slice(simd, &out_l[i..i + 4]);
        let mut right = f32x4::from_slice(simd, &out_r[i..i + 4]);
        left *= g;
        right *= g;
        left.store_slice(&mut out_l[i..i + 4]);
        right.store_slice(&mut out_r[i..i + 4]);
        i += 4;
    }
    while i < n {
        out_l[i] *= master;
        out_r[i] *= master;
        i += 1;
    }
}
