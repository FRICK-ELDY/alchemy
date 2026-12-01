//! Spatial Lens WGSL sources (x00ba / x00f8 F2 / x0104 F5.2).

use std::sync::OnceLock;

use alchemy_ui_text::direct_number_uv_array_wgsl;

const INSTANCED_PRIM_WGSL_SRC: &str = include_str!("instanced_prim.wgsl");
const DIRECT_NUMBER_UV_MARKER: &str = "// __DIRECT_NUMBER_UV_ARRAY__";

/// Instanced 1 prim = 1 quad (foundation F2 / x00f8). Sole Lens draw path after S4.
///
/// DirectNumber digit UVs are spliced from ATM2 metrics (tight blit), not CELL±PAD.
pub fn instanced_prim_wgsl() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            assert!(
                INSTANCED_PRIM_WGSL_SRC.contains(DIRECT_NUMBER_UV_MARKER),
                "instanced_prim.wgsl missing DirectNumber UV marker"
            );
            INSTANCED_PRIM_WGSL_SRC.replace(DIRECT_NUMBER_UV_MARKER, &direct_number_uv_array_wgsl())
        })
        .as_str()
}

/// LOD1 textured plate (x0104).
pub fn lod1_plate_wgsl() -> &'static str {
    include_str!("lod1_plate.wgsl")
}

/// Mip downsample blit (x0104).
pub fn mip_blit_wgsl() -> &'static str {
    include_str!("mip_blit.wgsl")
}
