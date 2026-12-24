//! CPU-side Dual-AST `ShaderRoot` extraction into emitted WGSL, BLAKE3 cache key,
//! 16-byte default uniform bytes, and default texture slot keys (s-1049).
//!
//! Guarantees:
//! - Extracts only valid `ShaderRoot` graphs via [`alchemy_shared_sim::ShaderGraph::from_scene_store`]
//!   and [`alchemy_shared_sim::emit_wgsl`]; invalid, cyclic, over-budget, or `SurfaceOut`-less
//!   graphs fail closed to `None` so callers keep rendering with standard PBS / lilToon fallback.
//! - Resolves each declared `ParamTexture`'s `default_texture_ref` fail-closed under
//!   `ComponentRole::Texture`.
//!
//! Non-guarantees:
//! - GPU PSO compilation or bind group caching (see [`super::async_pso`] and `scene::gpu`).
//! - Per-material dynamic parameter overrides (see s-1050).

#![forbid(unsafe_code)]

use alchemy_shared_sim::{
    emit_wgsl, resolve_component_ref_by_role, texture_2d_asset_view, ComponentId, ComponentRole,
    SceneStore, ShaderGraph, ShaderUniformLayout, MAX_SHADER_TEX_SLOTS,
};

use super::async_pso::{wgsl_blake3_hash, WgslHash};
use super::texture_cache::TextureCacheKey;

/// Emitted Dual-AST shader artifact cached per live `ShaderRoot` in [`super::MaterialTableCpu`].
#[derive(Clone, Debug, PartialEq)]
pub struct DualAstShaderEntry {
    /// BLAKE3 hash of [`Self::wgsl`] used as the async PSO cache key.
    pub wgsl_hash: WgslHash,
    /// Validated deterministic WGSL source.
    pub wgsl: String,
    /// Verified 16-byte aligned `@group(1)` parameter uniform layout.
    pub layout: ShaderUniformLayout,
    /// Pre-packed little-endian default uniform bytes (`len == layout.total_size`).
    pub default_uniform_bytes: Vec<u8>,
    /// Pre-computed BLAKE3 hash of [`Self::default_uniform_bytes`] for zero-hash steady-frame checks.
    pub default_uniform_hash: [u8; 32],
    /// Resolved default `Texture2D` cache keys for slots `0..MAX_SHADER_TEX_SLOTS`.
    pub texture_keys: [Option<TextureCacheKey>; MAX_SHADER_TEX_SLOTS],
}

/// Extract and emit a [`DualAstShaderEntry`] for `shader_root_cid`, failing closed to `None`
/// on any validation, cycle, budget, or codegen error.
#[must_use]
pub fn extract_dual_ast_shader_entry(
    scene: &SceneStore,
    shader_root_cid: ComponentId,
) -> Option<DualAstShaderEntry> {
    let graph = ShaderGraph::from_scene_store(scene, shader_root_cid)?;
    let emitted = emit_wgsl(&graph).ok()?;
    let wgsl_hash = wgsl_blake3_hash(&emitted.wgsl);
    let default_uniform_bytes = emitted.layout.pack_default_bytes();
    let default_uniform_hash = *blake3::hash(&default_uniform_bytes).as_bytes();

    let mut texture_keys = [None; MAX_SHADER_TEX_SLOTS];
    for tex in &graph.param_schema.textures {
        let slot = tex.tex_slot as usize;
        if slot >= MAX_SHADER_TEX_SLOTS || tex.default_texture_ref == 0 {
            continue;
        }
        if let Some(tex_cid) = resolve_component_ref_by_role(
            scene,
            Some(ComponentRole::Texture),
            tex.default_texture_ref,
        ) {
            if let Some(view) = texture_2d_asset_view(scene, tex_cid) {
                texture_keys[slot] = Some(TextureCacheKey::new(view.blake3, view.color_space));
            }
        }
    }

    Some(DualAstShaderEntry {
        wgsl_hash,
        wgsl: emitted.wgsl,
        layout: emitted.layout,
        default_uniform_bytes,
        default_uniform_hash,
        texture_keys,
    })
}
