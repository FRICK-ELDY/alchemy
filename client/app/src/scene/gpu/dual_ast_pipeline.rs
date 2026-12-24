//! Dual-AST `@group(1)` bind group layout, per-shader GPU parameter buffer / texture bind
//! group cache, and non-blocking frame synchronization with [`crate::material::DualAstPsoCache`]
//! (s-1049).
//!
//! Guarantees:
//! - Single fixed `@group(1)` layout (`binding 0 = sampler`, `binding 1 = DualAstParams`
//!   variable-size uniform buffer, `binding 2..=9 = 8x texture_2d<f32>`) shared by all
//!   Dual-AST generated pipelines so `PipelineLayout` is created once at startup.
//! - Unset or not-yet-resident texture slots bind the 1×1 `WhiteSrgb` fallback view.
//! - Tracks `GpuTextureCache::generation()` and uniform byte contents so parameter default
//!   changes update the GPU uniform buffer via `write_buffer` without rebuilding PSOs or bind
//!   groups, while texture cache resets cleanly rebuild bind groups.
//!
//! Non-guarantees:
//! - Per-material dynamic parameter overrides (see s-1050).

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_shared_sim::{ComponentId, MAX_SHADER_TEX_SLOTS};

use crate::material::{DefaultTextureKind, TextureCacheKey, WgslHash};

use super::init::SceneGpu;

/// Resident GPU `@group(1)` resources for one live Dual-AST `ShaderRoot` component.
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

impl SceneGpu {
    /// Poll finished background PSO builds, enqueue new Dual-AST shaders, and refresh `@group(1)`
    /// uniform buffers / bind groups when shader structure, defaults, or resident textures change.
    pub(super) fn sync_dual_ast_gpu_state(&mut self) {
        let shaders = self.material_table.cpu.dual_ast_shaders();
        self.dual_ast_pso_cache.poll_completed();
        self.dual_ast_bindings
            .retain(|cid, _| shaders.contains_key(cid));

        let tex_gen = self.texture_cache.generation();

        for (&shader_cid, entry) in shaders {
            self.dual_ast_pso_cache
                .request(entry.wgsl_hash, &entry.wgsl);

            let mut resident_keys = [None; MAX_SHADER_TEX_SLOTS];
            for (slot, maybe_key) in entry.texture_keys.iter().enumerate() {
                if let Some(key) = maybe_key {
                    if self.texture_cache.contains_key(key) {
                        resident_keys[slot] = Some(*key);
                    }
                }
            }
            let uniform_hash = entry.default_uniform_hash;

            if let Some(existing) = self.dual_ast_bindings.get_mut(&shader_cid) {
                let layout_and_textures_match = existing.wgsl_hash == entry.wgsl_hash
                    && existing.resident_tex_keys == resident_keys
                    && existing.texture_cache_gen == tex_gen
                    && existing.uniform_bytes_len == entry.default_uniform_bytes.len();
                if layout_and_textures_match {
                    if existing.uniform_bytes_hash != uniform_hash {
                        self.queue.write_buffer(
                            &existing.uniform_buffer,
                            0,
                            &entry.default_uniform_bytes,
                        );
                        existing.uniform_bytes_hash = uniform_hash;
                    }
                    continue;
                }
            }

            let buf_size = (entry.default_uniform_bytes.len().max(16)) as wgpu::BufferAddress;
            let uniform_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("dual-ast-params-uniform"),
                size: buf_size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue
                .write_buffer(&uniform_buffer, 0, &entry.default_uniform_bytes);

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
                shader_cid,
                DualAstGpuBinding {
                    wgsl_hash: entry.wgsl_hash,
                    resident_tex_keys: resident_keys,
                    texture_cache_gen: tex_gen,
                    uniform_bytes_len: entry.default_uniform_bytes.len(),
                    uniform_bytes_hash: uniform_hash,
                    uniform_buffer,
                    bind_group,
                },
            );
        }
    }

    /// Return `Some((wgsl_hash, shader_root_cid))` only when `entity_id` references a valid Dual-AST
    /// `ShaderRoot` whose PSO is `Ready` AND whose `@group(1)` bind group is resident; otherwise
    /// `None` so callers keep rendering with standard PBS / lilToon fallback (s-1049).
    #[inline]
    pub(super) fn resolve_ready_dual_ast(&self, entity_id: u32) -> Option<(WgslHash, ComponentId)> {
        let shader_cid = self
            .material_table
            .cpu
            .resolve_entity_dual_ast_root(entity_id)?;
        let entry = self
            .material_table
            .cpu
            .dual_ast_shaders()
            .get(&shader_cid)?;
        if self
            .dual_ast_pso_cache
            .get_ready(&entry.wgsl_hash)
            .is_some()
            && self
                .dual_ast_bindings
                .get(&shader_cid)
                .is_some_and(|b| b.wgsl_hash == entry.wgsl_hash)
        {
            Some((entry.wgsl_hash, shader_cid))
        } else {
            None
        }
    }
}
