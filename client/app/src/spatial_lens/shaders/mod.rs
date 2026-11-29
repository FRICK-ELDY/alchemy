//! Spatial Lens WGSL sources (x00ba / x00f8 S1).

/// Legacy panel-quad Uber-SDF (pixel prim loop). Kept until F2 S4 deletes it.
pub const UBER_SDF_WGSL: &str = include_str!("uber_sdf.wgsl");

/// Instanced 1 prim = 1 quad (foundation F2 / x00f8 S1). Lens draw path.
pub const INSTANCED_PRIM_WGSL: &str = include_str!("instanced_prim.wgsl");
