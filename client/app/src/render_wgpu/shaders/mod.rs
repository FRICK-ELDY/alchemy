//! WGSL sources for `SimArena` `SimFace` interpolate (s-1122).

/// `SimArena` `SimFace` interpolate compute kernel (layout = `SimFaceRow` / `GpuEpochRow`).
pub const INTERP_WGSL: &str = include_str!("interp.wgsl");
