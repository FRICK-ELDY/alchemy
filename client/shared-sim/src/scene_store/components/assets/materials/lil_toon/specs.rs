//! Sparse field and component specifications for `ComponentKind::LilToonMaterial` (s-1043 / s-1044 / s-1045 / s-1046).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_component_ref_prop, decode_f32_prop, decode_f32x4_prop, decode_u32_prop,
    encode_component_ref_prop, encode_f32_prop, encode_f32x4_prop, encode_u32_prop,
    validate_component_ref, validate_non_neg_rgba, ComponentCategory, ComponentSpec, FieldSpec,
    FieldValueKind,
};
use crate::scene_store::PropValue;

use super::view::{
    validate_blur, validate_cull_mode, validate_light_max_limit, validate_matcap_blend_mode,
    validate_matcap_strength, validate_normal_scale, validate_outline_width, validate_render_mode,
    validate_rim_power, validate_rim_strength, validate_shadow_border, validate_specular_strength,
    validate_unit_f32, validate_unit_rgba, validate_uv_scale_offset, LILTOON_CULL_MODE_LABELS,
    LILTOON_DEFAULT_ALPHA_CUTOFF, LILTOON_DEFAULT_AMBIENT_STRENGTH, LILTOON_DEFAULT_AS_UNLIT,
    LILTOON_DEFAULT_BASE_COLOR, LILTOON_DEFAULT_CULL_MODE, LILTOON_DEFAULT_EMISSIVE_RGBA,
    LILTOON_DEFAULT_LIGHT_MAX_LIMIT, LILTOON_DEFAULT_LIGHT_MIN_LIMIT,
    LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET, LILTOON_DEFAULT_MATCAP_BLEND_MODE,
    LILTOON_DEFAULT_MATCAP_COLOR, LILTOON_DEFAULT_MATCAP_MASK_STRENGTH,
    LILTOON_DEFAULT_MATCAP_STRENGTH, LILTOON_DEFAULT_NORMAL_SCALE,
    LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX, LILTOON_DEFAULT_OUTLINE_COLOR,
    LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE, LILTOON_DEFAULT_OUTLINE_WIDTH,
    LILTOON_DEFAULT_RENDER_MODE, LILTOON_DEFAULT_RIM_BLUR, LILTOON_DEFAULT_RIM_BORDER,
    LILTOON_DEFAULT_RIM_COLOR, LILTOON_DEFAULT_RIM_DIR_MASK, LILTOON_DEFAULT_RIM_POWER,
    LILTOON_DEFAULT_RIM_SHADE_STRENGTH, LILTOON_DEFAULT_RIM_STRENGTH,
    LILTOON_DEFAULT_SHADOW_2ND_BLUR, LILTOON_DEFAULT_SHADOW_2ND_BORDER,
    LILTOON_DEFAULT_SHADOW_2ND_COLOR, LILTOON_DEFAULT_SHADOW_2ND_STRENGTH,
    LILTOON_DEFAULT_SHADOW_BLUR, LILTOON_DEFAULT_SHADOW_BORDER, LILTOON_DEFAULT_SHADOW_COLOR,
    LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH, LILTOON_DEFAULT_SHADOW_STRENGTH,
    LILTOON_DEFAULT_SPECULAR_BLUR, LILTOON_DEFAULT_SPECULAR_BORDER, LILTOON_DEFAULT_SPECULAR_COLOR,
    LILTOON_DEFAULT_SPECULAR_METALLIC, LILTOON_DEFAULT_SPECULAR_STRENGTH,
    LILTOON_LIGHT_MAX_LIMIT_CEILING, LILTOON_MATCAP_BLEND_MODE_LABELS, LILTOON_MAX_MATCAP_STRENGTH,
    LILTOON_MAX_NORMAL_SCALE, LILTOON_MAX_OUTLINE_WIDTH, LILTOON_MAX_RIM_POWER,
    LILTOON_MAX_RIM_STRENGTH, LILTOON_MAX_SPECULAR_STRENGTH, LILTOON_MAX_UV_ST,
    LILTOON_MIN_RIM_POWER, LILTOON_MIN_SHADOW_BLUR, LILTOON_RENDER_MODE_LABELS,
};

const fn color_spec(
    field_id: u32,
    label: &'static str,
    default_value: fn() -> PropValue,
    validate: fn(&PropValue) -> bool,
) -> FieldSpec {
    FieldSpec {
        field_id,
        label,
        kind: FieldValueKind::ColorRgba,
        default_value,
        validate,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    }
}

const fn f32_spec(
    field_id: u32,
    label: &'static str,
    min: f32,
    max: f32,
    default_value: fn() -> PropValue,
    validate: fn(&PropValue) -> bool,
) -> FieldSpec {
    FieldSpec {
        field_id,
        label,
        kind: FieldValueKind::F32Range { min, max },
        default_value,
        validate,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    }
}

const fn comp_ref_spec(field_id: u32, label: &'static str, role: ComponentRole) -> FieldSpec {
    FieldSpec {
        field_id,
        label,
        kind: FieldValueKind::ComponentRef {
            accepts: Some(role),
        },
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    }
}

const fn enum_spec(
    field_id: u32,
    label: &'static str,
    labels: &'static [&'static str],
    default_value: fn() -> PropValue,
    validate: fn(&PropValue) -> bool,
) -> FieldSpec {
    FieldSpec {
        field_id,
        label,
        kind: FieldValueKind::U32Enum { labels },
        default_value,
        validate,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    }
}

/// Sparse field specifications for [`ComponentKind::LilToonMaterial`] (band `3900..=3947`).
pub static LILTOON_MATERIAL_FIELD_SPECS: &[FieldSpec] = &[
    // --- Core lighting (s-1043: 3900..=3915) ---
    color_spec(
        edit_field_id::LILTOON_BASE_COLOR,
        "Base Color",
        || PropValue::F32x4(LILTOON_DEFAULT_BASE_COLOR),
        validate_unit_rgba,
    ),
    comp_ref_spec(
        edit_field_id::LILTOON_SHADER_REF,
        "Shader Ref",
        ComponentRole::Shader,
    ),
    color_spec(
        edit_field_id::LILTOON_SHADOW_COLOR,
        "1st Shadow Color",
        || PropValue::F32x4(LILTOON_DEFAULT_SHADOW_COLOR),
        validate_unit_rgba,
    ),
    f32_spec(
        edit_field_id::LILTOON_SHADOW_STRENGTH,
        "1st Shadow Strength",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SHADOW_STRENGTH),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_SHADOW_BORDER,
        "1st Shadow Border",
        -1.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SHADOW_BORDER),
        validate_shadow_border,
    ),
    f32_spec(
        edit_field_id::LILTOON_SHADOW_BLUR,
        "1st Shadow Blur",
        LILTOON_MIN_SHADOW_BLUR,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SHADOW_BLUR),
        validate_blur,
    ),
    color_spec(
        edit_field_id::LILTOON_SHADOW_2ND_COLOR,
        "2nd Shadow Color",
        || PropValue::F32x4(LILTOON_DEFAULT_SHADOW_2ND_COLOR),
        validate_unit_rgba,
    ),
    f32_spec(
        edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
        "2nd Shadow Strength",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SHADOW_2ND_STRENGTH),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_SHADOW_2ND_BORDER,
        "2nd Shadow Border",
        -1.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SHADOW_2ND_BORDER),
        validate_shadow_border,
    ),
    f32_spec(
        edit_field_id::LILTOON_SHADOW_2ND_BLUR,
        "2nd Shadow Blur",
        LILTOON_MIN_SHADOW_BLUR,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SHADOW_2ND_BLUR),
        validate_blur,
    ),
    f32_spec(
        edit_field_id::LILTOON_AS_UNLIT,
        "As Unlit",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_AS_UNLIT),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_AMBIENT_STRENGTH,
        "Ambient Strength",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_AMBIENT_STRENGTH),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_LIGHT_MIN_LIMIT,
        "Light Min Limit",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_LIGHT_MIN_LIMIT),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_LIGHT_MAX_LIMIT,
        "Light Max Limit",
        0.0,
        LILTOON_LIGHT_MAX_LIMIT_CEILING,
        || PropValue::F32(LILTOON_DEFAULT_LIGHT_MAX_LIMIT),
        validate_light_max_limit,
    ),
    f32_spec(
        edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH,
        "Shadow Main Light",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH),
        validate_unit_f32,
    ),
    color_spec(
        edit_field_id::LILTOON_EMISSIVE_RGBA,
        "Emissive",
        || PropValue::F32x4(LILTOON_DEFAULT_EMISSIVE_RGBA),
        validate_non_neg_rgba,
    ),
    // --- Texture slots, normal scale, and main UV transform (s-1044: 3916..=3922) ---
    comp_ref_spec(
        edit_field_id::LILTOON_BASE_COLOR_TEX,
        "Base Color Tex",
        ComponentRole::Texture,
    ),
    comp_ref_spec(
        edit_field_id::LILTOON_NORMAL_TEX,
        "Normal Tex",
        ComponentRole::Texture,
    ),
    comp_ref_spec(
        edit_field_id::LILTOON_SHADOW_MASK_TEX,
        "Shadow Mask Tex",
        ComponentRole::Texture,
    ),
    comp_ref_spec(
        edit_field_id::LILTOON_EMISSION_TEX,
        "Emission Tex",
        ComponentRole::Texture,
    ),
    comp_ref_spec(
        edit_field_id::LILTOON_ALPHA_MASK_TEX,
        "Alpha Mask Tex",
        ComponentRole::Texture,
    ),
    f32_spec(
        edit_field_id::LILTOON_NORMAL_SCALE,
        "Normal Scale",
        0.0,
        LILTOON_MAX_NORMAL_SCALE,
        || PropValue::F32(LILTOON_DEFAULT_NORMAL_SCALE),
        validate_normal_scale,
    ),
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
    // --- Rim light (s-1045: 3923..=3929) ---
    color_spec(
        edit_field_id::LILTOON_RIM_COLOR,
        "Rim Color",
        || PropValue::F32x4(LILTOON_DEFAULT_RIM_COLOR),
        validate_unit_rgba,
    ),
    f32_spec(
        edit_field_id::LILTOON_RIM_STRENGTH,
        "Rim Strength",
        0.0,
        LILTOON_MAX_RIM_STRENGTH,
        || PropValue::F32(LILTOON_DEFAULT_RIM_STRENGTH),
        validate_rim_strength,
    ),
    f32_spec(
        edit_field_id::LILTOON_RIM_POWER,
        "Rim Power",
        LILTOON_MIN_RIM_POWER,
        LILTOON_MAX_RIM_POWER,
        || PropValue::F32(LILTOON_DEFAULT_RIM_POWER),
        validate_rim_power,
    ),
    f32_spec(
        edit_field_id::LILTOON_RIM_BORDER,
        "Rim Border",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_RIM_BORDER),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_RIM_BLUR,
        "Rim Blur",
        LILTOON_MIN_SHADOW_BLUR,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_RIM_BLUR),
        validate_blur,
    ),
    f32_spec(
        edit_field_id::LILTOON_RIM_DIR_MASK,
        "Rim Dir Mask",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_RIM_DIR_MASK),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_RIM_SHADE_STRENGTH,
        "Rim Shade",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_RIM_SHADE_STRENGTH),
        validate_unit_f32,
    ),
    // --- MatCap (s-1045: 3930..=3934) ---
    comp_ref_spec(
        edit_field_id::LILTOON_MATCAP_TEX,
        "MatCap Tex",
        ComponentRole::Texture,
    ),
    color_spec(
        edit_field_id::LILTOON_MATCAP_COLOR,
        "MatCap Color",
        || PropValue::F32x4(LILTOON_DEFAULT_MATCAP_COLOR),
        validate_unit_rgba,
    ),
    f32_spec(
        edit_field_id::LILTOON_MATCAP_STRENGTH,
        "MatCap Strength",
        0.0,
        LILTOON_MAX_MATCAP_STRENGTH,
        || PropValue::F32(LILTOON_DEFAULT_MATCAP_STRENGTH),
        validate_matcap_strength,
    ),
    enum_spec(
        edit_field_id::LILTOON_MATCAP_BLEND_MODE,
        "MatCap Blend",
        LILTOON_MATCAP_BLEND_MODE_LABELS,
        || PropValue::U32(LILTOON_DEFAULT_MATCAP_BLEND_MODE),
        validate_matcap_blend_mode,
    ),
    f32_spec(
        edit_field_id::LILTOON_MATCAP_MASK_STRENGTH,
        "MatCap Mask",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_MATCAP_MASK_STRENGTH),
        validate_unit_f32,
    ),
    // --- Toon Specular (s-1045: 3935..=3939) ---
    color_spec(
        edit_field_id::LILTOON_SPECULAR_COLOR,
        "Specular Color",
        || PropValue::F32x4(LILTOON_DEFAULT_SPECULAR_COLOR),
        validate_unit_rgba,
    ),
    f32_spec(
        edit_field_id::LILTOON_SPECULAR_STRENGTH,
        "Specular Strength",
        0.0,
        LILTOON_MAX_SPECULAR_STRENGTH,
        || PropValue::F32(LILTOON_DEFAULT_SPECULAR_STRENGTH),
        validate_specular_strength,
    ),
    f32_spec(
        edit_field_id::LILTOON_SPECULAR_BORDER,
        "Specular Border",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SPECULAR_BORDER),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_SPECULAR_BLUR,
        "Specular Blur",
        LILTOON_MIN_SHADOW_BLUR,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SPECULAR_BLUR),
        validate_blur,
    ),
    f32_spec(
        edit_field_id::LILTOON_SPECULAR_METALLIC,
        "Specular Metallic",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_SPECULAR_METALLIC),
        validate_unit_f32,
    ),
    // --- Render mode, culling, alpha cutoff, and outline extensions (s-1046: 3940..=3947) ---
    enum_spec(
        edit_field_id::LILTOON_RENDER_MODE,
        "Render Mode",
        LILTOON_RENDER_MODE_LABELS,
        || PropValue::U32(LILTOON_DEFAULT_RENDER_MODE),
        validate_render_mode,
    ),
    enum_spec(
        edit_field_id::LILTOON_CULL_MODE,
        "Cull Mode",
        LILTOON_CULL_MODE_LABELS,
        || PropValue::U32(LILTOON_DEFAULT_CULL_MODE),
        validate_cull_mode,
    ),
    f32_spec(
        edit_field_id::LILTOON_ALPHA_CUTOFF,
        "Alpha Cutoff",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_ALPHA_CUTOFF),
        validate_unit_f32,
    ),
    color_spec(
        edit_field_id::LILTOON_OUTLINE_COLOR,
        "Outline Color",
        || PropValue::F32x4(LILTOON_DEFAULT_OUTLINE_COLOR),
        validate_unit_rgba,
    ),
    f32_spec(
        edit_field_id::LILTOON_OUTLINE_WIDTH,
        "Outline Width",
        0.0,
        LILTOON_MAX_OUTLINE_WIDTH,
        || PropValue::F32(LILTOON_DEFAULT_OUTLINE_WIDTH),
        validate_outline_width,
    ),
    f32_spec(
        edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE,
        "Outline Dist Scale",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE),
        validate_unit_f32,
    ),
    f32_spec(
        edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX,
        "Outline Base Mix",
        0.0,
        1.0,
        || PropValue::F32(LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX),
        validate_unit_f32,
    ),
    comp_ref_spec(
        edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX,
        "Outline Width Mask",
        ComponentRole::Texture,
    ),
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
