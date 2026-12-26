//! Hot-path DSP kernels (mixer accumulate, limiter sanitize/clamp, distance batch).
//!
//! # Guarantees
//! - Scalar implementations are the reference (`*_scalar`).
//! - With feature `simd`, public entry points dispatch to portable `fearless_simd` kernels
//!   that match the scalar reference within a few ULP on finite inputs, including remainder
//!   tails. `NaN` / `±Inf` samples are treated as `0` before arithmetic.
//! - No heap allocation, locks, or I/O. Loads/stores use `from_slice` / `store_slice`
//!   (never an unaligned transmute of `&[f32]`).
//! - Float clamps use `min_precise` / `max_precise` on the SIMD path.
//!
//! # Non-guarantees
//! - Bit-identical results across ISAs; FMA contraction is not used so mul+add match scalar.
//! - Hearing safety; digital sample values only.

pub mod distance;
pub mod limit;
pub mod mix;

#[cfg(test)]
mod microbench;
#[cfg(test)]
mod parity_tests;

#[cfg(feature = "simd")]
pub(crate) fn simd_level() -> fearless_simd::Level {
    static LEVEL: std::sync::OnceLock<fearless_simd::Level> = std::sync::OnceLock::new();
    *LEVEL.get_or_init(fearless_simd::Level::new)
}
