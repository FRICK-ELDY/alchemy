//! Material GPU uniform contracts (R1-2 PBS; R1-3 Toon extends this module).
//!
//! # Guarantees
//! - `MaterialPbsUniform` is `#[repr(C)]`, 48 bytes (a multiple of the 16-byte WGSL uniform
//!   stride), and matches `shader.wgsl`'s `MaterialPbsUniform` layout verbatim.
//! - `MaterialPbsUniform::sanitized()` clamps non-finite / out-of-range inputs so GGX
//!   roughness never reaches zero (`>= MIN_ROUGHNESS`), `base_color_factor` stays in `[0, 1]`
//!   (energy-conserving `F0 <= 1`), and `emissive_factor` is capped (`<= MAX_EMISSIVE`) so
//!   GPU shading / tone mapping never overflows to NaN.
//! - Parameter updates go through `MaterialPbsGpu::upload()` (`queue.write_buffer` only;
//!   no pipeline/PSO rebuild).
//!
//! # Non-guarantees
//! - Does not manage texture atlases, glTF metallic-roughness texture sampling, or CRDT
//!   persistence (handled by later slices / R1-4).

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};

/// Minimum roughness clamped on CPU and GPU so GGX `alpha = roughness^2` never divides by zero.
pub const MIN_ROUGHNESS: f32 = 0.04;

/// Maximum emissive radiance per channel so HDR tone mapping never overflows to `Inf / Inf = NaN`.
pub const MAX_EMISSIVE: f32 = 1000.0;

/// Standard PBS (Cook-Torrance GGX + Lambert) material parameters (`@group(1) @binding(2)`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MaterialPbsUniform {
    /// Linear RGB base color multiplier + alpha.
    pub base_color_factor: [f32; 4],
    /// Linear RGB emissive radiance + unused `w`.
    pub emissive_factor: [f32; 4],
    /// `x` = metallic (`0..=1`), `y` = roughness (`MIN_ROUGHNESS..=1`),
    /// `z` = ambient occlusion (`0..=1`), `w` = normal scale (`>= 0`).
    pub pbr_params: [f32; 4],
}

impl Default for MaterialPbsUniform {
    fn default() -> Self {
        Self {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            emissive_factor: [0.0, 0.0, 0.0, 0.0],
            // Non-metallic, medium roughness, full AO, unit normal scale.
            pbr_params: [0.0, 0.5, 1.0, 1.0],
        }
    }
}

impl MaterialPbsUniform {
    /// Sanitize all fields so GPU PBR evaluation is finite and free of division by zero.
    pub fn sanitized(mut self) -> Self {
        for c in &mut self.base_color_factor[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.base_color_factor[3] = if self.base_color_factor[3].is_finite() {
            self.base_color_factor[3].clamp(0.0, 1.0)
        } else {
            1.0
        };

        for c in &mut self.emissive_factor[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, MAX_EMISSIVE)
            } else {
                0.0
            };
        }
        self.emissive_factor[3] = 0.0;

        let metallic = self.pbr_params[0];
        self.pbr_params[0] = if metallic.is_finite() {
            metallic.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let roughness = self.pbr_params[1];
        self.pbr_params[1] = if roughness.is_finite() {
            roughness.clamp(MIN_ROUGHNESS, 1.0)
        } else {
            0.5
        };

        let ao = self.pbr_params[2];
        self.pbr_params[2] = if ao.is_finite() {
            ao.clamp(0.0, 1.0)
        } else {
            1.0
        };

        let normal_scale = self.pbr_params[3];
        self.pbr_params[3] = if normal_scale.is_finite() {
            normal_scale.max(0.0)
        } else {
            1.0
        };

        self
    }
}

/// GPU uniform buffer holding `MaterialPbsUniform` (updated without PSO rebuild).
pub struct MaterialPbsGpu {
    pub buffer: wgpu::Buffer,
}

impl MaterialPbsGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, initial: MaterialPbsUniform) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material-pbs-uniform"),
            size: std::mem::size_of::<MaterialPbsUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let gpu = Self { buffer };
        gpu.upload(queue, initial);
        gpu
    }

    /// Upload sanitized PBS parameters to the GPU without rebuilding any pipeline.
    pub fn upload(&self, queue: &wgpu::Queue, params: MaterialPbsUniform) {
        let sanitized = params.sanitized();
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&sanitized));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_pbs_uniform_matches_wgsl_alignment_and_size() {
        assert_eq!(std::mem::size_of::<MaterialPbsUniform>(), 48);
        assert_eq!(std::mem::size_of::<MaterialPbsUniform>() % 16, 0);
        assert_eq!(
            std::mem::offset_of!(MaterialPbsUniform, base_color_factor),
            0
        );
        assert_eq!(
            std::mem::offset_of!(MaterialPbsUniform, emissive_factor),
            16
        );
        assert_eq!(std::mem::offset_of!(MaterialPbsUniform, pbr_params), 32);
    }

    #[test]
    fn material_pbs_sanitizes_zero_roughness_and_non_finite() {
        let dirty = MaterialPbsUniform {
            base_color_factor: [-1.0, f32::NAN, 5.0, 2.5],
            emissive_factor: [-0.5, f32::NEG_INFINITY, 1e20, 99.0],
            pbr_params: [1.5, 0.0, -0.2, f32::NAN],
        };
        let clean = dirty.sanitized();

        assert_eq!(clean.base_color_factor, [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(clean.emissive_factor, [0.0, 0.0, MAX_EMISSIVE, 0.0]);
        assert_eq!(clean.pbr_params[0], 1.0); // metallic clamped to 1.0
        assert_eq!(clean.pbr_params[1], MIN_ROUGHNESS); // roughness >= 0.04
        assert_eq!(clean.pbr_params[2], 0.0); // ao clamped to 0.0
        assert_eq!(clean.pbr_params[3], 1.0); // NaN normal_scale → 1.0

        // Non-finite roughness / metallic fall back safely.
        let nan_pbr = MaterialPbsUniform {
            pbr_params: [f32::NAN, f32::INFINITY, f32::NAN, -1.0],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(nan_pbr.pbr_params, [0.0, 0.5, 1.0, 0.0]);
    }
}
