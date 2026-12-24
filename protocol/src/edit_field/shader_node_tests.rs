//! Unit tests for `ShaderNode` (band `3700..=3799`, `ComponentKind = 37` · s-1047).

use super::*;

#[test]
fn shader_node_field_ids_band_and_fail_closed() {
    let fields = [
        (0u32, edit_field_id::SHADER_NODE_OP),
        (1, edit_field_id::SHADER_NODE_VALUE_TYPE),
        (2, edit_field_id::SHADER_NODE_IN_A),
        (3, edit_field_id::SHADER_NODE_IN_B),
        (4, edit_field_id::SHADER_NODE_IN_C),
        (5, edit_field_id::SHADER_NODE_IN_D),
        (6, edit_field_id::SHADER_NODE_CONST_F32X4),
        (7, edit_field_id::SHADER_NODE_PARAM_RANGE),
        (8, edit_field_id::SHADER_NODE_PARAM_U32),
        (9, edit_field_id::SHADER_NODE_TEXTURE_REF),
    ];
    let mut seen = std::collections::HashSet::new();
    for (local_idx, id) in fields {
        assert!(seen.insert(id), "duplicate ShaderNode field_id {id}");
        assert_eq!(edit_field_id::component_field_id(37, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(37, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_shader_node_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_shader_root_field_id(id));
        assert!(!is_formula_field_id(id));
        assert!(!is_texture_2d_field_id(id));
        assert!(!is_material_or_light_field_id(id));
    }

    // Unassigned offsets in band 3700..=3799 fail closed.
    for unknown in [3710u32, 3711, 3750, 3799] {
        assert!(
            !is_shader_node_field_id(unknown),
            "unassigned id {unknown} must not match is_shader_node_field_id"
        );
        assert!(
            !known_field_id(unknown),
            "unassigned id {unknown} must fail closed in known_field_id"
        );
    }
}
