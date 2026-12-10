//! Material GPU uniform contracts (R1-2 PBS; R1-3 Toon extends this module).
//!
//! # Guarantees
//! - `MaterialPbsUniform` (48 bytes) and `MaterialToonUniform` (112 bytes) are `#[repr(C)]`,
//!   multiples of the 16-byte WGSL uniform stride, and match `shader.wgsl` / `shader_toon.wgsl`
//!   layouts verbatim.
//! - `sanitized()` clamps non-finite / out-of-range inputs so GGX roughness (`>= MIN_ROUGHNESS`),
//!   Toon shade blur (`>= MIN_SHADE_BLUR`), outline width (`0..=MAX_OUTLINE_WIDTH`),
//!   `base_color_factor` (`[0, 1]`), and `emissive_factor` (`[0, MAX_EMISSIVE]`) stay finite
//!   and free of division by zero or tone-map overflow.
//! - Parameter updates go through `MaterialPbsGpu::upload()` / `MaterialToonGpu::upload()`
//!   (`queue.write_buffer` only; no pipeline/PSO rebuild).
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

/// Minimum Toon shadow transition blur width so `smoothstep` edge never degenerates.
pub const MIN_SHADE_BLUR: f32 = 0.001;

/// Maximum world-space outline extrusion width in meters.
pub const MAX_OUTLINE_WIDTH: f32 = 0.25;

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

/// Standard Toon (lilToon core) material parameters (`@group(1) @binding(2)` in `shader_toon.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MaterialToonUniform {
    /// Linear RGB base color multiplier + alpha.
    pub base_color_factor: [f32; 4],
    /// `xyz` = 1st shade tint (Linear RGB), `w` = shade strength (`0..=1`).
    pub shade_color: [f32; 4],
    /// `xyz` = Fresnel rim color (Linear RGB), `w` = rim power (`0.5..=32.0`).
    pub rim_color: [f32; 4],
    /// `xyz` = Linear RGB emissive radiance, `w` = unused (`0.0`).
    pub emissive_factor: [f32; 4],
    /// `xyz` = outline color (Linear RGB), `w` = outline extrusion width in meters (`0..=MAX_OUTLINE_WIDTH`).
    pub outline_color: [f32; 4],
    /// `x` = shade border (`-1..=1`), `y` = shade blur (`MIN_SHADE_BLUR..=1`),
    /// `z` = rim intensity (`0..=4`), `w` = MatCap intensity (`0..=2`).
    pub toon_params: [f32; 4],
    /// `xyz` = MatCap tint (Linear RGB), `w` = unused (`0.0`).
    pub matcap_color: [f32; 4],
}

impl Default for MaterialToonUniform {
    fn default() -> Self {
        Self {
            base_color_factor: [1.0, 1.0, 1.0, 1.0],
            shade_color: [0.65, 0.62, 0.72, 1.0],
            rim_color: [1.0, 1.0, 1.0, 4.0],
            emissive_factor: [0.0, 0.0, 0.0, 0.0],
            outline_color: [0.08, 0.06, 0.09, 0.005],
            toon_params: [0.0, 0.08, 0.35, 0.0],
            matcap_color: [1.0, 1.0, 1.0, 0.0],
        }
    }
}

impl MaterialToonUniform {
    /// Sanitize all fields so GPU Toon shading and outline extrusion stay finite and bounded.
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

        for c in &mut self.shade_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                0.65
            };
        }
        self.shade_color[3] = if self.shade_color[3].is_finite() {
            self.shade_color[3].clamp(0.0, 1.0)
        } else {
            1.0
        };

        for c in &mut self.rim_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.rim_color[3] = if self.rim_color[3].is_finite() {
            self.rim_color[3].clamp(0.5, 32.0)
        } else {
            4.0
        };

        for c in &mut self.emissive_factor[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, MAX_EMISSIVE)
            } else {
                0.0
            };
        }
        self.emissive_factor[3] = 0.0;

        for c in &mut self.outline_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                0.08
            };
        }
        self.outline_color[3] = if self.outline_color[3].is_finite() {
            self.outline_color[3].clamp(0.0, MAX_OUTLINE_WIDTH)
        } else {
            0.0
        };

        self.toon_params[0] = if self.toon_params[0].is_finite() {
            self.toon_params[0].clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.toon_params[1] = if self.toon_params[1].is_finite() {
            self.toon_params[1].clamp(MIN_SHADE_BLUR, 1.0)
        } else {
            0.08
        };
        self.toon_params[2] = if self.toon_params[2].is_finite() {
            self.toon_params[2].clamp(0.0, 4.0)
        } else {
            0.0
        };
        self.toon_params[3] = if self.toon_params[3].is_finite() {
            self.toon_params[3].clamp(0.0, 2.0)
        } else {
            0.0
        };

        for c in &mut self.matcap_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.matcap_color[3] = 0.0;

        self
    }
}

/// GPU uniform buffer holding `MaterialToonUniform` (updated without PSO rebuild).
pub struct MaterialToonGpu {
    pub buffer: wgpu::Buffer,
}

impl MaterialToonGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, initial: MaterialToonUniform) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("material-toon-uniform"),
            size: std::mem::size_of::<MaterialToonUniform>() as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let gpu = Self { buffer };
        gpu.upload(queue, initial);
        gpu
    }

    /// Upload sanitized Toon parameters to the GPU without rebuilding any pipeline.
    #[allow(dead_code)] // Consumed by R1-4 Inspector/Material sync.
    pub fn upload(&self, queue: &wgpu::Queue, params: MaterialToonUniform) {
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

    #[test]
    fn material_toon_uniform_matches_wgsl_alignment_and_size() {
        assert_eq!(std::mem::size_of::<MaterialToonUniform>(), 112);
        assert_eq!(std::mem::size_of::<MaterialToonUniform>() % 16, 0);
        assert_eq!(
            std::mem::offset_of!(MaterialToonUniform, base_color_factor),
            0
        );
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, shade_color), 16);
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, rim_color), 32);
        assert_eq!(
            std::mem::offset_of!(MaterialToonUniform, emissive_factor),
            48
        );
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, outline_color), 64);
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, toon_params), 80);
        assert_eq!(std::mem::offset_of!(MaterialToonUniform, matcap_color), 96);
    }

    #[test]
    fn material_toon_sanitizes_boundaries_and_non_finite() {
        let dirty = MaterialToonUniform {
            base_color_factor: [-1.0, f32::NAN, 3.0, 2.0],
            shade_color: [2.0, -0.5, f32::INFINITY, -1.0],
            rim_color: [-0.2, 5.0, f32::NAN, 0.0],
            emissive_factor: [-1.0, 1e12, f32::NAN, 42.0],
            outline_color: [2.0, -1.0, f32::NEG_INFINITY, 10.0],
            toon_params: [-5.0, 0.0, 99.0, -1.0],
            matcap_color: [f32::NAN, 2.0, -1.0, 7.0],
        };
        let clean = dirty.sanitized();

        assert_eq!(clean.base_color_factor, [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(clean.shade_color, [1.0, 0.0, 0.65, 0.0]);
        assert_eq!(clean.rim_color, [0.0, 1.0, 1.0, 0.5]);
        assert_eq!(clean.emissive_factor, [0.0, MAX_EMISSIVE, 0.0, 0.0]);
        assert_eq!(clean.outline_color, [1.0, 0.0, 0.08, MAX_OUTLINE_WIDTH]);
        assert_eq!(clean.toon_params, [-1.0, MIN_SHADE_BLUR, 4.0, 0.0]);
        assert_eq!(clean.matcap_color, [1.0, 1.0, 0.0, 0.0]);

        // Non-finite fallbacks for all w / toon_params channels.
        let nan_toon = MaterialToonUniform {
            base_color_factor: [1.0, 1.0, 1.0, f32::NAN],
            shade_color: [0.5, 0.5, 0.5, f32::INFINITY],
            rim_color: [1.0, 1.0, 1.0, f32::NAN],
            outline_color: [0.1, 0.1, 0.1, f32::NEG_INFINITY],
            toon_params: [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(nan_toon.base_color_factor[3], 1.0);
        assert_eq!(nan_toon.shade_color[3], 1.0);
        assert_eq!(nan_toon.rim_color[3], 4.0);
        assert_eq!(nan_toon.outline_color[3], 0.0);
        assert_eq!(nan_toon.toon_params, [0.0, 0.08, 0.0, 0.0]);
    }
}
