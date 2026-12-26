//! Limiter sanitize / apply-gain kernels. Sequential gain reduction stays in [`crate::limiter`].

use crate::limiter::LimitReport;

/// Replace non-finite samples with `0.0`. Returns the saturating replacement count.
pub fn sanitize_nonfinite(buf: &mut [f32]) -> u32 {
    #[cfg(feature = "simd")]
    {
        simd_sanitize_nonfinite(buf)
    }
    #[cfg(not(feature = "simd"))]
    {
        sanitize_nonfinite_scalar(buf)
    }
}

/// Scalar reference for [`sanitize_nonfinite`].
#[cfg(any(test, not(feature = "simd")))]
pub fn sanitize_nonfinite_scalar(buf: &mut [f32]) -> u32 {
    let mut n = 0u32;
    for s in buf.iter_mut() {
        if !s.is_finite() {
            *s = 0.0;
            n = n.saturating_add(1);
        }
    }
    n
}

/// Apply per-sample gains and hard-clamp to `±ceiling`. `gains.len()` must cover `buf`.
///
/// Returns whether any sample changed.
pub fn apply_gains_clamp(buf: &mut [f32], gains: &[f32], ceiling: f32) -> bool {
    #[cfg(feature = "simd")]
    {
        simd_apply_gains_clamp(buf, gains, ceiling)
    }
    #[cfg(not(feature = "simd"))]
    {
        apply_gains_clamp_scalar(buf, gains, ceiling)
    }
}

/// Scalar reference for [`apply_gains_clamp`].
#[cfg(any(test, not(feature = "simd")))]
pub fn apply_gains_clamp_scalar(buf: &mut [f32], gains: &[f32], ceiling: f32) -> bool {
    let n = buf.len().min(gains.len());
    let mut engaged = false;
    for i in 0..n {
        let x = buf[i];
        let y = (x * gains[i]).clamp(-ceiling, ceiling);
        if y != x {
            engaged = true;
        }
        buf[i] = y;
    }
    engaged
}

/// Limit a sanitized mono buffer: sequential `next_gain` plus SIMD/scalar apply.
pub fn process_sanitized_mono(
    buf: &mut [f32],
    ceiling: f32,
    mut next_gain: impl FnMut(f32) -> f32,
) -> bool {
    let n = buf.len();
    let mut engaged = false;
    let mut i = 0usize;
    // Chunk so SIMD apply sees more than one `f32x4` (gain reduction stays sequential).
    const CHUNK: usize = 64;
    while i < n {
        let m = (n - i).min(CHUNK);
        let mut gains = [0.0f32; CHUNK];
        for (k, g) in gains.iter_mut().enumerate().take(m) {
            *g = next_gain(buf[i + k].abs());
        }
        engaged |= apply_gains_clamp(&mut buf[i..i + m], &gains[..m], ceiling);
        i += m;
    }
    engaged
}

/// Limit a sanitized stereo pair with linked gain (`peak = max(|L|, |R|)`).
pub fn process_sanitized_stereo(
    left: &mut [f32],
    right: &mut [f32],
    ceiling: f32,
    mut next_gain: impl FnMut(f32) -> f32,
) -> bool {
    let n = left.len().min(right.len());
    let mut engaged = false;
    let mut i = 0usize;
    const CHUNK: usize = 64;
    while i < n {
        let m = (n - i).min(CHUNK);
        let mut gains = [0.0f32; CHUNK];
        for (k, g) in gains.iter_mut().enumerate().take(m) {
            let peak = left[i + k].abs().max(right[i + k].abs());
            *g = next_gain(peak);
        }
        engaged |= apply_gains_clamp(&mut left[i..i + m], &gains[..m], ceiling);
        engaged |= apply_gains_clamp(&mut right[i..i + m], &gains[..m], ceiling);
        i += m;
    }
    engaged
}

/// Build a [`LimitReport`] after sanitize + process.
pub fn report(nonfinite_zeroed: u32, engaged: bool) -> LimitReport {
    LimitReport {
        nonfinite_zeroed,
        engaged,
    }
}

#[cfg(feature = "simd")]
fn simd_sanitize_nonfinite(buf: &mut [f32]) -> u32 {
    use fearless_simd::dispatch;
    let level = super::simd_level();
    dispatch!(level, simd => sanitize_nonfinite_simd(simd, buf))
}

#[cfg(feature = "simd")]
fn simd_apply_gains_clamp(buf: &mut [f32], gains: &[f32], ceiling: f32) -> bool {
    use fearless_simd::dispatch;
    let level = super::simd_level();
    dispatch!(level, simd => apply_gains_clamp_simd(simd, buf, gains, ceiling))
}

#[cfg(feature = "simd")]
#[inline(always)]
fn sanitize_nonfinite_simd<S: fearless_simd::Simd>(simd: S, buf: &mut [f32]) -> u32 {
    use fearless_simd::f32x4;
    use fearless_simd::prelude::*;
    let n = buf.len();
    let mut i = 0usize;
    let mut count = 0u32;
    let zero = f32x4::splat(simd, 0.0);
    while i + 4 <= n {
        let v = f32x4::from_slice(simd, &buf[i..i + 4]);
        let finite = v.is_finite();
        count = count.saturating_add((!finite).to_bitmask().count_ones());
        finite.select(v, zero).store_slice(&mut buf[i..i + 4]);
        i += 4;
    }
    while i < n {
        if !buf[i].is_finite() {
            buf[i] = 0.0;
            count = count.saturating_add(1);
        }
        i += 1;
    }
    count
}

#[cfg(feature = "simd")]
#[inline(always)]
fn apply_gains_clamp_simd<S: fearless_simd::Simd>(
    simd: S,
    buf: &mut [f32],
    gains: &[f32],
    ceiling: f32,
) -> bool {
    use fearless_simd::f32x4;
    use fearless_simd::prelude::*;
    let n = buf.len().min(gains.len());
    let mut i = 0usize;
    let mut engaged = false;
    let lo = f32x4::splat(simd, -ceiling);
    let hi = f32x4::splat(simd, ceiling);
    while i + 4 <= n {
        let x = f32x4::from_slice(simd, &buf[i..i + 4]);
        let g = f32x4::from_slice(simd, &gains[i..i + 4]);
        let raw = x * g;
        let clamped = raw.max_precise(lo).min_precise(hi);
        // Match scalar `clamp`: NaN stays NaN; ±Inf still clamps to ±ceiling.
        let y = raw.simd_ne(raw).select(raw, clamped);
        let changed = y.simd_ne(x);
        engaged |= changed.any_true();
        y.store_slice(&mut buf[i..i + 4]);
        i += 4;
    }
    while i < n {
        let x = buf[i];
        let y = (x * gains[i]).clamp(-ceiling, ceiling);
        if y != x {
            engaged = true;
        }
        buf[i] = y;
        i += 1;
    }
    engaged
}
