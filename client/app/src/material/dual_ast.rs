//! CPU-side Dual-AST `ShaderRoot` extraction and per-material dynamic parameter override
//! packing into 16-byte uniform bytes and resolved texture slot keys (s-1049 / s-1050).
//!
//! Guarantees:
//! - Extracts only valid `ShaderRoot` graphs via [`alchemy_shared_sim::ShaderGraph::from_scene_store`]
//!   and [`alchemy_shared_sim::emit_wgsl`]; invalid, cyclic, over-budget, or `SurfaceOut`-less
//!   graphs fail closed to `None` so callers keep rendering with standard PBS / lilToon fallback.
//! - Resolves each material's [`MaterialDynamicParams`] overrides against the shader's
//!   [`ShaderParamSchema`] and [`ShaderUniformLayout`]: unknown keys are ignored fail-closed,
//!   missing or type-mismatched keys fall back to shader defaults, and `Texture2D` refs are
//!   re-validated under `ComponentRole::Texture`.
//!
//! Non-guarantees:
//! - GPU PSO compilation or bind group caching (see [`super::async_pso`] and `scene::gpu`).

#![forbid(unsafe_code)]

use alchemy_shared_sim::{
    emit_wgsl, resolve_component_ref_by_role, resolve_dual_ast_texture_refs, texture_2d_asset_view,
    ComponentId, ComponentRole, MaterialDynamicParams, SceneStore, ShaderGraph, ShaderParamSchema,
    ShaderUniformLayout, MAX_SHADER_TEX_SLOTS,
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
    /// Canonical parameter metadata table declared by this `ShaderRoot`.
    pub param_schema: ShaderParamSchema,
    /// Verified 16-byte aligned `@group(1)` parameter uniform layout.
    pub layout: ShaderUniformLayout,
    /// Pre-packed little-endian default uniform bytes (`len == layout.total_size`).
    pub default_uniform_bytes: Vec<u8>,
    /// Pre-computed BLAKE3 hash of [`Self::default_uniform_bytes`] for zero-hash steady-frame checks.
    pub default_uniform_hash: [u8; 32],
    /// Resolved default `Texture2D` cache keys for slots `0..MAX_SHADER_TEX_SLOTS`.
    pub texture_keys: [Option<TextureCacheKey>; MAX_SHADER_TEX_SLOTS],
}

/// Per-material resolved Dual-AST uniform bytes and texture slot keys (s-1050).
#[derive(Clone, Debug, PartialEq)]
pub struct DualAstMaterialInstance {
    /// Referenced valid `ShaderRoot` `ComponentId`.
    pub shader_root_cid: ComponentId,
    /// Packed little-endian uniform bytes (`len == entry.layout.total_size`) with overrides applied.
    pub uniform_bytes: Vec<u8>,
    /// Pre-computed BLAKE3 hash of [`Self::uniform_bytes`] for GPU `write_buffer` dirty checks.
    pub uniform_hash: [u8; 32],
    /// Resolved `Texture2D` cache keys for slots `0..MAX_SHADER_TEX_SLOTS` with overrides applied.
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
        texture_keys[slot] = resolve_texture_key(scene, tex.default_texture_ref);
    }

    Some(DualAstShaderEntry {
        wgsl_hash,
        wgsl: emitted.wgsl,
        param_schema: graph.param_schema,
        layout: emitted.layout,
        default_uniform_bytes,
        default_uniform_hash,
        texture_keys,
    })
}

/// Resolve per-material dynamic parameter overrides against `entry` into a GPU-ready
/// [`DualAstMaterialInstance`] without altering `entry.wgsl_hash` (PSO rebuild count = 0 · s-1050).
#[must_use]
pub fn resolve_dual_ast_material_instance(
    scene: &SceneStore,
    shader_root_cid: ComponentId,
    entry: &DualAstShaderEntry,
    overrides: &MaterialDynamicParams,
) -> DualAstMaterialInstance {
    if overrides.is_empty() {
        return DualAstMaterialInstance {
            shader_root_cid,
            uniform_bytes: entry.default_uniform_bytes.clone(),
            uniform_hash: entry.default_uniform_hash,
            texture_keys: entry.texture_keys,
        };
    }

    let uniform_bytes = entry.layout.pack_with_overrides(overrides);
    let uniform_hash = *blake3::hash(&uniform_bytes).as_bytes();
    let resolved_refs = resolve_dual_ast_texture_refs(&entry.param_schema, overrides);
    let mut texture_keys = [None; MAX_SHADER_TEX_SLOTS];
    for (slot, &tex_ref) in resolved_refs.iter().enumerate() {
        if tex_ref != 0 {
            texture_keys[slot] = resolve_texture_key(scene, tex_ref);
        }
    }

    DualAstMaterialInstance {
        shader_root_cid,
        uniform_bytes,
        uniform_hash,
        texture_keys,
    }
}

#[inline]
fn resolve_texture_key(scene: &SceneStore, tex_ref: ComponentId) -> Option<TextureCacheKey> {
    let tex_cid = resolve_component_ref_by_role(scene, Some(ComponentRole::Texture), tex_ref)?;
    let view = texture_2d_asset_view(scene, tex_cid)?;
    Some(TextureCacheKey::new(view.blake3, view.color_space))
}

/// Callback used by [`resolve_shader_root_mode`] to read 4-tier resolved `ShaderRoot` fields.
pub(super) type ShaderFieldResolver<'a> = dyn Fn(u32, u64, Option<&alchemy_shared_sim::FieldSpec>) -> Option<alchemy_shared_sim::PropValue>
    + 'a;

/// Resolve a `ComponentRef` pointing to a live v1 `ShaderRoot` component and return
/// `(shader_root_cid, ShaderMode)`, or `None` (fail-closed) if unset/invalid.
pub(super) fn resolve_shader_root_mode(
    scene: &SceneStore,
    shader_ref: u64,
    resolve_field: &ShaderFieldResolver<'_>,
) -> Option<(u64, alchemy_shared_sim::ShaderMode)> {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        lookup_field_spec, ComponentKind, PropValue, ShaderMode, SHADER_ROOT_SCHEMA_VERSION_V1,
    };
    if shader_ref == 0 {
        return None;
    }
    let shader_cid = resolve_component_ref_by_role(scene, Some(ComponentRole::Shader), shader_ref)?;
    let shader_rec = scene.component(shader_cid)?;
    if shader_rec.kind != ComponentKind::ShaderRoot {
        return None;
    }
    let spec_ver = lookup_field_spec(edit_field_id::SHADER_ROOT_SCHEMA_VERSION);
    let Some(PropValue::U32(schema_ver)) = resolve_field(shader_rec.owner, shader_cid, spec_ver)
    else {
        return None;
    };
    if schema_ver != SHADER_ROOT_SCHEMA_VERSION_V1 {
        return None;
    }
    let spec_mode = lookup_field_spec(edit_field_id::SHADER_ROOT_MODE);
    let Some(PropValue::U32(mode_raw)) = resolve_field(shader_rec.owner, shader_cid, spec_mode)
    else {
        return None;
    };
    ShaderMode::from_u32(mode_raw).map(|m| (shader_cid, m))
}

/// Register a `Material` component's Dual-AST shader entry and resolved per-material
/// instance (s-1050) into the CPU material table's Dual-AST maps.
#[allow(clippy::too_many_arguments)]
pub(super) fn register_dual_ast_material(
    dual_ast_shaders: &mut std::collections::HashMap<u64, DualAstShaderEntry>,
    dual_ast_materials: &mut std::collections::HashMap<u64, DualAstMaterialInstance>,
    entity_dual_ast: &mut std::collections::HashMap<u32, u64>,
    scene: &SceneStore,
    entity_id: u32,
    mat_cid: u64,
    shader_root_cid: u64,
    overrides: &MaterialDynamicParams,
) {
    if let std::collections::hash_map::Entry::Vacant(e) = dual_ast_shaders.entry(shader_root_cid) {
        if let Some(entry) = extract_dual_ast_shader_entry(scene, shader_root_cid) {
            e.insert(entry);
        }
    }
    let Some(entry) = dual_ast_shaders.get(&shader_root_cid) else {
        return;
    };
    dual_ast_materials.entry(mat_cid).or_insert_with(|| {
        resolve_dual_ast_material_instance(scene, shader_root_cid, entry, overrides)
    });
    entity_dual_ast.insert(entity_id, mat_cid);
}
