//! Alchemy UI text — bundled Tier-1 atlases + T1 shaper (foundation F2.5 / x00f9).
//!
//! # Guarantees
//! - [`DefaultShaper`] implements [`alchemy_ui_core::TextShaper`] for the bundled font chain.
//! - [`select_atlas`] chooses MSDF vs raster from on-screen px / script.
//! - Resident MSDF 512² + raster 512² (ASCII printable + icons) are `include_bytes!` baked.
//! - No font file I/O / fdsm / threads at runtime (`wasm32` safe).
//!
//! # Non-guarantees
//! - CJK glyph coverage / dynamic LRU atlas (→ T2 / UF).
//! - Full OpenType shaping / Bidi (`rustybuzz` — human approval).
//! - Pixel-identical Desktop snap (→ F3).

#![forbid(unsafe_code)]

mod atlas;
mod chain;
mod icon;
mod layout;
mod line_break;
mod shaper;

pub use atlas::{
    atlas_aa_half_wgsl_const, atlas_ascii_base_wgsl_const, atlas_cell_wgsl_const,
    atlas_grid_wgsl_const, atlas_pad_wgsl_const, atlas_size_wgsl_const, baseline_from_line_bottom_em,
    direct_number_char, direct_number_code_uv, direct_number_uv_array_wgsl, glyph_payload,
    metrics_for, msdf_atlas_rgba, raster_atlas_rgba, select_atlas, uv_for_ascii, uv_for_icon,
    uv_for_slot, AtlasKind, GlyphMetrics, ATLAS_SIZE, ASCII_BASE, CELL, CELL_PAD, FLAG_RASTER,
    GRID, MSDF_AA_HALF_WIDTH, MSDF_AA_HALF_WIDTH_WGSL, RASTER_PX_THRESHOLD,
};
pub use chain::{FontChain, BUNDLED_DEFAULT, CJK_FALLBACK_RESERVED};
pub use icon::IconId;
pub use layout::{layout_ascii_glyphs, measure_ascii_width, LaidOutGlyph, LayoutAscii};
pub use line_break::{is_line_end_kinsoku, is_line_start_kinsoku, wrap_lines};
pub use shaper::{
    flags_for_size, push_shaped_glyphs, DefaultShaper, GlyphQuad, ShapedGlyphBlit,
};
