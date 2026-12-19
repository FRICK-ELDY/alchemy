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

#[allow(unused_imports)]
pub use alchemy_client_core::lighting::{
    GpuPunctualLight, WorldLightsUniform, AMBIENT_MODE_FLAT, AMBIENT_MODE_HEMISPHERE,
    LIGHT_KIND_POINT, LIGHT_KIND_SPOT, MAX_PUNCTUAL_LIGHTS,
};

/// Zero-allocation CPU-side packer for `FrameLights`.
pub struct FrameLightsPacker {
    world: WorldLightsUniform,
    punctual: [GpuPunctualLight; MAX_PUNCTUAL_LIGHTS],
    count: usize,
    last_scanned_components: usize,
}

impl FrameLightsPacker {
    pub fn new_default() -> Self {
        Self {
            world: WorldLightsUniform::default(),
            punctual: [GpuPunctualLight::default(); MAX_PUNCTUAL_LIGHTS],
            count: 0,
            last_scanned_components: 0,
        }
    }

    /// Number of light components scanned during the most recent [`Self::pack_from_frame`] (S17).
    #[inline]
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn last_scanned_components(&self) -> usize {
        self.last_scanned_components
    }

    /// Reset punctual light count for the next frame (zero allocation).
    pub fn reset_punctual(&mut self) {
        self.count = 0;
        self.world.params[1] = 0;
    }

    pub fn set_world(&mut self, world: WorldLightsUniform) {
        let mut sanitized = world.sanitized();
        sanitized.params[1] = self.count as u32;
        self.world = sanitized;
    }

    /// Set primary directional light intensity (clamped to `>= 0.0`, non-finite → `0.0`).
    #[allow(dead_code)] // P2-2: 未結線 — prod derives dir intensity from Light components in pack_from_frame_with_overrides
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

    /// Pack all live & enabled `Light` components from a frozen [`crate::spatial_lens::FrameViewPair`]
    /// directly without locking `shared.world` or heap-allocating (S5 · §8.2, S17).
    ///
    /// Cost: O(Light components) via [`alchemy_shared_sim::SceneStore::components_of_kind`],
    /// independent of total entity count.
    /// Deterministic order: `components_of_kind(Light)` (`ComponentId` ascending).
    /// Punctual lights beyond [`MAX_PUNCTUAL_LIGHTS`] (32) are truncated deterministically.
    #[allow(dead_code)] // P2-2: 公開API — prod uses pack_from_frame_with_overrides
    pub fn pack_from_frame(&mut self, frame: &crate::spatial_lens::FrameViewPair) {
        self.pack_from_frame_with_overrides(frame, None);
    }

    /// Pack all live & enabled `Light` components from `frame`, applying optional Dual-AST
    /// Ring 2 volatile intensity overrides keyed by `ComponentId` (S24).
    pub fn pack_from_frame_with_overrides(
        &mut self,
        frame: &crate::spatial_lens::FrameViewPair,
        light_intensity_overrides: Option<&std::collections::HashMap<u64, f32>>,
    ) {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{ComponentKind, PropValue};

        self.reset_punctual();
        self.last_scanned_components = 0;
        let mut saw_directional = false;

        for rec in frame.scene.components_of_kind(ComponentKind::Light) {
            self.last_scanned_components += 1;
            if !rec.enabled || !frame.scene.is_live(rec.owner) {
                continue;
            }
            let pose = frame
                .display
                .as_ref()
                .and_then(|d| d.pose_for_entity(rec.owner));
            let world_pos = pose.map_or([0.0, 2.5, 0.0], |p| p.pos);
            let world_rot = pose.map_or(glam::Quat::IDENTITY, |p| {
                let q = glam::Quat::from_xyzw(p.rot[0], p.rot[1], p.rot[2], p.rot[3]);
                if q.is_finite() && q.length_squared() > 1e-8 {
                    q.normalize()
                } else {
                    glam::Quat::IDENTITY
                }
            });

            let kind_val = match rec.property(edit_field_id::LIGHT_KIND) {
                Some(PropValue::U32(k)) => *k,
                _ => 1,
            };
            let mut color_rgba = match rec.property(edit_field_id::LIGHT_COLOR_RGBA) {
                Some(PropValue::F32x4(c)) => *c,
                _ => [1.0, 0.98, 0.94, 1.15],
            };
            if let Some(ov) = light_intensity_overrides.and_then(|m| m.get(&rec.id)) {
                if ov.is_finite() {
                    color_rgba[3] = ov.max(0.0);
                }
            }
            match kind_val {
                0 => {}
                1 => {
                    if !saw_directional {
                        saw_directional = true;
                        let dir = (world_rot * glam::Vec3::Y).normalize_or_zero();
                        let mut w = self.world;
                        w.dir_direction = [dir.x, dir.y, dir.z, 0.0];
                        w.dir_color_intensity = color_rgba;
                        self.set_world(w);
                    }
                }
                2 | 3 => {
                    let range = match rec.property(edit_field_id::LIGHT_RANGE) {
                        Some(PropValue::F32(r)) => *r,
                        _ => 12.0,
                    };
                    let spot_angles = match rec.property(edit_field_id::LIGHT_SPOT_ANGLES) {
                        Some(PropValue::F32x4(a)) => *a,
                        _ => [0.92, 0.75, 0.0, 0.0],
                    };
                    let emit_dir = (world_rot * glam::Vec3::NEG_Y).normalize_or_zero();
                    let gpu_kind = if kind_val == 3 {
                        LIGHT_KIND_SPOT
                    } else {
                        LIGHT_KIND_POINT
                    };
                    let _ = self.push_punctual(GpuPunctualLight {
                        pos_range: [world_pos[0], world_pos[1], world_pos[2], range],
                        color_intensity: color_rgba,
                        dir_inner_cos: [emit_dir.x, emit_dir.y, emit_dir.z, spot_angles[0]],
                        params: [gpu_kind, spot_angles[1], -1.0, 0.0],
                    });
                }
                _ => {}
            }
        }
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
mod tests;
