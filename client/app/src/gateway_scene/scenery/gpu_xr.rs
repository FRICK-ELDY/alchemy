//! Stereo-eye GPU synchronization for optional garden scenery (`gateway_scene/scenery/`, s-995).
//!
//! Guarantees:
//! - Applies bounded scenery staging chunks once per frame (`first_eye == true`) and updates
//!   per-eye MVP / particle uniforms for each stereo eye without reallocating GPU buffers.
//! - Uses the caller-supplied stage-fixed eye `view_proj` so distant silhouettes and dawn
//!   particles match Left/Right stereo parallax identically.
//!
//! Non-guarantees:
//! - Desktop fixed-camera chunked re-projection (see `scenery/gpu.rs`).

#![forbid(unsafe_code)]

use glam::Mat4;

use super::super::gpu::GardenDrawUniform;
use super::frame::GardenSceneryFrame;
use super::gpu::{GardenSceneryGpu, ParticlePassUniform};
use super::quality::{GardenSceneryMode, MAX_DISTANT_OBJECTS, MAX_PARTICLES};
use super::staging::PARTICLE_GPU_STRIDE_BYTES;

impl GardenSceneryGpu {
    /// Synchronize optional scenery GPU buffers for one stereo eye in OpenXR.
    ///
    /// Pass `first_eye = true` for Eye 0 (applies staged sky/distant/particle chunk uploads)
    /// and `first_eye = false` for Eye 1 (re-projects already-staged distant objects and
    /// particle pass uniform for the right eye's `view_proj`).
    pub(crate) fn sync_stereo_eye(
        &mut self,
        queue: &wgpu::Queue,
        view_proj: Mat4,
        aspect: f32,
        scenery: &GardenSceneryFrame<'_>,
        first_eye: bool,
    ) {
        if first_eye {
            if scenery.reset_gpu_scenery
                || scenery.mode == GardenSceneryMode::MinimalStatic
                || self.last_generation != Some(scenery.generation)
            {
                self.distant_objects = [None; MAX_DISTANT_OBJECTS];
                self.distant_count = 0;
                self.last_distant_vp_key = None;
                self.distant_refresh_cursor = None;
                self.particle_count = 0;
                self.last_generation = Some(scenery.generation);
            }

            if self.last_sky_params != Some(scenery.sky) {
                queue.write_buffer(
                    &self.sky_uniform_buffer,
                    0,
                    bytemuck::bytes_of(&scenery.sky),
                );
                self.last_sky_params = Some(scenery.sky);
            }

            if scenery.mode == GardenSceneryMode::MinimalStatic {
                return;
            }

            let upload_start = scenery.distant_upload_start;
            for (offset, obj) in scenery.distant_upload.iter().enumerate() {
                let slot = upload_start + offset;
                if slot >= MAX_DISTANT_OBJECTS {
                    break;
                }
                self.distant_objects[slot] = Some(*obj);
            }
            self.distant_count = scenery.distant_draw_count.min(MAX_DISTANT_OBJECTS);

            if !scenery.particles_upload.is_empty() {
                let start = scenery.particles_upload_start.min(MAX_PARTICLES);
                let avail = MAX_PARTICLES.saturating_sub(start);
                let count = scenery.particles_upload.len().min(avail);
                if count > 0 {
                    let byte_offset = (start * PARTICLE_GPU_STRIDE_BYTES) as u64;
                    queue.write_buffer(
                        &self.particle_instance_buffer,
                        byte_offset,
                        bytemuck::cast_slice(&scenery.particles_upload[..count]),
                    );
                }
            }
            self.particle_count = scenery.particle_draw_count.min(MAX_PARTICLES);
        }

        if scenery.mode == GardenSceneryMode::MinimalStatic {
            return;
        }

        // Update all active distant object MVPs for this eye's stereo view_proj.
        let stride = self.distant_uniform_stride as usize;
        for i in 0..self.distant_count {
            let Some(obj) = self.distant_objects[i] else {
                continue;
            };
            let uniform = GardenDrawUniform::from_object(view_proj * obj.model_matrix(), &obj);
            queue.write_buffer(
                &self.distant_uniform_buffer,
                (i * stride) as u64,
                bytemuck::bytes_of(&uniform),
            );
        }

        if self.particle_count > 0 {
            let safe_aspect = if aspect.is_finite() && aspect > 0.05 {
                aspect.clamp(0.25, 8.0)
            } else {
                1.0
            };
            let pu = ParticlePassUniform {
                view_proj: view_proj.to_cols_array_2d(),
                time_sec: scenery.time_sec,
                opacity_scale: 1.0,
                inv_aspect: 1.0 / safe_aspect,
                _pad1: 0.0,
            };
            queue.write_buffer(&self.particle_uniform_buffer, 0, bytemuck::bytes_of(&pu));
        }
    }
}
