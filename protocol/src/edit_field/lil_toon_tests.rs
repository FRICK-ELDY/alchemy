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
        (23, edit_field_id::LILTOON_RIM_COLOR),
        (24, edit_field_id::LILTOON_RIM_STRENGTH),
        (25, edit_field_id::LILTOON_RIM_POWER),
        (26, edit_field_id::LILTOON_RIM_BORDER),
        (27, edit_field_id::LILTOON_RIM_BLUR),
        (28, edit_field_id::LILTOON_RIM_DIR_MASK),
        (29, edit_field_id::LILTOON_RIM_SHADE_STRENGTH),
        (30, edit_field_id::LILTOON_MATCAP_TEX),
        (31, edit_field_id::LILTOON_MATCAP_COLOR),
        (32, edit_field_id::LILTOON_MATCAP_STRENGTH),
        (33, edit_field_id::LILTOON_MATCAP_BLEND_MODE),
        (34, edit_field_id::LILTOON_MATCAP_MASK_STRENGTH),
        (35, edit_field_id::LILTOON_SPECULAR_COLOR),
        (36, edit_field_id::LILTOON_SPECULAR_STRENGTH),
        (37, edit_field_id::LILTOON_SPECULAR_BORDER),
        (38, edit_field_id::LILTOON_SPECULAR_BLUR),
        (39, edit_field_id::LILTOON_SPECULAR_METALLIC),
        (40, edit_field_id::LILTOON_RENDER_MODE),
        (41, edit_field_id::LILTOON_CULL_MODE),
        (42, edit_field_id::LILTOON_ALPHA_CUTOFF),
        (43, edit_field_id::LILTOON_OUTLINE_COLOR),
        (44, edit_field_id::LILTOON_OUTLINE_WIDTH),
        (45, edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE),
        (46, edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX),
        (47, edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX),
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
    for unknown in [3899u32, 3948, 3950, 3999, 4000] {
        assert!(
            !is_lil_toon_field_id(unknown),
            "unknown id {unknown} must not match is_lil_toon_field_id"
        );
        assert!(
            !known_field_id(unknown),
            "unknown id {unknown} must fail closed in known_field_id"
        );
    }

    // MatCap blend mode wire enum validates 0..=2 and rejects unknown values fail-closed (s-1045).
    assert!(crate::matcap_blend_mode::is_valid(
        crate::matcap_blend_mode::ADD
    ));
    assert!(crate::matcap_blend_mode::is_valid(
        crate::matcap_blend_mode::MULTIPLY
    ));
    assert!(crate::matcap_blend_mode::is_valid(
        crate::matcap_blend_mode::SCREEN
    ));
    assert!(!crate::matcap_blend_mode::is_valid(3));
    assert!(!crate::matcap_blend_mode::is_valid(u32::MAX));

    // Render mode wire enum validates 0..=2 and rejects unknown values fail-closed (s-1046).
    assert!(crate::liltoon_render_mode::is_valid(
        crate::liltoon_render_mode::OPAQUE
    ));
    assert!(crate::liltoon_render_mode::is_valid(
        crate::liltoon_render_mode::CUTOUT
    ));
    assert!(crate::liltoon_render_mode::is_valid(
        crate::liltoon_render_mode::TRANSPARENT
    ));
    assert!(!crate::liltoon_render_mode::is_valid(3));
    assert!(!crate::liltoon_render_mode::is_valid(u32::MAX));

    // Cull mode wire enum validates 0..=2 and rejects unknown values fail-closed (s-1046).
    assert!(crate::liltoon_cull_mode::is_valid(
        crate::liltoon_cull_mode::BACK
    ));
    assert!(crate::liltoon_cull_mode::is_valid(
        crate::liltoon_cull_mode::FRONT
    ));
    assert!(crate::liltoon_cull_mode::is_valid(
        crate::liltoon_cull_mode::OFF
    ));
    assert!(!crate::liltoon_cull_mode::is_valid(3));
    assert!(!crate::liltoon_cull_mode::is_valid(u32::MAX));
}
