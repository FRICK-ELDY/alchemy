//! `LilToonMaterial` component specification and value-type view (`Assets / Materials`, s-1043 / s-1044).
//!
//! Guarantees:
//! - Registers `ComponentKind::LilToonMaterial = 39` (band `3900..=3999`, core lighting
//!   `3900..=3915`, texture slots / normal scale / main UV transform `3916..=3922`) under
//!   `ComponentRole::Material` and `Assets / Materials` with display title `"lilToon"`.
//! - Every sparse field validates finite bounds fail-closed (`0..=1` colors/strengths,
//!   `-1..=1` shadow borders, `0.001..=1` shadow blurs, `0..=10` light max limit,
//!   `0..=2` normal scale, `-1000..=1000` UV scale/offset, non-negative HDR emissive RGBA).
//! - [`LilToonMaterialView`] provides a zero-allocation value-type projection for
//!   [`crate::scene_store::MaterialAssetView::LilToon`].
//!
//! Non-guarantees:
//! - Extended rim / MatCap blend / specular (s-1045) or alpha/cull/outline modes (s-1046).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_component_ref_prop, decode_f32_prop, decode_f32x4_prop, encode_component_ref_prop,
    encode_f32_prop, encode_f32x4_prop, validate_component_ref, validate_non_neg_rgba,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Minimum shadow transition blur width (`smoothstep` safety floor).
pub const LILTOON_MIN_SHADOW_BLUR: f32 = 0.001;

/// Maximum light color clamp ceiling (`LILTOON_LIGHT_MAX_LIMIT`).
pub const LILTOON_LIGHT_MAX_LIMIT_CEILING: f32 = 10.0;

/// Maximum tangent-space normal scale (`LILTOON_NORMAL_SCALE` · s-1044).
pub const LILTOON_MAX_NORMAL_SCALE: f32 = 2.0;

/// Maximum absolute value for main UV scale/offset channels (`LILTOON_MAIN_UV_SCALE_OFFSET` · s-1044).
pub const LILTOON_MAX_UV_ST: f32 = 1000.0;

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

/// Ring 1 value-type view over a live, enabled [`ComponentKind::LilToonMaterial`] component (s-1043 / s-1044).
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
        }
    }
}

#[inline]
fn is_unit_rgba(c: [f32; 4]) -> bool {
    c.iter().all(|&x| x.is_finite() && (0.0..=1.0).contains(&x))
}

#[inline]
fn is_in_range(x: f32, min: f32, max: f32) -> bool {
    x.is_finite() && (min..=max).contains(&x)
}

impl LilToonMaterialView {
    /// True iff all lilToon core lighting parameters satisfy the field-spec bounds.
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
    }
}

fn validate_unit_rgba(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if is_unit_rgba(*c))
}

fn validate_unit_f32(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, 1.0))
}

fn validate_shadow_border(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, -1.0, 1.0))
}

fn validate_shadow_blur(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, LILTOON_MIN_SHADOW_BLUR, 1.0))
}

fn validate_light_max_limit(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_LIGHT_MAX_LIMIT_CEILING))
}

fn validate_normal_scale(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if is_in_range(*f, 0.0, LILTOON_MAX_NORMAL_SCALE))
}

fn validate_uv_scale_offset(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if c.iter().all(|&x| is_in_range(x, -LILTOON_MAX_UV_ST, LILTOON_MAX_UV_ST)))
}

/// Sparse field specifications for [`ComponentKind::LilToonMaterial`] (band `3900..=3922`).
pub static LILTOON_MATERIAL_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::LILTOON_BASE_COLOR,
        label: "Base Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(LILTOON_DEFAULT_BASE_COLOR),
        validate: validate_unit_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADER_REF,
        label: "Shader Ref",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Shader),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_COLOR,
        label: "1st Shadow Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(LILTOON_DEFAULT_SHADOW_COLOR),
        validate: validate_unit_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_STRENGTH,
        label: "1st Shadow Strength",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(LILTOON_DEFAULT_SHADOW_STRENGTH),
        validate: validate_unit_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_BORDER,
        label: "1st Shadow Border",
        kind: FieldValueKind::F32Range {
            min: -1.0,
            max: 1.0,
        },
        default_value: || PropValue::F32(LILTOON_DEFAULT_SHADOW_BORDER),
        validate: validate_shadow_border,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_BLUR,
        label: "1st Shadow Blur",
        kind: FieldValueKind::F32Range {
            min: LILTOON_MIN_SHADOW_BLUR,
            max: 1.0,
        },
        default_value: || PropValue::F32(LILTOON_DEFAULT_SHADOW_BLUR),
        validate: validate_shadow_blur,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_2ND_COLOR,
        label: "2nd Shadow Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(LILTOON_DEFAULT_SHADOW_2ND_COLOR),
        validate: validate_unit_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
        label: "2nd Shadow Strength",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(LILTOON_DEFAULT_SHADOW_2ND_STRENGTH),
        validate: validate_unit_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_2ND_BORDER,
        label: "2nd Shadow Border",
        kind: FieldValueKind::F32Range {
            min: -1.0,
            max: 1.0,
        },
        default_value: || PropValue::F32(LILTOON_DEFAULT_SHADOW_2ND_BORDER),
        validate: validate_shadow_border,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_2ND_BLUR,
        label: "2nd Shadow Blur",
        kind: FieldValueKind::F32Range {
            min: LILTOON_MIN_SHADOW_BLUR,
            max: 1.0,
        },
        default_value: || PropValue::F32(LILTOON_DEFAULT_SHADOW_2ND_BLUR),
        validate: validate_shadow_blur,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_AS_UNLIT,
        label: "As Unlit",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(LILTOON_DEFAULT_AS_UNLIT),
        validate: validate_unit_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_AMBIENT_STRENGTH,
        label: "Ambient Strength",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(LILTOON_DEFAULT_AMBIENT_STRENGTH),
        validate: validate_unit_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_LIGHT_MIN_LIMIT,
        label: "Light Min Limit",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(LILTOON_DEFAULT_LIGHT_MIN_LIMIT),
        validate: validate_unit_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_LIGHT_MAX_LIMIT,
        label: "Light Max Limit",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: LILTOON_LIGHT_MAX_LIMIT_CEILING,
        },
        default_value: || PropValue::F32(LILTOON_DEFAULT_LIGHT_MAX_LIMIT),
        validate: validate_light_max_limit,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH,
        label: "Shadow Main Light",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH),
        validate: validate_unit_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_EMISSIVE_RGBA,
        label: "Emissive",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4(LILTOON_DEFAULT_EMISSIVE_RGBA),
        validate: validate_non_neg_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_BASE_COLOR_TEX,
        label: "Base Color Tex",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Texture),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_NORMAL_TEX,
        label: "Normal Tex",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Texture),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_SHADOW_MASK_TEX,
        label: "Shadow Mask Tex",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Texture),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_EMISSION_TEX,
        label: "Emission Tex",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Texture),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_ALPHA_MASK_TEX,
        label: "Alpha Mask Tex",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Texture),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_NORMAL_SCALE,
        label: "Normal Scale",
        kind: FieldValueKind::F32Range {
            min: 0.0,
            max: LILTOON_MAX_NORMAL_SCALE,
        },
        default_value: || PropValue::F32(LILTOON_DEFAULT_NORMAL_SCALE),
        validate: validate_normal_scale,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET,
        label: "Main UV ST",
        kind: FieldValueKind::F32x4 {
            labels: ["Sx", "Sy", "Ox", "Oy"],
            min: -LILTOON_MAX_UV_ST,
            max: LILTOON_MAX_UV_ST,
        },
        default_value: || PropValue::F32x4(LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET),
        validate: validate_uv_scale_offset,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
];

/// Static component specification for [`ComponentKind::LilToonMaterial`].
pub static LILTOON_MATERIAL_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::LilToonMaterial,
    title: "lilToon",
    role: ComponentRole::Material,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Materials"],
    arena_summary_bit: None,
    fields: LILTOON_MATERIAL_FIELD_SPECS,
};
