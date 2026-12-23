//! `(blake3, color_space)`-keyed GPU texture cache protected by [`AssetDecodeBudget`] (s-1042).
//!
//! # Guarantees
//! - Every encoded texture payload is gated by [`AssetDecodeBudget`] (input bytes, pre-decode PNG
//!   header dimensions & pixel count, expanded byte ceiling, and post-decode dimension match)
//!   before RGBA upload; over-budget or corrupt payloads fail closed without panicking.
//! - Cache keys include `(blake3, color_space)` so the same blob sampled as `sRGB` and `Linear`
//!   never aliases formats (`Rgba8UnormSrgb` vs `Rgba8Unorm`).
//! - Resident entries are bounded by both entry count and cumulative RGBA8 VRAM bytes with
//!   deterministic LRU eviction (`TextureCacheIndex`).
//! - Unset, missing, over-budget, or corrupt textures fall back safely to pre-allocated 1×1
//!   default textures: white (`sRGB` / `Linear`) and flat tangent-space normal
//!   (`[128, 128, 255, 255]`, `Linear`).
//!
//! # Non-guarantees
//! - Direct HTTP fetching from external URLs, mipmap generation, or BC7/KTX2 transcoding.
//! - `LilToonMaterial` bind group wiring (deferred to s-1044).

mod decode;
mod gpu;
mod index;

pub use decode::{
    decode_texture2d_rgba, wgpu_format_for_color_space, DecodedTextureRgba, DefaultTextureKind,
    TextureCacheKey, TextureDecodeError, DEFAULT_FLAT_NORMAL_RGBA, DEFAULT_WHITE_RGBA,
    TEXTURE_CACHE_DEFAULT_MAX_EDGE, TEXTURE_CACHE_DEFAULT_MAX_ENTRIES,
    TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES,
};
pub use gpu::GpuTextureCache;
pub use index::TextureCacheIndex;
