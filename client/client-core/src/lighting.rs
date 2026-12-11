//! Platform-independent `FrameLights` CPU uniform contracts (moved to `alchemy-client-core` · S27).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible.
//! - `#[repr(C)]` `Pod` / `Zeroable` layouts match WGSL std140/std430 16-byte alignment.
//! - `sanitized()` clamps non-finite / negative fields so GPU shading never produces NaN.

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};

/// Maximum punctual (Point / Spot) lights evaluated in the R1 forward loop.
pub const MAX_PUNCTUAL_LIGHTS: usize = 32;

pub const AMBIENT_MODE_FLAT: u32 = 0;
pub const AMBIENT_MODE_HEMISPHERE: u32 = 1;

pub const LIGHT_KIND_POINT: f32 = 0.0;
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
