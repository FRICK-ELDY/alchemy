//! Compile-time `39 * 100 + local_idx` band membership assertions for `LilToonMaterial` (s-1043 / s-1044 / s-1045 / s-1046).

use crate::edit_field_id::{
    component_field_id, LILTOON_ALPHA_CUTOFF, LILTOON_ALPHA_MASK_TEX, LILTOON_AMBIENT_STRENGTH,
    LILTOON_AS_UNLIT, LILTOON_BASE_COLOR, LILTOON_BASE_COLOR_TEX, LILTOON_CULL_MODE,
    LILTOON_EMISSION_TEX, LILTOON_EMISSIVE_RGBA, LILTOON_LIGHT_MAX_LIMIT, LILTOON_LIGHT_MIN_LIMIT,
    LILTOON_MAIN_UV_SCALE_OFFSET, LILTOON_MATCAP_BLEND_MODE, LILTOON_MATCAP_COLOR,
    LILTOON_MATCAP_MASK_STRENGTH, LILTOON_MATCAP_STRENGTH, LILTOON_MATCAP_TEX,
    LILTOON_NORMAL_SCALE, LILTOON_NORMAL_TEX, LILTOON_OUTLINE_BASE_COLOR_MIX,
    LILTOON_OUTLINE_COLOR, LILTOON_OUTLINE_DISTANCE_SCALE, LILTOON_OUTLINE_WIDTH,
    LILTOON_OUTLINE_WIDTH_MASK_TEX, LILTOON_RENDER_MODE, LILTOON_RIM_BLUR, LILTOON_RIM_BORDER,
    LILTOON_RIM_COLOR, LILTOON_RIM_DIR_MASK, LILTOON_RIM_POWER, LILTOON_RIM_SHADE_STRENGTH,
    LILTOON_RIM_STRENGTH, LILTOON_SHADER_REF, LILTOON_SHADOW_2ND_BLUR, LILTOON_SHADOW_2ND_BORDER,
    LILTOON_SHADOW_2ND_COLOR, LILTOON_SHADOW_2ND_STRENGTH, LILTOON_SHADOW_BLUR,
    LILTOON_SHADOW_BORDER, LILTOON_SHADOW_COLOR, LILTOON_SHADOW_MAIN_STRENGTH,
    LILTOON_SHADOW_MASK_TEX, LILTOON_SHADOW_STRENGTH, LILTOON_SPECULAR_BLUR,
    LILTOON_SPECULAR_BORDER, LILTOON_SPECULAR_COLOR, LILTOON_SPECULAR_METALLIC,
    LILTOON_SPECULAR_STRENGTH,
};

const _: () = {
    assert!(matches!(
        component_field_id(39, 0),
        Some(LILTOON_BASE_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 1),
        Some(LILTOON_SHADER_REF)
    ));
    assert!(matches!(
        component_field_id(39, 2),
        Some(LILTOON_SHADOW_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 3),
        Some(LILTOON_SHADOW_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 4),
        Some(LILTOON_SHADOW_BORDER)
    ));
    assert!(matches!(
        component_field_id(39, 5),
        Some(LILTOON_SHADOW_BLUR)
    ));
    assert!(matches!(
        component_field_id(39, 6),
        Some(LILTOON_SHADOW_2ND_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 7),
        Some(LILTOON_SHADOW_2ND_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 8),
        Some(LILTOON_SHADOW_2ND_BORDER)
    ));
    assert!(matches!(
        component_field_id(39, 9),
        Some(LILTOON_SHADOW_2ND_BLUR)
    ));
    assert!(matches!(component_field_id(39, 10), Some(LILTOON_AS_UNLIT)));
    assert!(matches!(
        component_field_id(39, 11),
        Some(LILTOON_AMBIENT_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 12),
        Some(LILTOON_LIGHT_MIN_LIMIT)
    ));
    assert!(matches!(
        component_field_id(39, 13),
        Some(LILTOON_LIGHT_MAX_LIMIT)
    ));
    assert!(matches!(
        component_field_id(39, 14),
        Some(LILTOON_SHADOW_MAIN_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 15),
        Some(LILTOON_EMISSIVE_RGBA)
    ));
    assert!(matches!(
        component_field_id(39, 16),
        Some(LILTOON_BASE_COLOR_TEX)
    ));
    assert!(matches!(
        component_field_id(39, 17),
        Some(LILTOON_NORMAL_TEX)
    ));
    assert!(matches!(
        component_field_id(39, 18),
        Some(LILTOON_SHADOW_MASK_TEX)
    ));
    assert!(matches!(
        component_field_id(39, 19),
        Some(LILTOON_EMISSION_TEX)
    ));
    assert!(matches!(
        component_field_id(39, 20),
        Some(LILTOON_ALPHA_MASK_TEX)
    ));
    assert!(matches!(
        component_field_id(39, 21),
        Some(LILTOON_NORMAL_SCALE)
    ));
    assert!(matches!(
        component_field_id(39, 22),
        Some(LILTOON_MAIN_UV_SCALE_OFFSET)
    ));
    assert!(matches!(
        component_field_id(39, 23),
        Some(LILTOON_RIM_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 24),
        Some(LILTOON_RIM_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 25),
        Some(LILTOON_RIM_POWER)
    ));
    assert!(matches!(
        component_field_id(39, 26),
        Some(LILTOON_RIM_BORDER)
    ));
    assert!(matches!(component_field_id(39, 27), Some(LILTOON_RIM_BLUR)));
    assert!(matches!(
        component_field_id(39, 28),
        Some(LILTOON_RIM_DIR_MASK)
    ));
    assert!(matches!(
        component_field_id(39, 29),
        Some(LILTOON_RIM_SHADE_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 30),
        Some(LILTOON_MATCAP_TEX)
    ));
    assert!(matches!(
        component_field_id(39, 31),
        Some(LILTOON_MATCAP_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 32),
        Some(LILTOON_MATCAP_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 33),
        Some(LILTOON_MATCAP_BLEND_MODE)
    ));
    assert!(matches!(
        component_field_id(39, 34),
        Some(LILTOON_MATCAP_MASK_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 35),
        Some(LILTOON_SPECULAR_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 36),
        Some(LILTOON_SPECULAR_STRENGTH)
    ));
    assert!(matches!(
        component_field_id(39, 37),
        Some(LILTOON_SPECULAR_BORDER)
    ));
    assert!(matches!(
        component_field_id(39, 38),
        Some(LILTOON_SPECULAR_BLUR)
    ));
    assert!(matches!(
        component_field_id(39, 39),
        Some(LILTOON_SPECULAR_METALLIC)
    ));
    assert!(matches!(
        component_field_id(39, 40),
        Some(LILTOON_RENDER_MODE)
    ));
    assert!(matches!(
        component_field_id(39, 41),
        Some(LILTOON_CULL_MODE)
    ));
    assert!(matches!(
        component_field_id(39, 42),
        Some(LILTOON_ALPHA_CUTOFF)
    ));
    assert!(matches!(
        component_field_id(39, 43),
        Some(LILTOON_OUTLINE_COLOR)
    ));
    assert!(matches!(
        component_field_id(39, 44),
        Some(LILTOON_OUTLINE_WIDTH)
    ));
    assert!(matches!(
        component_field_id(39, 45),
        Some(LILTOON_OUTLINE_DISTANCE_SCALE)
    ));
    assert!(matches!(
        component_field_id(39, 46),
        Some(LILTOON_OUTLINE_BASE_COLOR_MIX)
    ));
    assert!(matches!(
        component_field_id(39, 47),
        Some(LILTOON_OUTLINE_WIDTH_MASK_TEX)
    ));
};
