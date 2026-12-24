//! Unit tests for `MATERIAL_SHADER_REF` (band `100..=199`) and `ShaderRoot`
//! (band `3600..=3699`, `ComponentKind = 36` · s-1041).

use super::*;
use crate::shader_mode;

#[test]
fn material_shader_ref_band_and_fail_closed() {
    assert_eq!(edit_field_id::MATERIAL_SHADER_REF, 100);
    assert_eq!(
        edit_field_id::component_field_id(1, 0),
        Some(edit_field_id::MATERIAL_SHADER_REF)
    );
    assert!(edit_field_id::is_in_component_band(
        1,
        edit_field_id::MATERIAL_SHADER_REF
    ));
    assert!(!edit_field_id::is_legacy_frozen(
        edit_field_id::MATERIAL_SHADER_REF
    ));
    assert!(is_material_or_light_field_id(
        edit_field_id::MATERIAL_SHADER_REF
    ));
    assert!(known_field_id(edit_field_id::MATERIAL_SHADER_REF));
    assert!(!is_shader_root_field_id(edit_field_id::MATERIAL_SHADER_REF));

    // Unassigned offsets in Material band 102..=199 fail closed
    // (100 = MATERIAL_SHADER_REF, 101 = MATERIAL_DYNAMIC_PARAMS).
    for unknown in [102u32, 150, 199] {
        assert!(!is_material_or_light_field_id(unknown));
        assert!(!known_field_id(unknown));
    }
}

#[test]
fn shader_root_field_ids_band_and_fail_closed() {
    let fields = [
        (0u32, edit_field_id::SHADER_ROOT_MODE),
        (1, edit_field_id::SHADER_ROOT_UNPACKED),
        (2, edit_field_id::SHADER_ROOT_SCHEMA_VERSION),
    ];
    let mut seen = std::collections::HashSet::new();
    for (local_idx, id) in fields {
        assert!(seen.insert(id), "duplicate ShaderRoot field_id {id}");
        assert_eq!(edit_field_id::component_field_id(36, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(36, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_shader_root_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_material_or_light_field_id(id));
        assert!(!is_texture_2d_field_id(id));
        assert!(!is_formula_field_id(id));
    }

    // Unassigned offsets in band 3600..=3699 and adjacent reserved bands fail closed.
    for unknown in [3599u32, 3603, 3650, 3699] {
        assert!(
            !is_shader_root_field_id(unknown),
            "unknown id {unknown} must not match is_shader_root_field_id"
        );
        assert!(
            !known_field_id(unknown),
            "unknown id {unknown} must fail closed in known_field_id"
        );
    }

    // shader_mode enum bounds.
    assert!(shader_mode::is_valid(shader_mode::PBS));
    assert!(shader_mode::is_valid(shader_mode::LIL_TOON));
    assert!(shader_mode::is_valid(shader_mode::DUAL_AST));
    assert!(!shader_mode::is_valid(3));
    assert!(!shader_mode::is_valid(u32::MAX));
}
