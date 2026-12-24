//! Value-type view, bounds constants, and wire enums for `LilToonMaterial` (s-1043 / s-1044 / s-1045 / s-1046).

use alchemy_protocol::{liltoon_cull_mode, liltoon_render_mode, matcap_blend_mode};

use crate::scene_store::PropValue;

/// Minimum transition blur width (`smoothstep` safety floor for shadow, rim, and specular).
pub const LILTOON_MIN_SHADOW_BLUR: f32 = 0.001;

/// Maximum light color clamp ceiling (`LILTOON_LIGHT_MAX_LIMIT`).
pub const LILTOON_LIGHT_MAX_LIMIT_CEILING: f32 = 10.0;

/// Maximum tangent-space normal scale (`LILTOON_NORMAL_SCALE` · s-1044).
pub const LILTOON_MAX_NORMAL_SCALE: f32 = 2.0;

/// Maximum absolute value for main UV scale/offset channels (`LILTOON_MAIN_UV_SCALE_OFFSET` · s-1044).
pub const LILTOON_MAX_UV_ST: f32 = 1000.0;

/// Minimum Fresnel rim exponent (`LILTOON_RIM_POWER` · s-1045).
pub const LILTOON_MIN_RIM_POWER: f32 = 0.5;

/// Maximum Fresnel rim exponent (`LILTOON_RIM_POWER` · s-1045).
pub const LILTOON_MAX_RIM_POWER: f32 = 32.0;

/// Maximum Fresnel rim strength (`LILTOON_RIM_STRENGTH` · s-1045).
pub const LILTOON_MAX_RIM_STRENGTH: f32 = 4.0;

/// Maximum MatCap intensity (`LILTOON_MATCAP_STRENGTH` · s-1045).
pub const LILTOON_MAX_MATCAP_STRENGTH: f32 = 2.0;

/// Maximum Toon Specular intensity (`LILTOON_SPECULAR_STRENGTH` · s-1045).
pub const LILTOON_MAX_SPECULAR_STRENGTH: f32 = 4.0;

/// Maximum world-space outline extrusion width in meters (`LILTOON_OUTLINE_WIDTH` · s-1046).
pub const LILTOON_MAX_OUTLINE_WIDTH: f32 = 0.25;

/// Inspector labels for [`alchemy_protocol::edit_field_id::LILTOON_MATCAP_BLEND_MODE`] (s-1045).
pub static LILTOON_MATCAP_BLEND_MODE_LABELS: &[&str] = &["Add", "Multiply", "Screen"];

/// Default wire value for [`alchemy_protocol::edit_field_id::LILTOON_MATCAP_BLEND_MODE`] (`Add`).
pub const LILTOON_DEFAULT_MATCAP_BLEND_MODE: u32 = matcap_blend_mode::ADD;

/// Inspector labels for [`alchemy_protocol::edit_field_id::LILTOON_RENDER_MODE`] (s-1046).
pub static LILTOON_RENDER_MODE_LABELS: &[&str] = &["Opaque", "Cutout", "Transparent"];

/// Default wire value for [`alchemy_protocol::edit_field_id::LILTOON_RENDER_MODE`] (`Opaque`).
pub const LILTOON_DEFAULT_RENDER_MODE: u32 = liltoon_render_mode::OPAQUE;

/// Inspector labels for [`alchemy_protocol::edit_field_id::LILTOON_CULL_MODE`] (s-1046).
pub static LILTOON_CULL_MODE_LABELS: &[&str] = &["Back", "Front", "Off"];

/// Default wire value for [`alchemy_protocol::edit_field_id::LILTOON_CULL_MODE`] (`Back`).
pub const LILTOON_DEFAULT_CULL_MODE: u32 = liltoon_cull_mode::BACK;

/// MatCap blend mode for [`crate::scene_store::ComponentKind::LilToonMaterial`] (s-1045).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MatCapBlendMode {
    /// Additive MatCap (`color + matcap * strength`).
    #[default]
    Add = matcap_blend_mode::ADD,
    /// Multiplicative MatCap (`mix(color, color * matcap, strength)`).
    Multiply = matcap_blend_mode::MULTIPLY,
    /// Screen MatCap (`1 - (1 - color) * (1 - matcap)` in LDR, HDR-safe).
    Screen = matcap_blend_mode::SCREEN,
}

impl MatCapBlendMode {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            matcap_blend_mode::ADD => Some(Self::Add),
            matcap_blend_mode::MULTIPLY => Some(Self::Multiply),
            matcap_blend_mode::SCREEN => Some(Self::Screen),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Render mode for [`crate::scene_store::ComponentKind::LilToonMaterial`] (s-1046).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LilToonRenderMode {
    /// Opaque pass (depth write ON, `REPLACE` blend).
    #[default]
    Opaque = liltoon_render_mode::OPAQUE,
    /// Alpha-tested cutout pass (depth write ON, `alpha < cutoff` discard).
    Cutout = liltoon_render_mode::CUTOUT,
    /// Alpha-blended transparent pass (depth write OFF, back-to-front sorted, `ALPHA_BLENDING`).
    Transparent = liltoon_render_mode::TRANSPARENT,
}

impl LilToonRenderMode {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            liltoon_render_mode::OPAQUE => Some(Self::Opaque),
            liltoon_render_mode::CUTOUT => Some(Self::Cutout),
            liltoon_render_mode::TRANSPARENT => Some(Self::Transparent),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Face culling mode for [`crate::scene_store::ComponentKind::LilToonMaterial`] (s-1046).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LilToonCullMode {
    /// Cull back faces (`wgpu::Face::Back`).
    #[default]
    Back = liltoon_cull_mode::BACK,
    /// Cull front faces (`wgpu::Face::Front`).
    Front = liltoon_cull_mode::FRONT,
    /// Disable face culling (double-sided).
    Off = liltoon_cull_mode::OFF,
}

impl LilToonCullMode {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            liltoon_cull_mode::BACK => Some(Self::Back),
            liltoon_cull_mode::FRONT => Some(Self::Front),
            liltoon_cull_mode::OFF => Some(Self::Off),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

pub const LILTOON_DEFAULT_BASE_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const LILTOON_DEFAULT_SHADOW_COLOR: [f32; 4] = [0.65, 0.62, 0.72, 1.0];
pub const LILTOON_DEFAULT_SHADOW_STRENGTH: f32 = 1.0;
pub const LILTOON_DEFAULT_SHADOW_BORDER: f32 = 0.0;
pub const LILTOON_DEFAULT_SHADOW_BLUR: f32 = 0.08;
pub const LILTOON_DEFAULT_SHADOW_2ND_COLOR: [f32; 4] = [0.42, 0.38, 0.52, 1.0];
pub const LILTOON_DEFAULT_SHADOW_2ND_STRENGTH: f32 = 0.0;
pub const LILTOON_DEFAULT_SHADOW_2ND_BORDER: f32 = -0.25;
pub const LILTOON_DEFAULT_SHADOW_2ND_BLUR: f32 = 0.1;
pub const LILTOON_DEFAULT_AS_UNLIT: f32 = 0.0;
pub const LILTOON_DEFAULT_AMBIENT_STRENGTH: f32 = 1.0;
pub const LILTOON_DEFAULT_LIGHT_MIN_LIMIT: f32 = 0.05;
pub const LILTOON_DEFAULT_LIGHT_MAX_LIMIT: f32 = 1.0;
pub const LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH: f32 = 1.0;
pub const LILTOON_DEFAULT_EMISSIVE_RGBA: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
pub const LILTOON_DEFAULT_NORMAL_SCALE: f32 = 1.0;
pub const LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET: [f32; 4] = [1.0, 1.0, 0.0, 0.0];
pub const LILTOON_DEFAULT_RIM_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const LILTOON_DEFAULT_RIM_STRENGTH: f32 = 0.35;
pub const LILTOON_DEFAULT_RIM_POWER: f32 = 4.0;
pub const LILTOON_DEFAULT_RIM_BORDER: f32 = 0.0;
pub const LILTOON_DEFAULT_RIM_BLUR: f32 = 1.0;
pub const LILTOON_DEFAULT_RIM_DIR_MASK: f32 = 0.0;
pub const LILTOON_DEFAULT_RIM_SHADE_STRENGTH: f32 = 0.0;
pub const LILTOON_DEFAULT_MATCAP_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const LILTOON_DEFAULT_MATCAP_STRENGTH: f32 = 0.0;
pub const LILTOON_DEFAULT_MATCAP_MASK_STRENGTH: f32 = 1.0;
pub const LILTOON_DEFAULT_SPECULAR_COLOR: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const LILTOON_DEFAULT_SPECULAR_STRENGTH: f32 = 0.0;
pub const LILTOON_DEFAULT_SPECULAR_BORDER: f32 = 0.5;
pub const LILTOON_DEFAULT_SPECULAR_BLUR: f32 = 0.1;
pub const LILTOON_DEFAULT_SPECULAR_METALLIC: f32 = 0.0;
pub const LILTOON_DEFAULT_ALPHA_CUTOFF: f32 = 0.5;
pub const LILTOON_DEFAULT_OUTLINE_COLOR: [f32; 4] = [0.08, 0.06, 0.09, 1.0];
pub const LILTOON_DEFAULT_OUTLINE_WIDTH: f32 = 0.005;
pub const LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE: f32 = 0.0;
pub const LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX: f32 = 0.0;

/// Ring 1 value-type view over a live, enabled [`crate::scene_store::ComponentKind::LilToonMaterial`]
/// component (s-1043 / s-1044 / s-1045 / s-1046).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LilToonMaterialView {
    pub base_color: [f32; 4],
    pub shader_ref: u64,
    pub shadow_color: [f32; 4],
    pub shadow_strength: f32,
    pub shadow_border: f32,
    pub shadow_blur: f32,
    pub shadow_2nd_color: [f32; 4],
    pub shadow_2nd_strength: f32,
    pub shadow_2nd_border: f32,
    pub shadow_2nd_blur: f32,
    pub as_unlit: f32,
    pub ambient_strength: f32,
    pub light_min_limit: f32,
    pub light_max_limit: f32,
    pub shadow_main_strength: f32,
    pub emissive_rgba: [f32; 4],
    pub base_color_tex: u64,
    pub normal_tex: u64,
    pub shadow_mask_tex: u64,
    pub emission_tex: u64,
    pub alpha_mask_tex: u64,
    pub normal_scale: f32,
    pub main_uv_scale_offset: [f32; 4],
    pub rim_color: [f32; 4],
    pub rim_strength: f32,
    pub rim_power: f32,
    pub rim_border: f32,
    pub rim_blur: f32,
    pub rim_dir_mask: f32,
    pub rim_shade_strength: f32,
    pub matcap_tex: u64,
    pub matcap_color: [f32; 4],
    pub matcap_strength: f32,
    pub matcap_blend_mode: MatCapBlendMode,
    pub matcap_mask_strength: f32,
    pub specular_color: [f32; 4],
    pub specular_strength: f32,
    pub specular_border: f32,
    pub specular_blur: f32,
    pub specular_metallic: f32,
    pub render_mode: LilToonRenderMode,
    pub cull_mode: LilToonCullMode,
    pub alpha_cutoff: f32,
    pub outline_color: [f32; 4],
    pub outline_width: f32,
    pub outline_distance_scale: f32,
    pub outline_base_color_mix: f32,
    pub outline_width_mask_tex: u64,
}

impl Default for LilToonMaterialView {
    fn default() -> Self {
        Self {
            base_color: LILTOON_DEFAULT_BASE_COLOR,
            shader_ref: 0,
            shadow_color: LILTOON_DEFAULT_SHADOW_COLOR,
            shadow_strength: LILTOON_DEFAULT_SHADOW_STRENGTH,
            shadow_border: LILTOON_DEFAULT_SHADOW_BORDER,
            shadow_blur: LILTOON_DEFAULT_SHADOW_BLUR,
            shadow_2nd_color: LILTOON_DEFAULT_SHADOW_2ND_COLOR,
            shadow_2nd_strength: LILTOON_DEFAULT_SHADOW_2ND_STRENGTH,
            shadow_2nd_border: LILTOON_DEFAULT_SHADOW_2ND_BORDER,
            shadow_2nd_blur: LILTOON_DEFAULT_SHADOW_2ND_BLUR,
            as_unlit: LILTOON_DEFAULT_AS_UNLIT,
            ambient_strength: LILTOON_DEFAULT_AMBIENT_STRENGTH,
            light_min_limit: LILTOON_DEFAULT_LIGHT_MIN_LIMIT,
            light_max_limit: LILTOON_DEFAULT_LIGHT_MAX_LIMIT,
            shadow_main_strength: LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH,
            emissive_rgba: LILTOON_DEFAULT_EMISSIVE_RGBA,
            base_color_tex: 0,
            normal_tex: 0,
            shadow_mask_tex: 0,
            emission_tex: 0,
            alpha_mask_tex: 0,
            normal_scale: LILTOON_DEFAULT_NORMAL_SCALE,
            main_uv_scale_offset: LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET,
            rim_color: LILTOON_DEFAULT_RIM_COLOR,
            rim_strength: LILTOON_DEFAULT_RIM_STRENGTH,
            rim_power: LILTOON_DEFAULT_RIM_POWER,
            rim_border: LILTOON_DEFAULT_RIM_BORDER,
            rim_blur: LILTOON_DEFAULT_RIM_BLUR,
            rim_dir_mask: LILTOON_DEFAULT_RIM_DIR_MASK,
            rim_shade_strength: LILTOON_DEFAULT_RIM_SHADE_STRENGTH,
            matcap_tex: 0,
            matcap_color: LILTOON_DEFAULT_MATCAP_COLOR,
            matcap_strength: LILTOON_DEFAULT_MATCAP_STRENGTH,
            matcap_blend_mode: MatCapBlendMode::Add,
            matcap_mask_strength: LILTOON_DEFAULT_MATCAP_MASK_STRENGTH,
            specular_color: LILTOON_DEFAULT_SPECULAR_COLOR,
            specular_strength: LILTOON_DEFAULT_SPECULAR_STRENGTH,
            specular_border: LILTOON_DEFAULT_SPECULAR_BORDER,
            specular_blur: LILTOON_DEFAULT_SPECULAR_BLUR,
            specular_metallic: LILTOON_DEFAULT_SPECULAR_METALLIC,
            render_mode: LilToonRenderMode::Opaque,
            cull_mode: LilToonCullMode::Back,
            alpha_cutoff: LILTOON_DEFAULT_ALPHA_CUTOFF,
            outline_color: LILTOON_DEFAULT_OUTLINE_COLOR,
            outline_width: LILTOON_DEFAULT_OUTLINE_WIDTH,
            outline_distance_scale: LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE,
            outline_base_color_mix: LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX,
            outline_width_mask_tex: 0,
        }
    }
}

#[inline]
pub(super) fn is_unit_rgba(c: [f32; 4]) -> bool {
    c.iter().all(|&x| x.is_finite() && (0.0..=1.0).contains(&x))
}

#[inline]
pub(super) fn is_in_range(x: f32, min: f32, max: f32) -> bool {
    x.is_finite() && (min..=max).contains(&x)
}

impl LilToonMaterialView {
    /// True iff all lilToon parameters satisfy the field-spec bounds.
    #[inline]
    pub fn is_valid(self) -> bool {
        is_unit_rgba(self.base_color)
            && is_unit_rgba(self.shadow_color)
            && is_in_range(self.shadow_strength, 0.0, 1.0)
            && is_in_range(self.shadow_border, -1.0, 1.0)
            && is_in_range(self.shadow_blur, LILTOON_MIN_SHADOW_BLUR, 1.0)
            && is_unit_rgba(self.shadow_2nd_color)
            && is_in_range(self.shadow_2nd_strength, 0.0, 1.0)
            && is_in_range(self.shadow_2nd_border, -1.0, 1.0)
            && is_in_range(self.shadow_2nd_blur, LILTOON_MIN_SHADOW_BLUR, 1.0)
            && is_in_range(self.as_unlit, 0.0, 1.0)
            && is_in_range(self.ambient_strength, 0.0, 1.0)
            && is_in_range(self.light_min_limit, 0.0, 1.0)
            && is_in_range(self.light_max_limit, 0.0, LILTOON_LIGHT_MAX_LIMIT_CEILING)
            && is_in_range(self.shadow_main_strength, 0.0, 1.0)
            && self
                .emissive_rgba
                .iter()
                .all(|&x| x.is_finite() && x >= 0.0)
            && is_in_range(self.normal_scale, 0.0, LILTOON_MAX_NORMAL_SCALE)
            && self
                .main_uv_scale_offset
                .iter()
                .all(|&x| is_in_range(x, -LILTOON_MAX_UV_ST, LILTOON_MAX_UV_ST))
            && is_unit_rgba(self.rim_color)
            && is_in_range(self.rim_strength, 0.0, LILTOON_MAX_RIM_STRENGTH)
            && is_in_range(self.rim_power, LILTOON_MIN_RIM_POWER, LILTOON_MAX_RIM_POWER)
            && is_in_range(self.rim_border, 0.0, 1.0)
            && is_in_range(self.rim_blur, LILTOON_MIN_SHADOW_BLUR, 1.0)
            && is_in_range(self.rim_dir_mask, 0.0, 1.0)
            && is_in_range(self.rim_shade_strength, 0.0, 1.0)
            && is_unit_rgba(self.matcap_color)
            && is_in_range(self.matcap_strength, 0.0, LILTOON_MAX_MATCAP_STRENGTH)
            && is_in_range(self.matcap_mask_strength, 0.0, 1.0)
            && is_unit_rgba(self.specular_color)
            && is_in_range(self.specular_strength, 0.0, LILTOON_MAX_SPECULAR_STRENGTH)
            && is_in_range(self.specular_border, 0.0, 1.0)
            && is_in_range(self.specular_blur, LILTOON_MIN_SHADOW_BLUR, 1.0)
            && is_in_range(self.specular_metallic, 0.0, 1.0)
            && is_in_range(self.alpha_cutoff, 0.0, 1.0)
            && is_unit_rgba(self.outline_color)
            && is_in_range(self.outline_width, 0.0, LILTOON_MAX_OUTLINE_WIDTH)
            && is_in_range(self.outline_distance_scale, 0.0, 1.0)
            && is_in_range(self.outline_base_color_mix, 0.0, 1.0)
    }
}

pub(super) fn validate_unit_rgba(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if is_unit_rgba(*c))
}

pub(super) fn validate_unit_f32(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, 1.0))
}

pub(super) fn validate_shadow_border(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, -1.0, 1.0))
}

pub(super) fn validate_blur(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, LILTOON_MIN_SHADOW_BLUR, 1.0))
}

pub(super) fn validate_light_max_limit(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_LIGHT_MAX_LIMIT_CEILING))
}

pub(super) fn validate_normal_scale(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_MAX_NORMAL_SCALE))
}

pub(super) fn validate_uv_scale_offset(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if c.iter().all(|&x| is_in_range(x, -LILTOON_MAX_UV_ST, LILTOON_MAX_UV_ST)))
}

pub(super) fn validate_rim_strength(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_MAX_RIM_STRENGTH))
}

pub(super) fn validate_rim_power(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, LILTOON_MIN_RIM_POWER, LILTOON_MAX_RIM_POWER))
}

pub(super) fn validate_matcap_strength(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_MAX_MATCAP_STRENGTH))
}

pub(super) fn validate_matcap_blend_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(raw) if matcap_blend_mode::is_valid(*raw))
}

pub(super) fn validate_specular_strength(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_MAX_SPECULAR_STRENGTH))
}

pub(super) fn validate_render_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(raw) if liltoon_render_mode::is_valid(*raw))
}

pub(super) fn validate_cull_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(raw) if liltoon_cull_mode::is_valid(*raw))
}

pub(super) fn validate_outline_width(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_MAX_OUTLINE_WIDTH))
}
