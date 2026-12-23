//! Compile-time `39 * 100 + local_idx` band membership assertions for `LilToonMaterial` (s-1043 / s-1044).

use crate::edit_field_id::{
    component_field_id, LILTOON_ALPHA_MASK_TEX, LILTOON_AMBIENT_STRENGTH, LILTOON_AS_UNLIT,
    LILTOON_BASE_COLOR, LILTOON_BASE_COLOR_TEX, LILTOON_EMISSION_TEX, LILTOON_EMISSIVE_RGBA,
    LILTOON_LIGHT_MAX_LIMIT, LILTOON_LIGHT_MIN_LIMIT, LILTOON_MAIN_UV_SCALE_OFFSET,
    LILTOON_NORMAL_SCALE, LILTOON_NORMAL_TEX, LILTOON_SHADER_REF, LILTOON_SHADOW_2ND_BLUR,
    LILTOON_SHADOW_2ND_BORDER, LILTOON_SHADOW_2ND_COLOR, LILTOON_SHADOW_2ND_STRENGTH,
    LILTOON_SHADOW_BLUR, LILTOON_SHADOW_BORDER, LILTOON_SHADOW_COLOR, LILTOON_SHADOW_MAIN_STRENGTH,
    LILTOON_SHADOW_MASK_TEX, LILTOON_SHADOW_STRENGTH,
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
};
