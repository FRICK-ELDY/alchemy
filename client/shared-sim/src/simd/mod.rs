//! Portable SIMD helpers for spatial AABB merge (s-1096).
//!
//! # Guarantees
//! - Callers keep `#![forbid(unsafe_code)]`; this module uses only the safe `fearless_simd` API.
//! - Loads use stack arrays + `from_slice` (no unaligned transmute of external buffers).
//! - AABB merge uses `min_precise` / `max_precise`.
//! - wasm32 without simd128 uses the crate scalar fallback.
//!
//! # Non-guarantees
//! - Cross-ISA bit-identical `f32` results.
//! - Production AABB overlap SIMD (single-pair dispatch was slower than scalar on x86-64).
//! - AVBD / XPBD integration SIMD (Vec3 AoS gather was slower than scalar on x86-64 release).

mod aabb;

pub(crate) use aabb::aabb_merge;

#[cfg(test)]
mod tests;

pub(crate) fn simd_level() -> fearless_simd::Level {
    static LEVEL: std::sync::OnceLock<fearless_simd::Level> = std::sync::OnceLock::new();
    *LEVEL.get_or_init(fearless_simd::Level::new)
}
