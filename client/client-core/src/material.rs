//! Platform-independent Material CPU uniform contracts (moved to `alchemy-client-core` · S27).
//!
//! # Guarantees
//! - `#![forbid(unsafe_code)]`, `wasm32-unknown-unknown` compatible.
//! - `MaterialPbsUniform` (48 bytes) and `MaterialToonUniform` (240 bytes) are `#[repr(C)]`,
//!   multiples of the 16-byte WGSL uniform stride, and match `shader.wgsl` / `shader_toon.wgsl`.
//! - `sanitized()` clamps non-finite / out-of-range inputs and unknown MatCap / render modes
//!   fail-closed so GPU shading never produces NaN.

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

/// Maximum Toon light color clamp ceiling (`LILTOON_LIGHT_MAX_LIMIT` · s-1043).
pub const MAX_LIGHT_LIMIT: f32 = 10.0;

/// Maximum tangent-space normal perturbation scale (`LILTOON_NORMAL_SCALE` · s-1044).
pub const MAX_NORMAL_SCALE: f32 = 2.0;

/// Maximum absolute value for Toon main UV scale/offset channels (`LILTOON_MAIN_UV_SCALE_OFFSET` · s-1044).
pub const MAX_UV_ST: f32 = 1000.0;

/// Minimum Fresnel rim exponent (`LILTOON_RIM_POWER` · s-1045).
pub const MIN_RIM_POWER: f32 = 0.5;

/// Maximum Fresnel rim exponent (`LILTOON_RIM_POWER` · s-1045).
pub const MAX_RIM_POWER: f32 = 32.0;

/// Maximum Fresnel rim intensity (`LILTOON_RIM_STRENGTH` · s-1045).
pub const MAX_RIM_INTENSITY: f32 = 4.0;

/// Maximum MatCap intensity (`LILTOON_MATCAP_STRENGTH` · s-1045).
pub const MAX_MATCAP_INTENSITY: f32 = 2.0;

/// Maximum Toon Specular intensity (`LILTOON_SPECULAR_STRENGTH` · s-1045).
pub const MAX_SPECULAR_STRENGTH: f32 = 4.0;

/// MatCap blend mode: Additive (`0.0` · s-1045).
pub const MATCAP_BLEND_ADD: f32 = 0.0;

/// MatCap blend mode: Multiply (`1.0` · s-1045).
pub const MATCAP_BLEND_MULTIPLY: f32 = 1.0;

/// MatCap blend mode: Screen (`2.0` · s-1045).
pub const MATCAP_BLEND_SCREEN: f32 = 2.0;

/// Toon render mode: Opaque (`0.0` · s-1046).
pub const TOON_RENDER_MODE_OPAQUE: f32 = 0.0;

/// Toon render mode: Cutout (`1.0` · s-1046).
pub const TOON_RENDER_MODE_CUTOUT: f32 = 1.0;

/// Toon render mode: Transparent (`2.0` · s-1046).
pub const TOON_RENDER_MODE_TRANSPARENT: f32 = 2.0;

#[inline]
fn sanitize_matcap_blend_mode(v: f32) -> f32 {
    if !v.is_finite() {
        return MATCAP_BLEND_ADD;
    }
    match v {
        x if x == MATCAP_BLEND_ADD => MATCAP_BLEND_ADD,
        x if x == MATCAP_BLEND_MULTIPLY => MATCAP_BLEND_MULTIPLY,
        x if x == MATCAP_BLEND_SCREEN => MATCAP_BLEND_SCREEN,
        _ => MATCAP_BLEND_ADD,
    }
}

#[inline]
fn sanitize_toon_render_mode(v: f32) -> f32 {
    if !v.is_finite() {
        return TOON_RENDER_MODE_OPAQUE;
    }
    match v {
        x if x == TOON_RENDER_MODE_OPAQUE => TOON_RENDER_MODE_OPAQUE,
        x if x == TOON_RENDER_MODE_CUTOUT => TOON_RENDER_MODE_CUTOUT,
        x if x == TOON_RENDER_MODE_TRANSPARENT => TOON_RENDER_MODE_TRANSPARENT,
        _ => TOON_RENDER_MODE_OPAQUE,
    }
}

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

/// Standard Toon (lilToon core) material parameters (`@group(1) @binding(2)` in `shader_toon.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MaterialToonUniform {
    /// Linear RGB base color multiplier + alpha.
    pub base_color_factor: [f32; 4],
    /// `xyz` = 1st shade tint (Linear RGB), `w` = 1st shade strength (`0..=1`).
    pub shade_color: [f32; 4],
    /// `xyz` = Fresnel rim color (Linear RGB), `w` = rim power (`0.5..=32.0`).
    pub rim_color: [f32; 4],
    /// `xyz` = Linear RGB emissive radiance, `w` = unused (`0.0`).
    pub emissive_factor: [f32; 4],
    /// `xyz` = outline color (Linear RGB), `w` = outline extrusion width in meters (`0..=MAX_OUTLINE_WIDTH`).
    pub outline_color: [f32; 4],
    /// `x` = 1st shade border (`-1..=1`), `y` = 1st shade blur (`MIN_SHADE_BLUR..=1`),
    /// `z` = rim intensity (`0..=4`), `w` = MatCap intensity (`0..=2`).
    pub toon_params: [f32; 4],
    /// `xyz` = MatCap tint (Linear RGB), `w` = MatCap blend mode (`0=Add / 1=Multiply / 2=Screen` · s-1045).
    pub matcap_color: [f32; 4],
    /// `xyz` = 2nd shade tint (Linear RGB), `w` = 2nd shade strength (`0..=1` · s-1043).
    pub shade_2nd_color: [f32; 4],
    /// `x` = 2nd shade border (`-1..=1`), `y` = 2nd shade blur (`MIN_SHADE_BLUR..=1`),
    /// `z` = `as_unlit` (`0..=1`), `w` = `ambient_strength` (`0..=1` · s-1043).
    pub shade_2nd_params: [f32; 4],
    /// `x` = `light_min_limit` (`0..=1`), `y` = `light_max_limit` (`light_min_limit..=MAX_LIGHT_LIMIT`),
    /// `z` = `shadow_main_strength` (`0..=1`), `w` = `normal_scale` (`0..=MAX_NORMAL_SCALE` · s-1043 / s-1044).
    pub lighting_params: [f32; 4],
    /// Main UV scale & offset `[scale_x, scale_y, offset_x, offset_y]` (`-MAX_UV_ST..=MAX_UV_ST` · s-1044).
    pub main_uv_st: [f32; 4],
    /// `x` = `rim_border` (`0..=1`), `y` = `rim_blur` (`MIN_SHADE_BLUR..=1`),
    /// `z` = `rim_dir_mask` (`0..=1`), `w` = `rim_shade_strength` (`0..=1` · s-1045).
    pub rim_params: [f32; 4],
    /// `xyz` = Toon Specular tint (Linear RGB), `w` = `specular_strength` (`0..=MAX_SPECULAR_STRENGTH` · s-1045).
    pub specular_color: [f32; 4],
    /// `x` = `specular_border` (`0..=1`), `y` = `specular_blur` (`MIN_SHADE_BLUR..=1`),
    /// `z` = `specular_metallic` (`0..=1`), `w` = `matcap_mask_strength` (`0..=1` · s-1045).
    pub specular_params: [f32; 4],
    /// `x` = `alpha_cutoff` (`0..=1`), `y` = `render_mode` (`0=Opaque / 1=Cutout / 2=Transparent`),
    /// `z` = `outline_distance_scale` (`0..=1`), `w` = `outline_base_color_mix` (`0..=1` · s-1046).
    pub alpha_outline_params: [f32; 4],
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
            matcap_color: [1.0, 1.0, 1.0, MATCAP_BLEND_ADD],
            shade_2nd_color: [0.42, 0.38, 0.52, 0.0],
            shade_2nd_params: [-0.25, 0.1, 0.0, 1.0],
            lighting_params: [0.05, 1.0, 1.0, 1.0],
            main_uv_st: [1.0, 1.0, 0.0, 0.0],
            rim_params: [0.0, 1.0, 0.0, 0.0],
            specular_color: [1.0, 1.0, 1.0, 0.0],
            specular_params: [0.5, 0.1, 0.0, 1.0],
            alpha_outline_params: [0.5, TOON_RENDER_MODE_OPAQUE, 0.0, 0.0],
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
            self.rim_color[3].clamp(MIN_RIM_POWER, MAX_RIM_POWER)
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
            self.toon_params[2].clamp(0.0, MAX_RIM_INTENSITY)
        } else {
            0.0
        };
        self.toon_params[3] = if self.toon_params[3].is_finite() {
            self.toon_params[3].clamp(0.0, MAX_MATCAP_INTENSITY)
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
        self.matcap_color[3] = sanitize_matcap_blend_mode(self.matcap_color[3]);

        for c in &mut self.shade_2nd_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                0.42
            };
        }
        self.shade_2nd_color[3] = if self.shade_2nd_color[3].is_finite() {
            self.shade_2nd_color[3].clamp(0.0, 1.0)
        } else {
            0.0
        };

        self.shade_2nd_params[0] = if self.shade_2nd_params[0].is_finite() {
            self.shade_2nd_params[0].clamp(-1.0, 1.0)
        } else {
            -0.25
        };
        self.shade_2nd_params[1] = if self.shade_2nd_params[1].is_finite() {
            self.shade_2nd_params[1].clamp(MIN_SHADE_BLUR, 1.0)
        } else {
            0.1
        };
        self.shade_2nd_params[2] = if self.shade_2nd_params[2].is_finite() {
            self.shade_2nd_params[2].clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.shade_2nd_params[3] = if self.shade_2nd_params[3].is_finite() {
            self.shade_2nd_params[3].clamp(0.0, 1.0)
        } else {
            1.0
        };

        let min_limit = if self.lighting_params[0].is_finite() {
            self.lighting_params[0].clamp(0.0, 1.0)
        } else {
            0.05
        };
        let max_limit = if self.lighting_params[1].is_finite() {
            self.lighting_params[1].clamp(0.0, MAX_LIGHT_LIMIT)
        } else {
            1.0
        }
        .max(min_limit);
        let shadow_main = if self.lighting_params[2].is_finite() {
            self.lighting_params[2].clamp(0.0, 1.0)
        } else {
            1.0
        };
        let normal_scale = if self.lighting_params[3].is_finite() {
            self.lighting_params[3].clamp(0.0, MAX_NORMAL_SCALE)
        } else {
            1.0
        };
        self.lighting_params = [min_limit, max_limit, shadow_main, normal_scale];

        let uv_defaults = [1.0, 1.0, 0.0, 0.0];
        for (slot, default) in self.main_uv_st.iter_mut().zip(uv_defaults) {
            *slot = if slot.is_finite() {
                slot.clamp(-MAX_UV_ST, MAX_UV_ST)
            } else {
                default
            };
        }

        self.rim_params = [
            if self.rim_params[0].is_finite() {
                self.rim_params[0].clamp(0.0, 1.0)
            } else {
                0.0
            },
            if self.rim_params[1].is_finite() {
                self.rim_params[1].clamp(MIN_SHADE_BLUR, 1.0)
            } else {
                1.0
            },
            if self.rim_params[2].is_finite() {
                self.rim_params[2].clamp(0.0, 1.0)
            } else {
                0.0
            },
            if self.rim_params[3].is_finite() {
                self.rim_params[3].clamp(0.0, 1.0)
            } else {
                0.0
            },
        ];

        for c in &mut self.specular_color[..3] {
            *c = if c.is_finite() {
                c.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        self.specular_color[3] = if self.specular_color[3].is_finite() {
            self.specular_color[3].clamp(0.0, MAX_SPECULAR_STRENGTH)
        } else {
            0.0
        };

        self.specular_params = [
            if self.specular_params[0].is_finite() {
                self.specular_params[0].clamp(0.0, 1.0)
            } else {
                0.5
            },
            if self.specular_params[1].is_finite() {
                self.specular_params[1].clamp(MIN_SHADE_BLUR, 1.0)
            } else {
                0.1
            },
            if self.specular_params[2].is_finite() {
                self.specular_params[2].clamp(0.0, 1.0)
            } else {
                0.0
            },
            if self.specular_params[3].is_finite() {
                self.specular_params[3].clamp(0.0, 1.0)
            } else {
                1.0
            },
        ];

        self.alpha_outline_params = [
            if self.alpha_outline_params[0].is_finite() {
                self.alpha_outline_params[0].clamp(0.0, 1.0)
            } else {
                0.5
            },
            sanitize_toon_render_mode(self.alpha_outline_params[1]),
            if self.alpha_outline_params[2].is_finite() {
                self.alpha_outline_params[2].clamp(0.0, 1.0)
            } else {
                0.0
            },
            if self.alpha_outline_params[3].is_finite() {
                self.alpha_outline_params[3].clamp(0.0, 1.0)
            } else {
                0.0
            },
        ];

        self
    }
}
