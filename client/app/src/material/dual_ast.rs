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
//! - Slot allocation / recycle of CPU entries (see [`super::cpu`] Dual-AST `SlotPool` storage).

#![forbid(unsafe_code)]

use alchemy_shared_sim::{
    emit_wgsl, resolve_component_ref_by_role, resolve_dual_ast_texture_refs, texture_2d_asset_view,
    ComponentId, ComponentRole, MaterialDynamicParams, SceneStore, ShaderGraph, ShaderParamSchema,
    ShaderUniformLayout, MAX_SHADER_TEX_SLOTS,
};

use super::async_pso::{wgsl_blake3_hash, WgslHash};
use super::texture_cache::TextureCacheKey;

impl DualAstShaderEntry {
    /// Vacant recycled slot: empty heap buffers, capacity filled on first live insert.
    pub(super) fn empty_slot() -> Self {
        Self {
            wgsl_hash: [0; 32],
            wgsl: String::new(),
            param_schema: ShaderParamSchema::default(),
            layout: ShaderUniformLayout {
                fields: Vec::new(),
                total_size: 16,
            },
            default_uniform_bytes: Vec::new(),
            default_uniform_hash: [0; 32],
            texture_keys: [None; MAX_SHADER_TEX_SLOTS],
        }
    }

    /// Drop live contents while retaining `wgsl` / `default_uniform_bytes` (and schema/layout) capacity.
    pub(super) fn recycle_reset(&mut self) {
        self.wgsl.clear();
        self.default_uniform_bytes.clear();
        self.param_schema.params.clear();
        self.param_schema.textures.clear();
        self.layout.fields.clear();
    }
}

impl DualAstMaterialInstance {
    /// Vacant recycled slot: empty uniform buffer, capacity filled on first live insert.
    pub(super) fn empty_slot() -> Self {
        Self {
            shader_root_cid: 0,
            uniform_bytes: Vec::new(),
            uniform_hash: [0; 32],
            texture_keys: [None; MAX_SHADER_TEX_SLOTS],
        }
    }

    /// Drop live contents while retaining `uniform_bytes` capacity.
    pub(super) fn recycle_reset(&mut self) {
        self.uniform_bytes.clear();
    }
}

fn assign_string_keep_capacity(dst: &mut String, src: String) {
    if dst.capacity() >= src.len() {
        dst.clear();
        dst.push_str(&src);
    } else {
        *dst = src;
    }
}

fn assign_bytes_keep_capacity(dst: &mut Vec<u8>, src: Vec<u8>) {
    if dst.capacity() >= src.len() {
        dst.clear();
        dst.extend_from_slice(&src);
    } else {
        *dst = src;
    }
}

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
// 公開API (s-1093): 本番テーブルは fill_shader_slot を使い、headless GPU テストが本関数を呼ぶ
#[cfg_attr(not(all(test, feature = "headless-gpu-tests")), allow(dead_code))]
#[must_use]
pub fn extract_dual_ast_shader_entry(
    scene: &SceneStore,
    shader_root_cid: ComponentId,
) -> Option<DualAstShaderEntry> {
    let mut entry = DualAstShaderEntry::empty_slot();
    fill_shader_slot(scene, shader_root_cid, &mut entry).then_some(entry)
}

/// Write a validated Dual-AST shader artifact into `slot`, reusing retained heap capacity.
pub(super) fn fill_shader_slot(
    scene: &SceneStore,
    shader_root_cid: ComponentId,
    slot: &mut DualAstShaderEntry,
) -> bool {
    let Some(graph) = ShaderGraph::from_scene_store(scene, shader_root_cid) else {
        return false;
    };
    let Ok(emitted) = emit_wgsl(&graph) else {
        return false;
    };
    slot.wgsl_hash = wgsl_blake3_hash(&emitted.wgsl);
    assign_string_keep_capacity(&mut slot.wgsl, emitted.wgsl);
    slot.param_schema.params.clear();
    slot.param_schema.params.extend(graph.param_schema.params);
    slot.param_schema.textures.clear();
    slot.param_schema
        .textures
        .extend(graph.param_schema.textures);
    slot.layout.fields.clear();
    slot.layout.fields.extend(emitted.layout.fields);
    slot.layout.total_size = emitted.layout.total_size;
    assign_bytes_keep_capacity(
        &mut slot.default_uniform_bytes,
        slot.layout.pack_default_bytes(),
    );
    slot.default_uniform_hash = *blake3::hash(&slot.default_uniform_bytes).as_bytes();
    slot.texture_keys = [None; MAX_SHADER_TEX_SLOTS];
    for tex in &slot.param_schema.textures {
        let tex_slot = tex.tex_slot as usize;
        if tex_slot >= MAX_SHADER_TEX_SLOTS || tex.default_texture_ref == 0 {
            continue;
        }
        slot.texture_keys[tex_slot] = resolve_texture_key(scene, tex.default_texture_ref);
    }
    true
}

/// Resolve per-material dynamic parameter overrides against `entry` into a GPU-ready
/// [`DualAstMaterialInstance`] without altering `entry.wgsl_hash` (PSO rebuild count = 0 · s-1050).
// 公開API (s-1093): 本番テーブルは fill_material_slot を使い、headless GPU テストが本関数を呼ぶ
#[cfg_attr(not(all(test, feature = "headless-gpu-tests")), allow(dead_code))]
#[must_use]
pub fn resolve_dual_ast_material_instance(
    scene: &SceneStore,
    shader_root_cid: ComponentId,
    entry: &DualAstShaderEntry,
    overrides: &MaterialDynamicParams,
) -> DualAstMaterialInstance {
    let mut instance = DualAstMaterialInstance::empty_slot();
    fill_material_slot(scene, shader_root_cid, entry, overrides, &mut instance);
    instance
}

/// Write resolved Dual-AST uniform bytes into `slot`, reusing retained heap capacity.
pub(super) fn fill_material_slot(
    scene: &SceneStore,
    shader_root_cid: ComponentId,
    entry: &DualAstShaderEntry,
    overrides: &MaterialDynamicParams,
    slot: &mut DualAstMaterialInstance,
) {
    slot.shader_root_cid = shader_root_cid;
    if overrides.is_empty() {
        slot.uniform_bytes.clear();
        slot.uniform_bytes
            .extend_from_slice(&entry.default_uniform_bytes);
        slot.uniform_hash = entry.default_uniform_hash;
        slot.texture_keys = entry.texture_keys;
        return;
    }

    assign_bytes_keep_capacity(
        &mut slot.uniform_bytes,
        entry.layout.pack_with_overrides(overrides),
    );
    slot.uniform_hash = *blake3::hash(&slot.uniform_bytes).as_bytes();
    let resolved_refs = resolve_dual_ast_texture_refs(&entry.param_schema, overrides);
    slot.texture_keys = [None; MAX_SHADER_TEX_SLOTS];
    for (tex_slot, &tex_ref) in resolved_refs.iter().enumerate() {
        if tex_ref != 0 {
            slot.texture_keys[tex_slot] = resolve_texture_key(scene, tex_ref);
        }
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
