//! Spatial Lens WGSL sources (x00ba / x00f8 F2).

/// Instanced 1 prim = 1 quad (foundation F2 / x00f8). Sole Lens draw path after S4.
pub const INSTANCED_PRIM_WGSL: &str = include_str!("instanced_prim.wgsl");
