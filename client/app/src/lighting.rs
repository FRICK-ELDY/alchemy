//! `FrameLights` GPU contract & zero-allocation CPU packer (R1-1).
//!
//! Guarantees:
//! - Unified `@group(2)` layout (`WorldLightsUniform` + `PunctualLight` storage array) shared by
//!   standard PBS (R1-2), standard Toon (R1-3), and future Dual-AST shaders (R5).
//! - Fixed-capacity `[GpuPunctualLight; MAX_PUNCTUAL_LIGHTS]` avoids per-frame heap allocation.
//! - Deterministic truncation when more than `MAX_PUNCTUAL_LIGHTS` punctual lights are submitted.
//! - `#[repr(C)]` layouts match WGSL std140/std430 16-byte alignment (verified by unit tests).
//!
//! Non-guarantees:
//! - Shadow maps / CSM (R2), Lightmap / LightProbe SH / ReflectionProbe (R3),
//!   Clustered Forward culling (R4), or Scene Store / Inspector sync (R1-4).

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};

/// Maximum punctual (Point / Spot) lights evaluated in the R1 forward loop.
pub const MAX_PUNCTUAL_LIGHTS: usize = 32;

#[allow(dead_code)] // Consumed by R1-4 WorldLighting ambient mode selector.
pub const AMBIENT_MODE_FLAT: u32 = 0;
pub const AMBIENT_MODE_HEMISPHERE: u32 = 1;

pub const LIGHT_KIND_POINT: f32 = 0.0;
#[allow(dead_code)] // Consumed by R1-4 Spot light authoring & tests.
pub const LIGHT_KIND_SPOT: f32 = 1.0;

/// Global world lighting uniform (`@group(2) @binding(0)` · 96 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct WorldLightsUniform {
    /// Linear RGB sky ambient color (`w` unused).
    pub ambient_sky: [f32; 4],
    /// Linear RGB equator ambient color (`w` unused).
    pub ambient_equator: [f32; 4],
    /// Linear RGB ground ambient color (`w` unused).
    pub ambient_ground: [f32; 4],
    /// Unit vector pointing toward the primary directional light (`w` unused).
    pub dir_direction: [f32; 4],
    /// Linear RGB directional color (`xyz`) and intensity (`w >= 0`).
    pub dir_color_intensity: [f32; 4],
    /// `[ambient_mode, punctual_count, 0, 0]`.
    pub params: [u32; 4],
}

impl Default for WorldLightsUniform {
    fn default() -> Self {
        let dir = glam::Vec3::new(0.45, 0.85, 0.35).normalize();
        Self {
            ambient_sky: [0.35, 0.38, 0.44, 0.0],
            ambient_equator: [0.26, 0.27, 0.30, 0.0],
            ambient_ground: [0.16, 0.15, 0.14, 0.0],
            dir_direction: [dir.x, dir.y, dir.z, 0.0],
            dir_color_intensity: [1.0, 0.98, 0.94, 1.15],
            params: [AMBIENT_MODE_HEMISPHERE, 0, 0, 0],
        }
    }
}

impl WorldLightsUniform {
    /// Sanitize non-finite / negative fields so GPU shading never produces NaN.
    #[allow(dead_code)] // Consumed by R1-4 WorldLighting sync.
    pub fn sanitized(mut self) -> Self {
        for arr in [
            &mut self.ambient_sky,
            &mut self.ambient_equator,
            &mut self.ambient_ground,
            &mut self.dir_color_intensity,
        ] {
            for v in arr.iter_mut() {
                if !v.is_finite() || *v < 0.0 {
                    *v = 0.0;
                }
            }
        }
        let d = glam::Vec3::new(
            self.dir_direction[0],
            self.dir_direction[1],
            self.dir_direction[2],
        );
        let len2 = d.length_squared();
        let d_norm = if d.is_finite() && len2.is_finite() && len2 >= 1e-12 {
            d / len2.sqrt()
        } else {
            glam::Vec3::Y
        };
        self.dir_direction = [d_norm.x, d_norm.y, d_norm.z, 0.0];
        self
    }
}

/// One Point or Spot light in the `@group(2) @binding(1)` storage buffer (64 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuPunctualLight {
    /// World position (`xyz`) and attenuation range (`w > 0`).
    pub pos_range: [f32; 4],
    /// Linear RGB color (`xyz`) and intensity (`w >= 0`).
    pub color_intensity: [f32; 4],
    /// Unit spot emit direction (`xyz`) and `cos(inner_cone)` (`w`).
    pub dir_inner_cos: [f32; 4],
    /// `[kind (0=Point, 1=Spot), cos(outer_cone), shadow_index (-1=none), 0]`.
    pub params: [f32; 4],
}

impl Default for GpuPunctualLight {
    fn default() -> Self {
        Self {
            pos_range: [0.0, 0.0, 0.0, 1.0],
            color_intensity: [0.0, 0.0, 0.0, 0.0],
            dir_inner_cos: [0.0, -1.0, 0.0, 1.0],
            params: [LIGHT_KIND_POINT, 1.0, -1.0, 0.0],
        }
    }
}

impl GpuPunctualLight {
    /// Sanitize non-finite / out-of-range fields so GPU shading never produces NaN.
    pub fn sanitized(mut self) -> Self {
        for v in &mut self.pos_range {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
        self.pos_range[3] = self.pos_range[3].max(1e-3);

        for v in &mut self.color_intensity {
            if !v.is_finite() || *v < 0.0 {
                *v = 0.0;
            }
        }

        let d = glam::Vec3::new(
            self.dir_inner_cos[0],
            self.dir_inner_cos[1],
            self.dir_inner_cos[2],
        );
        let len2 = d.length_squared();
        let d_norm = if d.is_finite() && len2.is_finite() && len2 >= 1e-12 {
            d / len2.sqrt()
        } else {
            glam::Vec3::NEG_Y
        };
        let inner = if self.dir_inner_cos[3].is_finite() {
            self.dir_inner_cos[3].clamp(-1.0, 1.0)
        } else {
            1.0
        };
        self.dir_inner_cos = [d_norm.x, d_norm.y, d_norm.z, inner];

        let kind = if self.params[0].is_finite() && self.params[0] >= 0.5 {
            LIGHT_KIND_SPOT
        } else {
            LIGHT_KIND_POINT
        };
        let outer = if self.params[1].is_finite() {
            self.params[1].clamp(-1.0, inner)
        } else {
            inner
        };
        let shadow = if self.params[2].is_finite() {
            self.params[2]
        } else {
            -1.0
        };
        self.params = [kind, outer, shadow, 0.0];
        self
    }
}

/// Zero-allocation CPU-side packer for `FrameLights`.
pub struct FrameLightsPacker {
    world: WorldLightsUniform,
    punctual: [GpuPunctualLight; MAX_PUNCTUAL_LIGHTS],
    count: usize,
}

impl FrameLightsPacker {
    pub fn new_default() -> Self {
        Self {
            world: WorldLightsUniform::default(),
            punctual: [GpuPunctualLight::default(); MAX_PUNCTUAL_LIGHTS],
            count: 0,
        }
    }

    /// Reset punctual light count for the next frame (zero allocation).
    #[allow(dead_code)] // Consumed by R1-4 dynamic light sync.
    pub fn reset_punctual(&mut self) {
        self.count = 0;
        self.world.params[1] = 0;
    }

    #[allow(dead_code)] // Consumed by R1-4 WorldLighting sync.
    pub fn set_world(&mut self, world: WorldLightsUniform) {
        let mut sanitized = world.sanitized();
        sanitized.params[1] = self.count as u32;
        self.world = sanitized;
    }

    /// Set primary directional light intensity (clamped to `>= 0.0`, non-finite → `0.0`).
    pub fn set_dir_intensity(&mut self, intensity: f32) {
        self.world.dir_color_intensity[3] = if intensity.is_finite() {
            intensity.max(0.0)
        } else {
            0.0
        };
    }

    /// Append one punctual light; returns `false` and truncates deterministically when full.
    pub fn push_punctual(&mut self, light: GpuPunctualLight) -> bool {
        if self.count >= MAX_PUNCTUAL_LIGHTS {
            return false;
        }
        self.punctual[self.count] = light.sanitized();
        self.count += 1;
        self.world.params[1] = self.count as u32;
        true
    }

    #[inline]
    pub fn world(&self) -> &WorldLightsUniform {
        &self.world
    }

    #[inline]
    pub fn punctual_buffer_slice(&self) -> &[GpuPunctualLight; MAX_PUNCTUAL_LIGHTS] {
        &self.punctual
    }

    #[inline]
    #[allow(dead_code)]
    pub fn punctual_count(&self) -> usize {
        self.count
    }
}

/// GPU buffers & bind group for `@group(2)` (`FrameLights`).
pub struct FrameLightsGpu {
    pub bgl: wgpu::BindGroupLayout,
    pub bind_group: wgpu::BindGroup,
    world_buffer: wgpu::Buffer,
    punctual_buffer: wgpu::Buffer,
}

impl FrameLightsGpu {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, initial: &FrameLightsPacker) -> Self {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame-lights-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let world_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame-lights-world-ubo"),
            size: std::mem::size_of::<WorldLightsUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let punctual_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame-lights-punctual-ssbo"),
            size: std::mem::size_of::<[GpuPunctualLight; MAX_PUNCTUAL_LIGHTS]>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("frame-lights-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: world_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: punctual_buffer.as_entire_binding(),
                },
            ],
        });

        let gpu = Self {
            bgl,
            bind_group,
            world_buffer,
            punctual_buffer,
        };
        gpu.upload(queue, initial);
        gpu
    }

    pub fn upload(&self, queue: &wgpu::Queue, packer: &FrameLightsPacker) {
        queue.write_buffer(&self.world_buffer, 0, bytemuck::bytes_of(packer.world()));
        let count = packer.punctual_count().min(MAX_PUNCTUAL_LIGHTS);
        if count > 0 {
            queue.write_buffer(
                &self.punctual_buffer,
                0,
                bytemuck::cast_slice(&packer.punctual_buffer_slice()[..count]),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_light_structs_match_wgsl_alignment_and_size() {
        // WorldLightsUniform: 6 × vec4 (96 bytes), 4-byte Rust align, 16-byte field offsets.
        assert_eq!(std::mem::size_of::<WorldLightsUniform>(), 96);
        assert_eq!(std::mem::offset_of!(WorldLightsUniform, ambient_sky), 0);
        assert_eq!(
            std::mem::offset_of!(WorldLightsUniform, ambient_equator),
            16
        );
        assert_eq!(std::mem::offset_of!(WorldLightsUniform, ambient_ground), 32);
        assert_eq!(std::mem::offset_of!(WorldLightsUniform, dir_direction), 48);
        assert_eq!(
            std::mem::offset_of!(WorldLightsUniform, dir_color_intensity),
            64
        );
        assert_eq!(std::mem::offset_of!(WorldLightsUniform, params), 80);

        // GpuPunctualLight: 4 × vec4 (64 bytes), 16-byte field offsets.
        assert_eq!(std::mem::size_of::<GpuPunctualLight>(), 64);
        assert_eq!(std::mem::offset_of!(GpuPunctualLight, pos_range), 0);
        assert_eq!(std::mem::offset_of!(GpuPunctualLight, color_intensity), 16);
        assert_eq!(std::mem::offset_of!(GpuPunctualLight, dir_inner_cos), 32);
        assert_eq!(std::mem::offset_of!(GpuPunctualLight, params), 48);
    }

    #[test]
    fn packer_truncates_deterministically_at_max_punctual_lights() {
        let mut packer = FrameLightsPacker::new_default();
        for i in 0..MAX_PUNCTUAL_LIGHTS {
            let ok = packer.push_punctual(GpuPunctualLight {
                pos_range: [i as f32, 1.0, 0.0, 5.0],
                color_intensity: [1.0, 1.0, 1.0, 2.0],
                ..Default::default()
            });
            assert!(ok, "slot {i} should fit");
        }
        // Overflow must return false and keep count pinned at MAX_PUNCTUAL_LIGHTS.
        let overflow = packer.push_punctual(GpuPunctualLight {
            pos_range: [99.0, 0.0, 0.0, 5.0],
            ..Default::default()
        });
        assert!(!overflow);
        assert_eq!(packer.punctual_count(), MAX_PUNCTUAL_LIGHTS);
        assert_eq!(packer.world().params[1], MAX_PUNCTUAL_LIGHTS as u32);
        assert!((packer.punctual_buffer_slice()[0].pos_range[0] - 0.0).abs() < 1e-6);

        packer.reset_punctual();
        assert_eq!(packer.punctual_count(), 0);
        assert_eq!(packer.world().params[1], 0);
    }

    #[test]
    fn punctual_light_sanitizes_non_finite_and_invalid_ranges() {
        let bad = GpuPunctualLight {
            pos_range: [f32::NAN, 1.0, f32::INFINITY, -5.0],
            color_intensity: [-1.0, f32::NAN, 0.5, -2.0],
            dir_inner_cos: [0.0, 0.0, 0.0, 0.8],
            params: [LIGHT_KIND_SPOT, 0.95, f32::NAN, 0.0], // outer > inner clamped to inner
        }
        .sanitized();
        assert_eq!(bad.pos_range[0], 0.0);
        assert!(bad.pos_range[3] > 0.0);
        assert_eq!(bad.color_intensity[0], 0.0);
        assert_eq!(bad.color_intensity[1], 0.0);
        assert_eq!(bad.color_intensity[3], 0.0);
        assert!((bad.dir_inner_cos[1] - (-1.0)).abs() < 1e-6); // fallback -Y
        assert!((bad.params[1] - 0.8).abs() < 1e-6); // outer <= inner
        assert_eq!(bad.params[2], -1.0);
    }
}
