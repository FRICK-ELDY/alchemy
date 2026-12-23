//! Unit tests for `LilToonMaterial` field IDs (band `3900..=3999`, `ComponentKind = 39` · s-1043).

use super::*;

#[test]
fn lil_toon_field_ids_band_and_fail_closed() {
    let fields = [
        (0u32, edit_field_id::LILTOON_BASE_COLOR),
        (1, edit_field_id::LILTOON_SHADER_REF),
        (2, edit_field_id::LILTOON_SHADOW_COLOR),
        (3, edit_field_id::LILTOON_SHADOW_STRENGTH),
        (4, edit_field_id::LILTOON_SHADOW_BORDER),
        (5, edit_field_id::LILTOON_SHADOW_BLUR),
        (6, edit_field_id::LILTOON_SHADOW_2ND_COLOR),
        (7, edit_field_id::LILTOON_SHADOW_2ND_STRENGTH),
        (8, edit_field_id::LILTOON_SHADOW_2ND_BORDER),
        (9, edit_field_id::LILTOON_SHADOW_2ND_BLUR),
        (10, edit_field_id::LILTOON_AS_UNLIT),
        (11, edit_field_id::LILTOON_AMBIENT_STRENGTH),
        (12, edit_field_id::LILTOON_LIGHT_MIN_LIMIT),
        (13, edit_field_id::LILTOON_LIGHT_MAX_LIMIT),
        (14, edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH),
        (15, edit_field_id::LILTOON_EMISSIVE_RGBA),
        (16, edit_field_id::LILTOON_BASE_COLOR_TEX),
        (17, edit_field_id::LILTOON_NORMAL_TEX),
        (18, edit_field_id::LILTOON_SHADOW_MASK_TEX),
        (19, edit_field_id::LILTOON_EMISSION_TEX),
        (20, edit_field_id::LILTOON_ALPHA_MASK_TEX),
        (21, edit_field_id::LILTOON_NORMAL_SCALE),
        (22, edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET),
    ];

    let mut seen = std::collections::HashSet::new();
    for (local_idx, id) in fields {
        assert!(seen.insert(id), "duplicate LilToonMaterial field_id {id}");
        assert_eq!(edit_field_id::component_field_id(39, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(39, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_lil_toon_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_material_or_light_field_id(id));
        assert!(!is_shader_root_field_id(id));
        assert!(!is_texture_2d_field_id(id));
    }

    // Unassigned offsets in band 3900..=3999 and adjacent reserved bands fail closed.
    for unknown in [3899u32, 3923, 3950, 3999, 4000] {
        assert!(
            !is_lil_toon_field_id(unknown),
            "unknown id {unknown} must not match is_lil_toon_field_id"
        );
        assert!(
            !known_field_id(unknown),
            "unknown id {unknown} must fail closed in known_field_id"
        );
    }
}
