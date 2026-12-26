//! Material GPU uniform contracts (R1-2 PBS; R1-3 Toon; s-1040 cross-entity ref sync).
//!
//! # Guarantees
//! - `MaterialPbsUniform` (48 bytes) and `MaterialToonUniform` (240 bytes) are `#[repr(C)]`,
//!   multiples of the 16-byte WGSL uniform stride, and match `shader.wgsl` / `shader_toon.wgsl`
//!   layouts verbatim.
//! - `sanitized()` clamps non-finite / out-of-range inputs so GGX roughness (`>= MIN_ROUGHNESS`),
//!   Toon shade blur (`>= MIN_SHADE_BLUR`), outline width (`0..=MAX_OUTLINE_WIDTH`),
//!   `base_color_factor` (`[0, 1]`), and `emissive_factor` (`[0, MAX_EMISSIVE]`) stay finite
//!   and free of division by zero or tone-map overflow.
//! - Per-entity GPU parameters are the single source of truth in [`MaterialTableGpu`]
//!   (`upload_if_dirty_with_overrides`; dynamic-offset PBS & Toon tables · S18/S24/s-1040).
//! - R1-4 / s-1040 Inspector material sync resolves cross-entity `MeshRenderer.Material` refs
//!   through [`MaterialTableCpu`] + `pending` / `draft` overlays and batched `write_buffer`
//!   uploads (no pipeline/PSO rebuild).
//!
//! # Non-guarantees
//! - Does not manage texture atlases or glTF metallic-roughness texture sampling.
//! - Does not own CRDT persistence of material props (SceneStore / host Save path).
//! - Standalone per-buffer `MaterialPbsGpu` (superseded by the dynamic table) is not provided.
//! - `MaterialToonGpu` remains a thin helper; production draw path uses [`MaterialTableGpu`].

#![forbid(unsafe_code)]

mod async_pso;
mod cpu;
mod dual_ast;
mod gpu;
mod lil_toon;
mod sync_key;
mod texture_cache;

#[allow(unused_imports)]
pub use alchemy_client_core::material::{
    MaterialPbsUniform, MaterialToonUniform, MATCAP_BLEND_ADD, MATCAP_BLEND_MULTIPLY,
    MATCAP_BLEND_SCREEN, MAX_EMISSIVE, MAX_LIGHT_LIMIT, MAX_MATCAP_INTENSITY, MAX_NORMAL_SCALE,
    MAX_OUTLINE_WIDTH, MAX_RIM_INTENSITY, MAX_RIM_POWER, MAX_SPECULAR_STRENGTH, MAX_UV_ST,
    MIN_RIM_POWER, MIN_ROUGHNESS, MIN_SHADE_BLUR, TOON_RENDER_MODE_CUTOUT, TOON_RENDER_MODE_OPAQUE,
    TOON_RENDER_MODE_TRANSPARENT,
};
#[allow(unused_imports)]
pub use async_pso::{
    compile_dual_ast_pipeline, create_dual_ast_material_bgl, validate_dual_ast_wgsl,
    wgsl_blake3_hash, AsyncPsoCacheCore, DualAstPsoCache, PsoBuildState, WgslHash, MAX_CACHED_PSOS,
    MAX_CONCURRENT_PSO_BUILDS, MAX_FAILED_PSOS, MAX_PENDING_PSO_QUEUE,
};
pub use cpu::{EntityMaterialSlot, MaterialTableCpu, MAX_MATERIAL_SLOTS};
#[allow(unused_imports)]
pub use dual_ast::DualAstShaderEntry;
#[cfg(all(test, feature = "headless-gpu-tests"))]
pub use dual_ast::{extract_dual_ast_shader_entry, resolve_dual_ast_material_instance};
#[allow(unused_imports)]
pub use gpu::{MaterialTableGpu, MaterialToonGpu};
pub use lil_toon::LilToonTextureSlots;
pub use sync_key::ToonPipelineVariant;
#[allow(unused_imports)]
pub use texture_cache::{
    decode_texture2d_rgba, wgpu_format_for_color_space, DecodedTextureRgba, DefaultTextureKind,
    GpuTextureCache, TextureCacheIndex, TextureCacheKey, TextureDecodeError,
    DEFAULT_FLAT_NORMAL_RGBA, DEFAULT_WHITE_RGBA, TEXTURE_CACHE_DEFAULT_MAX_EDGE,
    TEXTURE_CACHE_DEFAULT_MAX_ENTRIES, TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES,
};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_async_pso;
#[cfg(test)]
mod tests_dual_ast_pool;
#[cfg(test)]
mod tests_dual_ast_sync;
#[cfg(test)]
mod tests_dynamic_params;
#[cfg(test)]
mod tests_lil_toon;
#[cfg(test)]
mod tests_lil_toon_alpha_outline;
#[cfg(test)]
mod tests_lil_toon_textures;
#[cfg(test)]
mod tests_ref_sync;
#[cfg(test)]
mod tests_shader_ref;
#[cfg(test)]
mod tests_submesh_slots;
#[cfg(test)]
mod tests_texture_cache;
