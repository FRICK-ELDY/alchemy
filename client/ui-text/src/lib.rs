//! Alchemy UI text — bundled Tier-1 atlases + T1 shaper (foundation F2.5 / x00f9).
//! Optional Tier-2 CJK dynamic atlas behind feature `tier2` (x00fe / T2).
//!
//! # Scope (keep narrow)
//! This crate owns **fonts, shaping, glyph/icon atlas UVs, and line break** only.
//! Theme colors, corner radii, buttons, badges, list rows, and Dash page layout live in
//! `alchemy-ui-core` / `system_ui` — do not grow design-system widgets here.
//!
//! # Guarantees
//! - [`DefaultShaper`] implements [`alchemy_ui_core::TextShaper`] for the bundled font chain.
//! - [`select_atlas`] chooses MSDF vs raster from on-screen px / script.
//! - Resident MSDF 512² + raster 512² (ASCII printable + icons) are `include_bytes!` baked.
//! - Without `tier2`: no font file I/O / fdsm / threads at runtime (`wasm32` safe).
//! - With `tier2`: client-bundled OFL CJK + cosmic-text / etagere LRU (native Dash);
//!   frame-pin so mid-pack eviction cannot rewrite already-emitted UVs.
//!
//! # Non-guarantees
//! - Bidi; world-distributed default TTF; UF user fonts.
//! - XR OS IME candidate bridge completion (E2-1 follow-up).
//! - UI chrome semantics (Theme / UiBuilder components).

#![forbid(unsafe_code)]

mod atlas;
mod chain;
mod icon;
mod layout;
mod line_break;
mod shaper;
#[cfg(feature = "tier2")]
mod tier2;

pub use atlas::{
    atlas_aa_half_wgsl_const, atlas_ascii_base_wgsl_const, atlas_cell_wgsl_const,
    atlas_grid_wgsl_const, atlas_pad_wgsl_const, atlas_size_wgsl_const,
    baseline_from_line_bottom_em, direct_number_char, direct_number_code_uv,
    direct_number_uv_array_wgsl, glyph_payload, metrics_for, msdf_atlas_rgba, raster_atlas_rgba,
    select_atlas, uv_for_ascii, uv_for_icon, uv_for_slot, AtlasKind, GlyphMetrics, ASCII_BASE,
    ATLAS_SIZE, CELL, CELL_PAD, FLAG_RASTER, GRID, MSDF_AA_HALF_WIDTH, MSDF_AA_HALF_WIDTH_WGSL,
    RASTER_PX_THRESHOLD,
};
pub use chain::{FontChain, BUNDLED_DEFAULT, CJK_FALLBACK_RESERVED};
pub use icon::IconId;
pub use layout::{
    align_in_rect, layout_ascii_glyphs, measure_ascii_width, measure_line, Align, LaidOutGlyph,
    LayoutAscii, LineMetrics,
};
pub use line_break::{is_line_end_kinsoku, is_line_start_kinsoku, wrap_lines};
pub use shaper::{flags_for_size, push_shaped_glyphs, DefaultShaper, GlyphQuad, ShapedGlyphBlit};
#[cfg(feature = "tier2")]
pub use tier2::{
    Tier2Atlas, Tier2DirtyRect, Tier2GlyphQuad, Tier2Layout, FLAG_TIER2, FLAG_TIER2_DASH,
    FLAG_TIER2_DASH_RASTER, FLAG_TIER2_RASTER, TIER2_ATLAS_SIZE,
};
