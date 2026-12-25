//! Render-pass draw encoding for GPU-skinned avatars (s-1150, planar mirror Phase 1).
//!
//! Guarantees:
//! - Encodes Pass-A opaque/cutout and Pass-B transparent skinned draws using pre-built
//!   `(RenderMode, CullMode)` lilToon and Outline pipelines with zero per-frame allocations.
//! - When `mirrored == true`, flips `CullMode` (`Back <-> Front`) and selects the mirror
//!   outline pipeline so reflected meshes preserve correct front/back culling and silhouette.
//!
//! Non-guarantees: Pose/palette upload or uniform preparation (handled in `skinned_sync` and
//! `draw_prepare::skinned`).

use super::super::init::SceneGpu;
use super::super::mirror::invert_cull_mode;
use super::super::toon_pipeline::toon_pipeline_variant_index;
use super::super::uniform_pool::PreparedTransparentDraw;

impl SceneGpu {
    /// Encode Pass-A opaque/cutout skinned avatar draws and outlines (s-1150).
    pub(in crate::scene::gpu) fn encode_opaque_skinned_draws<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        uniform_bg: &'a wgpu::BindGroup,
        mirrored: bool,
    ) {
        for draw in &self.draw_cache.skinned_draws {
            let Some(avatar) = self.skinned_avatars.get(&draw.entity_id) else {
                continue;
            };
            let Some(gpu_mesh) = self.skinned_meshes.get(avatar.mesh_key.as_ref()) else {
                continue;
            };
            let Some(sub) = gpu_mesh.submeshes.get(draw.submesh_idx) else {
                continue;
            };
            let toon_bg = if draw.entity_is_toon {
                draw.toon_bg_key
                    .and_then(|k| self.toon_bg_cache.get(&k))
                    .unwrap_or(&self.toon_default_bg)
            } else {
                &self.toon_default_bg
            };
            let mut variant = draw.toon_variant;
            if mirrored {
                variant.cull_mode = invert_cull_mode(variant.cull_mode);
            }
            pass.set_bind_group(0, uniform_bg, &[draw.uniform_offset]);
            pass.set_bind_group(3, &gpu_mesh.skinning_bg, &[draw.params_offset]);
            pass.set_pipeline(if draw.entity_is_toon {
                &self.skinned_pipelines.toon_pipelines[toon_pipeline_variant_index(variant)]
            } else {
                &self.skinned_pipelines.pbs_pipeline
            });
            pass.set_bind_group(
                1,
                if draw.entity_is_toon {
                    toon_bg
                } else {
                    sub.base_color_bg.as_ref().unwrap_or(&self.default_white_bg)
                },
                &[draw.mat_offset],
            );
            pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
            pass.set_index_buffer(gpu_mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            let index_range = sub.index_offset..(sub.index_offset + sub.index_count);
            pass.draw_indexed(index_range.clone(), 0, 0..1);
            if draw.draw_outline {
                let outline_offset = if draw.entity_is_toon {
                    draw.mat_offset
                } else {
                    0
                };
                pass.set_bind_group(1, toon_bg, &[outline_offset]);
                pass.set_pipeline(if mirrored {
                    &self.skinned_pipelines.toon_outline_mirror_pipeline
                } else {
                    &self.skinned_pipelines.toon_outline_pipeline
                });
                pass.draw_indexed(index_range, 0, 0..1);
            }
        }
    }

    /// Encode one Pass-B transparent skinned avatar draw (back-face outline before body · s-1150).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::scene::gpu) fn encode_transparent_skinned_draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        uniform_bg: &'a wgpu::BindGroup,
        mirrored: bool,
        entity_id: u32,
        submesh_idx: usize,
        params_offset: u32,
        draw: &PreparedTransparentDraw,
    ) {
        let Some(avatar) = self.skinned_avatars.get(&entity_id) else {
            return;
        };
        let Some(gpu_mesh) = self.skinned_meshes.get(avatar.mesh_key.as_ref()) else {
            return;
        };
        let Some(sub) = gpu_mesh.submeshes.get(submesh_idx) else {
            return;
        };
        let bg = draw
            .toon_bg_key
            .and_then(|k| self.toon_bg_cache.get(&k))
            .unwrap_or(&self.toon_default_bg);
        let mut variant = draw.toon_variant;
        if mirrored {
            variant.cull_mode = invert_cull_mode(variant.cull_mode);
        }
        let index_range = sub.index_offset..(sub.index_offset + sub.index_count);
        pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
        pass.set_index_buffer(gpu_mesh.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_bind_group(0, uniform_bg, &[draw.uniform_offset]);
        pass.set_bind_group(1, bg, &[draw.mat_offset]);
        pass.set_bind_group(3, &gpu_mesh.skinning_bg, &[params_offset]);
        if draw.draw_outline {
            pass.set_pipeline(if mirrored {
                &self
                    .skinned_pipelines
                    .toon_outline_transparent_mirror_pipeline
            } else {
                &self.skinned_pipelines.toon_outline_transparent_pipeline
            });
            pass.draw_indexed(index_range.clone(), 0, 0..1);
        }
        pass.set_pipeline(
            &self.skinned_pipelines.toon_pipelines[toon_pipeline_variant_index(variant)],
        );
        pass.draw_indexed(index_range, 0, 0..1);
    }
}
