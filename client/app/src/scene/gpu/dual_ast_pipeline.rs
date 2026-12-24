//! Dual-AST `@group(1)` bind group layout, per-material GPU parameter buffer / texture bind
//! group cache, and non-blocking frame synchronization with [`crate::material::DualAstPsoCache`]
//! (s-1049 / s-1050).
//!
//! Guarantees:
//! - Single fixed `@group(1)` layout (`binding 0 = sampler`, `binding 1 = DualAstParams`
//!   variable-size uniform buffer, `binding 2..=9 = 8x texture_2d<f32>`) shared by all
//!   Dual-AST generated pipelines so `PipelineLayout` is created once at startup.
//! - Unset or not-yet-resident texture slots bind the 1×1 `WhiteSrgb` fallback view.
//! - Keys `@group(1)` GPU bindings by `Material` `ComponentId` so multiple materials sharing
//!   one `ShaderRoot` hold independent parameter overrides and texture bindings.
//! - Tracks `GpuTextureCache::generation()` and uniform byte contents so dynamic parameter
//!   override changes (committed / pending / draft) update the GPU uniform buffer via
//!   `queue.write_buffer` ONLY — with zero PSO rebuilds and zero bind group recreations.

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_shared_sim::{ComponentId, MAX_SHADER_TEX_SLOTS};

use crate::material::{DefaultTextureKind, TextureCacheKey, WgslHash};

use super::init::SceneGpu;

/// Resident GPU `@group(1)` resources for one live Dual-AST `Material` component.
pub(super) struct DualAstGpuBinding {
    wgsl_hash: WgslHash,
    resident_tex_keys: [Option<TextureCacheKey>; MAX_SHADER_TEX_SLOTS],
    texture_cache_gen: u64,
    uniform_bytes_len: usize,
    uniform_bytes_hash: [u8; 32],
    uniform_buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
}

/// Create the shared `PipelineLayout` (`@group(0)` draw + `@group(1)` dual-ast + `@group(2)` lights).
pub(super) fn create_dual_ast_pipeline_layout(
    device: &wgpu::Device,
    draw_bgl: &wgpu::BindGroupLayout,
    dual_ast_bgl: &wgpu::BindGroupLayout,
    frame_lights_bgl: &wgpu::BindGroupLayout,
) -> Arc<wgpu::PipelineLayout> {
    Arc::new(
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("dual-ast-pipeline-layout"),
            bind_group_layouts: &[draw_bgl, dual_ast_bgl, frame_lights_bgl],
            push_constant_ranges: &[],
        }),
    )
}

/// Cache-validity key for a Dual-AST `@group(1)` binding (s-1049 / s-1102).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DualAstBindingCacheKey {
    pub(crate) wgsl_hash: WgslHash,
    pub(crate) resident_keys: [Option<TextureCacheKey>; MAX_SHADER_TEX_SLOTS],
    pub(crate) tex_gen: u64,
    pub(crate) uniform_len: usize,
}

/// Pure cache-validity predicate for a Dual-AST `@group(1)` binding (s-1049 / s-1102).
///
/// Returns `false` whenever `GpuTextureCache::generation()` advances, resident texture keys
/// change, WGSL hash changes, or uniform buffer length changes, triggering a bind group rebuild.
#[inline]
#[must_use]
pub(crate) fn dual_ast_binding_is_current(
    existing: &DualAstBindingCacheKey,
    next: &DualAstBindingCacheKey,
) -> bool {
    existing == next
}

impl SceneGpu {
    /// Poll finished background PSO builds, enqueue new Dual-AST shaders, and refresh per-material
    /// `@group(1)` uniform buffers / bind groups when shader structure, dynamic parameter overrides,
    /// or resident textures change.
    pub(super) fn sync_dual_ast_gpu_state(&mut self) {
        let shaders = self.material_table.cpu.dual_ast_shaders();
        let materials = self.material_table.cpu.dual_ast_materials();
        self.dual_ast_pso_cache.poll_completed();
        self.dual_ast_bindings
            .retain(|mat_cid, _| materials.contains_key(mat_cid));

        for entry in shaders.values() {
            self.dual_ast_pso_cache
                .request(entry.wgsl_hash, &entry.wgsl);
        }

        let tex_gen = self.texture_cache.generation();

        for (&mat_cid, instance) in materials {
            let Some(entry) = shaders.get(&instance.shader_root_cid) else {
                continue;
            };

            let mut resident_keys = [None; MAX_SHADER_TEX_SLOTS];
            for (slot, maybe_key) in instance.texture_keys.iter().enumerate() {
                if let Some(key) = maybe_key {
                    if self.texture_cache.contains_key(key) {
                        resident_keys[slot] = Some(*key);
                    }
                }
            }
            let uniform_hash = instance.uniform_hash;

            if let Some(existing) = self.dual_ast_bindings.get_mut(&mat_cid) {
                let existing_key = DualAstBindingCacheKey {
                    wgsl_hash: existing.wgsl_hash,
                    resident_keys: existing.resident_tex_keys,
                    tex_gen: existing.texture_cache_gen,
                    uniform_len: existing.uniform_bytes_len,
                };
                let next_key = DualAstBindingCacheKey {
                    wgsl_hash: entry.wgsl_hash,
                    resident_keys,
                    tex_gen,
                    uniform_len: instance.uniform_bytes.len(),
                };
                if dual_ast_binding_is_current(&existing_key, &next_key) {
                    if existing.uniform_bytes_hash != uniform_hash {
                        self.queue.write_buffer(
                            &existing.uniform_buffer,
                            0,
                            &instance.uniform_bytes,
                        );
                        existing.uniform_bytes_hash = uniform_hash;
                    }
                    continue;
                }
            }

            let buf_size = (instance.uniform_bytes.len().max(16)) as wgpu::BufferAddress;
            let uniform_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("dual-ast-params-uniform"),
                size: buf_size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue
                .write_buffer(&uniform_buffer, 0, &instance.uniform_bytes);

            let views: [&wgpu::TextureView; MAX_SHADER_TEX_SLOTS] = std::array::from_fn(|slot| {
                self.texture_cache
                    .view_or_default(resident_keys[slot], DefaultTextureKind::WhiteSrgb)
            });

            let mut bg_entries = Vec::with_capacity(2 + MAX_SHADER_TEX_SLOTS);
            bg_entries.push(wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Sampler(&self.base_color_sampler),
            });
            bg_entries.push(wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform_buffer.as_entire_binding(),
            });
            for (slot, view) in views.iter().enumerate() {
                bg_entries.push(wgpu::BindGroupEntry {
                    binding: (2 + slot) as u32,
                    resource: wgpu::BindingResource::TextureView(view),
                });
            }
            let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("dual-ast-material-bg"),
                layout: &self.dual_ast_material_bgl,
                entries: &bg_entries,
            });
            self.dual_ast_bindings.insert(
                mat_cid,
                DualAstGpuBinding {
                    wgsl_hash: entry.wgsl_hash,
                    resident_tex_keys: resident_keys,
                    texture_cache_gen: tex_gen,
                    uniform_bytes_len: instance.uniform_bytes.len(),
                    uniform_bytes_hash: uniform_hash,
                    uniform_buffer,
                    bind_group,
                },
            );
        }
    }

    /// Return `Some((wgsl_hash, material_cid))` only when `entity_id` references a valid Dual-AST
    /// material whose shader PSO is `Ready` AND whose `@group(1)` bind group is resident; otherwise
    /// `None` so callers keep rendering with standard PBS / lilToon fallback (s-1049 / s-1050).
    #[inline]
    pub(super) fn resolve_ready_dual_ast(&self, entity_id: u32) -> Option<(WgslHash, ComponentId)> {
        let mat_cid = self
            .material_table
            .cpu
            .resolve_entity_dual_ast_material(entity_id)?;
        self.resolve_ready_dual_ast_by_cid(mat_cid)
    }

    /// Submesh-slot variant of [`Self::resolve_ready_dual_ast`] (s-1103).
    #[inline]
    pub(super) fn resolve_ready_dual_ast_slot(
        &self,
        entity_id: u32,
        slot_idx: usize,
    ) -> Option<(WgslHash, ComponentId)> {
        let mat_cid = self
            .material_table
            .cpu
            .resolve_entity_slot_dual_ast_material(entity_id, slot_idx)?;
        self.resolve_ready_dual_ast_by_cid(mat_cid)
    }

    #[inline]
    fn resolve_ready_dual_ast_by_cid(
        &self,
        mat_cid: ComponentId,
    ) -> Option<(WgslHash, ComponentId)> {
        let instance = self.material_table.cpu.dual_ast_materials().get(&mat_cid)?;
        let entry = self
            .material_table
            .cpu
            .dual_ast_shaders()
            .get(&instance.shader_root_cid)?;
        if self
            .dual_ast_pso_cache
            .get_ready(&entry.wgsl_hash)
            .is_some()
            && self
                .dual_ast_bindings
                .get(&mat_cid)
                .is_some_and(|b| b.wgsl_hash == entry.wgsl_hash)
        {
            Some((entry.wgsl_hash, mat_cid))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s1102_generation_advance_invalidates_dual_ast_and_toon_bindings() {
        let key = TextureCacheKey::new([0x42; 32], alchemy_shared_sim::TextureColorSpace::Srgb);
        let empty_slots = [None; MAX_SHADER_TEX_SLOTS];
        let mut loaded_slots = [None; MAX_SHADER_TEX_SLOTS];
        loaded_slots[0] = Some(key);
        let hash = [0x99u8; 32];

        let gen0_empty = DualAstBindingCacheKey {
            wgsl_hash: hash,
            resident_keys: empty_slots,
            tex_gen: 0,
            uniform_len: 64,
        };
        let gen1_loaded = DualAstBindingCacheKey {
            wgsl_hash: hash,
            resident_keys: loaded_slots,
            tex_gen: 1,
            uniform_len: 64,
        };
        let gen2_loaded = DualAstBindingCacheKey {
            wgsl_hash: hash,
            resident_keys: loaded_slots,
            tex_gen: 2,
            uniform_len: 64,
        };

        // Steady frame at gen 0 stays current (no bind group rebuild).
        assert!(dual_ast_binding_is_current(&gen0_empty, &gen0_empty));
        // After GpuTextureCache::insert_decoded_rgba bumps generation 0 -> 1 and marks key resident,
        // DualAstPipeline detects the change and rebuilds its @group(1) bind group.
        assert!(!dual_ast_binding_is_current(&gen0_empty, &gen1_loaded));
        // Even with identical resident keys, generation bump alone forces refresh (e.g. clear/re-upload).
        assert!(!dual_ast_binding_is_current(&gen1_loaded, &gen2_loaded));

        // ToonBindGroupCacheIndex: before upload (not resident) -> None (1x1 fallback);
        // after upload (resident + gen 1) -> allocates new bind group and switches from fallback.
        let toon_slots = crate::material::LilToonTextureSlots {
            base_color: Some(key),
            ..Default::default()
        };
        assert_eq!(
            super::super::toon_bind_group_cache::resolve_toon_bind_group_key(
                toon_slots,
                |_| false,
                0,
                0
            ),
            None
        );
        let mut toon_cache: super::super::toon_bind_group_cache::ToonBindGroupCacheIndex<
            &'static str,
        > = super::super::toon_bind_group_cache::ToonBindGroupCacheIndex::new(8);
        let Some(k1) = super::super::toon_bind_group_cache::resolve_toon_bind_group_key(
            toon_slots,
            |k| *k == key,
            0,
            1,
        ) else {
            panic!("expected resident ToonBindGroupKey after upload");
        };
        assert_eq!(
            toon_cache.get_or_insert_with(k1, || "uploaded-tex-bg"),
            Some(&"uploaded-tex-bg")
        );
        assert_eq!(toon_cache.create_count(), 1);
    }
}
