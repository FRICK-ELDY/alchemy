use super::*;

#[test]
fn flags_roundtrip_and_hash_stable() {
    let enc = encode_flags(0x11);
    assert_eq!(decode_flags(&enc), Some(0x11));
    assert_eq!(hash_flags(0x11), field_value_hash(&enc));
    assert_eq!(UNSET_FIELD_HASH, blake3_hash_32(UNSET_FIELD_HASH_DOMAIN));
}

#[test]
fn color_rejects_non_finite() {
    assert!(decode_color_rgba(&encode_color_rgba([1.0, 0.0, 0.0, 1.0])).is_some());
    let mut bad = encode_color_rgba([1.0, 0.0, 0.0, 1.0]);
    bad[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(decode_color_rgba(&bad).is_none());
}

#[test]
fn f64_pos_roundtrip_and_rejects_nan() {
    let enc = encode_f64(1.25);
    assert_eq!(decode_f64(&enc), Some(1.25));
    assert_eq!(hash_f64(1.25), field_value_hash(&enc));
    assert!(decode_f64(&f64::NAN.to_le_bytes()).is_none());
    assert!(known_field_id(edit_field_id::POS_X));
    assert_eq!(pos_field_axis(edit_field_id::POS_Y), Some(1));
}

#[test]
fn f32_and_material_light_field_ids_roundtrip() {
    let enc = encode_f32(0.75);
    assert_eq!(decode_f32(&enc), Some(0.75));
    assert_eq!(hash_f32(0.75), field_value_hash(&enc));
    assert!(decode_f32(&f32::NAN.to_le_bytes()).is_none());
    assert!(decode_f32(&f32::INFINITY.to_le_bytes()).is_none());
    assert!(decode_f32(&[0u8; 3]).is_none());

    for id in [
        edit_field_id::MATERIAL_SHADER,
        edit_field_id::MATERIAL_METALLIC,
        edit_field_id::MATERIAL_ROUGHNESS,
        edit_field_id::MATERIAL_EMISSIVE_RGBA,
        edit_field_id::LIGHT_KIND,
        edit_field_id::LIGHT_COLOR_RGBA,
        edit_field_id::LIGHT_RANGE,
        edit_field_id::LIGHT_SPOT_ANGLES,
    ] {
        assert!(known_field_id(id), "expected known_field_id({id})");
        assert!(is_material_or_light_field_id(id));
        assert!(!is_pos_field_id(id));
    }
}

#[test]
fn entity_and_component_ref_roundtrip_and_hash() {
    let e = encode_entity_ref(42);
    assert_eq!(decode_entity_ref(&e), Some(42));
    assert_eq!(hash_entity_ref(42), field_value_hash(&e));
    assert!(decode_entity_ref(&[0u8; 3]).is_none());

    let c = encode_component_ref(9001);
    assert_eq!(decode_component_ref(&c), Some(9001));
    assert_eq!(hash_component_ref(9001), field_value_hash(&c));
    assert!(decode_component_ref(&[0u8; 7]).is_none());
}

#[test]
fn edit_field_id_numbering_bands_and_known_field_id_frozen_range() {
    // Every existing constant lies in the closed legacy frozen band 1..=99 (s-769).
    let all_legacy_constants = [
        edit_field_id::FLAGS,
        edit_field_id::COLOR_RGBA,
        edit_field_id::BLAKE3,
        edit_field_id::POS_X,
        edit_field_id::POS_Y,
        edit_field_id::POS_Z,
        edit_field_id::HALF_EXTENT,
        edit_field_id::NODE_NAME,
        edit_field_id::NODE_ACTIVE,
        edit_field_id::MATERIAL_SHADER,
        edit_field_id::MATERIAL_METALLIC,
        edit_field_id::MATERIAL_ROUGHNESS,
        edit_field_id::MATERIAL_EMISSIVE_RGBA,
        edit_field_id::PRIMITIVE_KIND,
        edit_field_id::LIGHT_KIND,
        edit_field_id::LIGHT_COLOR_RGBA,
        edit_field_id::LIGHT_RANGE,
        edit_field_id::LIGHT_SPOT_ANGLES,
        edit_field_id::ROT_QUAT,
        edit_field_id::SCALE_X,
        edit_field_id::SCALE_Y,
        edit_field_id::SCALE_Z,
        edit_field_id::LOGIC_KIND,
        edit_field_id::LOGIC_SOURCE_ENTITY,
        edit_field_id::LOGIC_SOURCE_COMPONENT,
        edit_field_id::LOGIC_TARGET_ENTITY,
        edit_field_id::LOGIC_TARGET_COMPONENT,
        edit_field_id::LOGIC_TARGET_OP,
        edit_field_id::LOGIC_COMPARE_OP,
        edit_field_id::LOGIC_VALUE_A,
        edit_field_id::LOGIC_VALUE_B,
        edit_field_id::LOGIC_PULSE,
        edit_field_id::EDIT_SCOPE_OWNER_SUB,
        edit_field_id::GRABBABLE_SCALABLE,
        edit_field_id::BOX_MESH_SIZE,
        edit_field_id::BOX_MESH_UV_SCALE,
        edit_field_id::MESH_RENDERER_MESH,
        edit_field_id::MESH_RENDERER_MATERIAL,
        edit_field_id::BOX_COLLIDER_SIZE,
    ];
    let mut seen = std::collections::HashSet::new();
    for id in all_legacy_constants {
        assert!(
            seen.insert(id),
            "duplicate legacy edit_field_id constant {id}"
        );
        assert!(
            edit_field_id::is_legacy_frozen(id),
            "legacy constant {id} must be in 1..=99"
        );
    }

    // Component-scoped bands introduced in s-772 (`k=9` SphereMesh, `k=10` SphereCollider).
    let sphere_fields = [
        (9u16, edit_field_id::SPHERE_MESH_RADIUS),
        (9u16, edit_field_id::SPHERE_MESH_SEGMENTS),
        (10u16, edit_field_id::SPHERE_COLLIDER_RADIUS),
    ];
    for (kind_disc, id) in sphere_fields {
        assert!(
            !edit_field_id::is_legacy_frozen(id),
            "new sphere field {id} must not occupy legacy frozen 1..=99"
        );
        assert!(
            edit_field_id::is_in_component_band(kind_disc, id),
            "field {id} must lie in component band for kind {kind_disc}"
        );
        assert!(known_field_id(id), "expected known_field_id({id})");
        assert!(is_procedural_sphere_field_id(id));
    }

    // UIX component bands (`k=11..=16` → `1100..=1699`, `k=20..=22` → `2000..=2299`; s-866).
    let ui_fields = [
        (11u16, edit_field_id::UI_CANVAS_WIDTH_M),
        (11u16, edit_field_id::UI_CANVAS_HEIGHT_M),
        (11u16, edit_field_id::UI_CANVAS_RES_X),
        (11u16, edit_field_id::UI_CANVAS_RES_Y),
        (11u16, edit_field_id::UI_CANVAS_BG_COLOR),
        (11u16, edit_field_id::UI_CANVAS_INTERACTABLE),
        (11u16, edit_field_id::UI_CANVAS_COLLIDER),
        (12u16, edit_field_id::UI_RECT_ANCHORS),
        (12u16, edit_field_id::UI_RECT_OFFSETS),
        (13u16, edit_field_id::VERTICAL_LAYOUT_SPACING),
        (13u16, edit_field_id::VERTICAL_LAYOUT_PADDING),
        (13u16, edit_field_id::VERTICAL_LAYOUT_ALIGN),
        (14u16, edit_field_id::UI_IMAGE_COLOR),
        (14u16, edit_field_id::UI_IMAGE_BORDER_COLOR),
        (14u16, edit_field_id::UI_IMAGE_CORNER_RADIUS),
        (14u16, edit_field_id::UI_IMAGE_BORDER_WIDTH),
        (15u16, edit_field_id::UI_TEXT_CONTENT),
        (15u16, edit_field_id::UI_TEXT_COLOR),
        (15u16, edit_field_id::UI_TEXT_SIZE),
        (15u16, edit_field_id::UI_TEXT_ALIGN),
        (16u16, edit_field_id::UI_BUTTON_HOVER_COLOR),
        (16u16, edit_field_id::UI_BUTTON_PRESS_COLOR),
        (16u16, edit_field_id::UI_BUTTON_PULSE),
        (20u16, edit_field_id::HORIZONTAL_LAYOUT_SPACING),
        (20u16, edit_field_id::HORIZONTAL_LAYOUT_PADDING),
        (20u16, edit_field_id::HORIZONTAL_LAYOUT_ALIGN),
        (21u16, edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH),
        (21u16, edit_field_id::LAYOUT_ELEMENT_MIN_HEIGHT),
        (21u16, edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH),
        (21u16, edit_field_id::LAYOUT_ELEMENT_PREFERRED_HEIGHT),
        (21u16, edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH),
        (21u16, edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_HEIGHT),
        (21u16, edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT),
        (22u16, edit_field_id::MASK_SHOW_MASK_GRAPHIC),
    ];
    for (kind_disc, id) in ui_fields {
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(edit_field_id::is_in_component_band(kind_disc, id));
        assert!(known_field_id(id));
        assert!(is_ui_field_id(id));
    }
    // Retired UI_LAYOUT_DIRECTION (1300) must fail closed.
    assert!(!known_field_id(1300));
    assert!(!is_ui_field_id(1300));

    // RigidBody component band (`k=17` → `1700..=1799`; s-787 / s-789).
    let rigid_body_fields = [
        (17u16, edit_field_id::RIGID_BODY_MOTION_TYPE),
        (17u16, edit_field_id::RIGID_BODY_MASS),
        (17u16, edit_field_id::RIGID_BODY_GRAVITY_SCALE),
        (17u16, edit_field_id::RIGID_BODY_LINEAR_DAMPING),
    ];
    for (kind_disc, id) in rigid_body_fields {
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(edit_field_id::is_in_component_band(kind_disc, id));
        assert!(known_field_id(id), "expected known_field_id({id})");
        assert!(is_rigid_body_field_id(id));
    }

    // QuadMesh component band (`k=18` → `1800..=1899`; s-812).
    let quad_mesh_fields = [
        (18u16, edit_field_id::QUAD_MESH_WIDTH),
        (18u16, edit_field_id::QUAD_MESH_DEPTH),
    ];
    for (kind_disc, id) in quad_mesh_fields {
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(edit_field_id::is_in_component_band(kind_disc, id));
        assert!(known_field_id(id), "expected known_field_id({id})");
        assert!(is_procedural_quad_field_id(id));
    }

    // PlanarMirror component band (`k=48` → `4800..=4899`).
    let planar_mirror_fields = [
        (48u16, edit_field_id::PLANAR_MIRROR_MAX_DISTANCE),
        (48u16, edit_field_id::PLANAR_MIRROR_RESOLUTION_SCALE),
        (48u16, edit_field_id::PLANAR_MIRROR_LAYER_MODE),
    ];
    for (kind_disc, id) in planar_mirror_fields {
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(edit_field_id::is_in_component_band(kind_disc, id));
        assert!(known_field_id(id), "expected known_field_id({id})");
        assert!(is_planar_mirror_field_id(id));
    }

    // StaticMesh component band (`k=19` → `1900..=1999`; s-814).
    let static_mesh_fields = [(19u16, edit_field_id::STATIC_MESH_ASSET_URI)];
    for (kind_disc, id) in static_mesh_fields {
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(edit_field_id::is_in_component_band(kind_disc, id));
        assert!(known_field_id(id), "expected known_field_id({id})");
        assert!(is_static_mesh_field_id(id));
    }

    // BoxCollider post-s-769 component band (`k=8` → `800..=899`; s-883).
    assert!(!edit_field_id::is_legacy_frozen(
        edit_field_id::BOX_COLLIDER_OFFSET
    ));
    assert!(edit_field_id::is_in_component_band(
        8,
        edit_field_id::BOX_COLLIDER_OFFSET
    ));
    assert!(known_field_id(edit_field_id::BOX_COLLIDER_OFFSET));
    assert!(is_procedural_box_field_id(
        edit_field_id::BOX_COLLIDER_OFFSET
    ));

    // Every known_field_id must lie either in legacy frozen 1..=99 or in an allocated
    // component band (100..=199, 700..=3499, 3600..=3999, 4100..=4899).
    assert!(!known_field_id(0));
    for id in 1..=4900 {
        if known_field_id(id) {
            assert!(
                edit_field_id::is_legacy_frozen(id)
                    || edit_field_id::is_in_component_band(1, id)
                    || (7u16..=34u16).any(|k| edit_field_id::is_in_component_band(k, id))
                    || edit_field_id::is_in_component_band(36, id)
                    || edit_field_id::is_in_component_band(37, id)
                    || edit_field_id::is_in_component_band(38, id)
                    || edit_field_id::is_in_component_band(39, id)
                    || (41u16..=48u16).any(|k| edit_field_id::is_in_component_band(k, id)),
                "known_field_id({id}) outside frozen 1..=99 and registered component bands"
            );
        }
    }

    // Legacy frozen band boundaries (closed 1..=99).
    assert!(!edit_field_id::is_legacy_frozen(0));
    assert!(edit_field_id::is_legacy_frozen(1));
    assert!(edit_field_id::is_legacy_frozen(99));
    assert!(!edit_field_id::is_legacy_frozen(100));

    // Component band helper: k == 0 and local_idx >= 100 are rejected fail-closed.
    assert_eq!(edit_field_id::component_field_id(0, 0), None);
    assert_eq!(edit_field_id::component_field_id(0, 1), None);
    assert_eq!(edit_field_id::component_field_id(0, 99), None);
    assert_eq!(edit_field_id::component_field_id(1, 0), Some(100));
    assert_eq!(edit_field_id::component_field_id(1, 99), Some(199));
    assert_eq!(edit_field_id::component_field_id(1, 100), None);
    assert_eq!(edit_field_id::component_field_id(8, 0), Some(800));
    assert_eq!(edit_field_id::component_field_id(9, 0), Some(900));
    assert_eq!(edit_field_id::component_field_id(9, 99), Some(999));
    assert_eq!(edit_field_id::component_field_id(9, 100), None);
    assert_eq!(
        edit_field_id::component_field_id(u16::MAX, 99),
        Some((u16::MAX as u32) * 100 + 99)
    );

    // Component band membership (closed k*100..=k*100+99, k >= 1).
    assert!(!edit_field_id::is_in_component_band(0, 0));
    assert!(!edit_field_id::is_in_component_band(0, 1));
    assert!(!edit_field_id::is_in_component_band(0, 99));
    assert!(!edit_field_id::is_in_component_band(1, 99));
    assert!(edit_field_id::is_in_component_band(1, 100));
    assert!(edit_field_id::is_in_component_band(1, 199));
    assert!(!edit_field_id::is_in_component_band(1, 200));
    assert!(edit_field_id::is_in_component_band(9, 900));
    assert!(edit_field_id::is_in_component_band(9, 999));
    assert!(!edit_field_id::is_in_component_band(9, 1000));
}

#[test]
fn ui_text_codec_enforces_utf8_max_len_and_no_control_chars() {
    assert_eq!(
        encode_ui_text("Hello UIX").as_deref(),
        Some(b"Hello UIX".as_slice())
    );
    assert_eq!(decode_ui_text(b"Hello UIX"), Some("Hello UIX"));
    assert_eq!(
        decode_ui_text("日本語ラベル".as_bytes()),
        Some("日本語ラベル")
    );
    let max_ok = "a".repeat(MAX_UI_TEXT_BYTES);
    assert!(is_valid_ui_text(&max_ok));
    assert_eq!(decode_ui_text(max_ok.as_bytes()), Some(max_ok.as_str()));
    let too_long = "a".repeat(MAX_UI_TEXT_BYTES + 1);
    assert!(!is_valid_ui_text(&too_long));
    assert!(encode_ui_text(&too_long).is_none());
    assert!(decode_ui_text(too_long.as_bytes()).is_none());
    assert!(encode_ui_text("bad\nline").is_none());
    assert!(encode_ui_text("bad\x00null").is_none());
    assert!(encode_ui_text("bad\x7fdel").is_none());
    assert!(decode_ui_text(&[0xFF, 0xFE]).is_none());
}

#[test]
fn uix_wave3_interaction_field_ids_stay_in_bands_and_known() {
    let cases: &[(u16, &[u32])] = &[
        (
            23,
            &[
                edit_field_id::CHECKBOX_CHECKED,
                edit_field_id::CHECKBOX_CHECK_COLOR,
                edit_field_id::CHECKBOX_HOVER_COLOR,
            ],
        ),
        (
            24,
            &[
                edit_field_id::SLIDER_VALUE,
                edit_field_id::SLIDER_MIN,
                edit_field_id::SLIDER_MAX,
                edit_field_id::SLIDER_WHOLE_NUMBERS,
                edit_field_id::SLIDER_DIRECTION,
                edit_field_id::SLIDER_FILL_COLOR,
                edit_field_id::SLIDER_HANDLE_COLOR,
            ],
        ),
        (
            25,
            &[
                edit_field_id::SCROLL_RECT_HORIZONTAL,
                edit_field_id::SCROLL_RECT_VERTICAL,
                edit_field_id::SCROLL_RECT_CONTENT_WIDTH,
                edit_field_id::SCROLL_RECT_CONTENT_HEIGHT,
                edit_field_id::SCROLL_RECT_SENSITIVITY,
            ],
        ),
        (
            26,
            &[
                edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS,
                edit_field_id::INTERACTION_BLOCK_CURSOR_KIND,
            ],
        ),
        (
            27,
            &[
                edit_field_id::OUTLINED_ARC_START_ANGLE,
                edit_field_id::OUTLINED_ARC_SWEEP_ANGLE,
                edit_field_id::OUTLINED_ARC_INNER_RADIUS,
                edit_field_id::OUTLINED_ARC_OUTER_RADIUS,
                edit_field_id::OUTLINED_ARC_FILL_COLOR,
                edit_field_id::OUTLINED_ARC_BORDER_COLOR,
                edit_field_id::OUTLINED_ARC_BORDER_WIDTH,
            ],
        ),
        (
            28,
            &[
                edit_field_id::ARC_LAYOUT_START_ANGLE,
                edit_field_id::ARC_LAYOUT_TOTAL_ARC,
                edit_field_id::ARC_LAYOUT_SEPARATION,
                edit_field_id::ARC_LAYOUT_INNER_RADIUS,
                edit_field_id::ARC_LAYOUT_OUTER_RADIUS,
                edit_field_id::ARC_LAYOUT_CLOCKWISE,
                edit_field_id::ARC_LAYOUT_LABEL_RADIUS,
            ],
        ),
        (
            29,
            &[
                edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY,
                edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
            ],
        ),
    ];
    for &(disc, ids) in cases {
        for &id in ids {
            assert!(
                edit_field_id::is_in_component_band(disc, id),
                "field_id {id} must lie in band {disc}*100..={}*100+99",
                disc
            );
            assert!(is_ui_field_id(id), "expected is_ui_field_id({id})");
            assert!(known_field_id(id), "expected known_field_id({id})");
        }
    }
}

#[test]
fn ui_canvas_collider_field_id_and_component_ref_codec() {
    assert_eq!(edit_field_id::UI_CANVAS_COLLIDER, 1106);
    assert_eq!(
        edit_field_id::component_field_id(11, 6),
        Some(edit_field_id::UI_CANVAS_COLLIDER)
    );
    assert!(is_ui_field_id(edit_field_id::UI_CANVAS_COLLIDER));
    assert!(known_field_id(edit_field_id::UI_CANVAS_COLLIDER));

    let enc_unset = encode_component_ref(0);
    assert_eq!(enc_unset, [0u8; 8]);
    assert_eq!(decode_component_ref(&enc_unset), Some(0));

    let cid: u64 = 0x0102_0304_0506_0708;
    let enc = encode_component_ref(cid);
    assert_eq!(enc, cid.to_le_bytes());
    assert_eq!(decode_component_ref(&enc), Some(cid));

    // Non-8-byte payloads fail closed.
    assert_eq!(decode_component_ref(&[]), None);
    assert_eq!(decode_component_ref(&[0u8; 4]), None);
    assert_eq!(decode_component_ref(&[0u8; 7]), None);
    assert_eq!(decode_component_ref(&[0u8; 9]), None);
}

#[test]
fn scene_inspector_field_ids_band_and_fail_closed() {
    assert_eq!(edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY, 2900);
    assert_eq!(edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY, 2901);
    assert_eq!(
        edit_field_id::component_field_id(29, 0),
        Some(edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY)
    );
    assert_eq!(
        edit_field_id::component_field_id(29, 1),
        Some(edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY)
    );
    assert!(is_ui_field_id(edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY));
    assert!(is_ui_field_id(
        edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY
    ));
    assert!(known_field_id(edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY));
    assert!(known_field_id(
        edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY
    ));
    // Unassigned offsets in band 2900..=2999 fail closed.
    assert!(!is_ui_field_id(2902));
    assert!(!known_field_id(2902));
    assert!(!known_field_id(2999));

    let enc = encode_entity_ref(42);
    assert_eq!(enc, 42u32.to_le_bytes());
    assert_eq!(decode_entity_ref(&enc), Some(42));
    assert_eq!(decode_entity_ref(&[]), None);
    assert_eq!(decode_entity_ref(&[0u8; 3]), None);
    assert_eq!(decode_entity_ref(&[0u8; 5]), None);
}

#[test]
fn formula_root_and_node_field_ids_band_and_fail_closed() {
    let root_fields = [
        (0u32, edit_field_id::FORMULA_ROOT_UNPACKED),
        (1, edit_field_id::FORMULA_ROOT_ENABLED),
        (2, edit_field_id::FORMULA_ROOT_SCHEMA_VERSION),
    ];
    let mut seen = std::collections::HashSet::new();
    for (local_idx, id) in root_fields {
        assert!(seen.insert(id), "duplicate FormulaRoot field_id {id}");
        assert_eq!(edit_field_id::component_field_id(31, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(31, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_formula_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_logic_field_id(id));
        assert!(!is_ui_field_id(id));
    }

    let node_fields = [
        (0u32, edit_field_id::FORMULA_NODE_OP),
        (1, edit_field_id::FORMULA_NODE_VALUE_TYPE),
        (2, edit_field_id::FORMULA_NODE_IN_A),
        (3, edit_field_id::FORMULA_NODE_IN_B),
        (4, edit_field_id::FORMULA_NODE_IN_C),
        (5, edit_field_id::FORMULA_NODE_IMPULSE_IN),
        (6, edit_field_id::FORMULA_NODE_SOURCE_ENTITY),
        (7, edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID),
        (8, edit_field_id::FORMULA_NODE_TARGET_ENTITY),
        (9, edit_field_id::FORMULA_NODE_TARGET_COMPONENT),
        (10, edit_field_id::FORMULA_NODE_TARGET_FIELD_ID),
        (11, edit_field_id::FORMULA_NODE_FIELD_CHANNEL),
        (12, edit_field_id::FORMULA_NODE_CONST_F32X4),
        (13, edit_field_id::FORMULA_NODE_CONST_U32),
        (14, edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT),
    ];
    for (local_idx, id) in node_fields {
        assert!(seen.insert(id), "duplicate FormulaNode field_id {id}");
        assert_eq!(edit_field_id::component_field_id(32, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(32, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_formula_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_logic_field_id(id));
        assert!(!is_ui_field_id(id));
    }

    // Unassigned offsets in bands 3000..=3099 (ContextRadialRoot), 3100..=3199, 3200..=3299, and 3500+ fail closed.
    for unknown in [3000u32, 3099, 3103, 3199, 3215, 3299, 3500] {
        assert!(
            !is_formula_field_id(unknown),
            "unknown id {unknown} must not match is_formula_field_id"
        );
        assert!(
            !known_field_id(unknown),
            "unknown id {unknown} must fail closed in known_field_id"
        );
    }
}

#[test]
fn flux_tool_reserved_band_4000_to_4099_fails_closed() {
    // ComponentKind::FluxTool = 40 is a marker-only component; band 4000..=4099 is reserved
    // with zero assigned edit_field_id constants so every offset fails closed (s-1058).
    assert_eq!(edit_field_id::component_field_id(40, 0), Some(4000));
    assert_eq!(edit_field_id::component_field_id(40, 99), Some(4099));
    assert_eq!(edit_field_id::component_field_id(40, 100), None);
    assert!(edit_field_id::is_in_component_band(40, 4000));
    assert!(edit_field_id::is_in_component_band(40, 4099));
    assert!(!edit_field_id::is_in_component_band(40, 3999));
    assert!(!edit_field_id::is_in_component_band(40, 4100));
    assert!(!edit_field_id::is_legacy_frozen(4000));

    for reserved in [4000u32, 4001, 4050, 4099] {
        assert!(
            !known_field_id(reserved),
            "marker-only FluxTool reserved field_id {reserved} must fail closed"
        );
        assert!(!is_formula_field_id(reserved));
        assert!(!is_ui_field_id(reserved));
        assert!(!is_logic_field_id(reserved));
    }
}

#[test]
fn node_browser_band_4100_to_4199_and_domain_validation() {
    assert_eq!(
        edit_field_id::component_field_id(41, 0),
        Some(edit_field_id::NODE_BROWSER_DOMAIN)
    );
    assert_eq!(
        edit_field_id::component_field_id(41, 1),
        Some(edit_field_id::NODE_BROWSER_CATEGORY_HASH)
    );
    assert!(edit_field_id::is_in_component_band(
        41,
        edit_field_id::NODE_BROWSER_DOMAIN
    ));
    assert!(edit_field_id::is_in_component_band(
        41,
        edit_field_id::NODE_BROWSER_CATEGORY_HASH
    ));
    assert!(is_ui_field_id(edit_field_id::NODE_BROWSER_DOMAIN));
    assert!(is_ui_field_id(edit_field_id::NODE_BROWSER_CATEGORY_HASH));
    assert!(known_field_id(edit_field_id::NODE_BROWSER_DOMAIN));
    assert!(known_field_id(edit_field_id::NODE_BROWSER_CATEGORY_HASH));

    for unassigned in [4102u32, 4150, 4199] {
        assert!(
            !known_field_id(unassigned),
            "unassigned NodeBrowser field_id {unassigned} must fail closed"
        );
        assert!(!is_ui_field_id(unassigned));
    }

    assert!(crate::node_browser_domain::is_valid(
        crate::node_browser_domain::FORMULA
    ));
    assert!(crate::node_browser_domain::is_valid(
        crate::node_browser_domain::SHADER
    ));
    assert!(!crate::node_browser_domain::is_valid(2));
    assert!(!crate::node_browser_domain::is_valid(u32::MAX));
}

#[test]
fn mesh_renderer_materials_band_700_and_codec_bounds() {
    // ComponentKind::MeshRenderer = 7 -> band 700..=799; MESH_RENDERER_MATERIALS = 700 (s-1103).
    assert_eq!(
        edit_field_id::component_field_id(7, 0),
        Some(edit_field_id::MESH_RENDERER_MATERIALS)
    );
    assert_eq!(edit_field_id::MESH_RENDERER_MATERIALS, 700);
    assert!(edit_field_id::is_in_component_band(
        7,
        edit_field_id::MESH_RENDERER_MATERIALS
    ));
    assert!(!edit_field_id::is_legacy_frozen(
        edit_field_id::MESH_RENDERER_MATERIALS
    ));
    assert!(is_procedural_box_field_id(
        edit_field_id::MESH_RENDERER_MATERIALS
    ));
    assert!(known_field_id(edit_field_id::MESH_RENDERER_MATERIALS));
    // Legacy frozen MESH_RENDERER_MATERIAL = 64 stays intact.
    assert!(edit_field_id::is_legacy_frozen(
        edit_field_id::MESH_RENDERER_MATERIAL
    ));
    assert!(known_field_id(edit_field_id::MESH_RENDERER_MATERIAL));

    // Unassigned offsets 701..=799 fail closed.
    for unassigned in 701u32..=799 {
        assert!(
            !known_field_id(unassigned),
            "unassigned MeshRenderer field_id {unassigned} must fail closed"
        );
        assert!(!is_procedural_box_field_id(unassigned));
    }

    // Empty array is valid.
    let empty_bytes = match encode_component_ref_list(&[]) {
        Some(b) => b,
        None => panic!("empty component ref list must encode"),
    };
    assert!(empty_bytes.is_empty());
    assert!(is_valid_mesh_material_slots_bytes(&empty_bytes));
    assert_eq!(decode_component_ref_list(&empty_bytes), Some(vec![]));

    // 1 slot and MAX_MESH_MATERIAL_SLOTS (16) slots roundtrip cleanly.
    let one = [42u64];
    let one_bytes = match encode_component_ref_list(&one) {
        Some(b) => b,
        None => panic!("single-slot list must encode"),
    };
    assert_eq!(one_bytes.len(), 8);
    assert_eq!(decode_component_ref_list(&one_bytes), Some(one.to_vec()));

    let max_refs: Vec<u64> = (1..=(MAX_MESH_MATERIAL_SLOTS as u64)).collect();
    let max_bytes = match encode_component_ref_list(&max_refs) {
        Some(b) => b,
        None => panic!("MAX_MESH_MATERIAL_SLOTS list must encode"),
    };
    assert_eq!(max_bytes.len(), MAX_MESH_MATERIAL_SLOTS_BYTES);
    assert!(is_valid_mesh_material_slots_bytes(&max_bytes));
    assert_eq!(decode_component_ref_list(&max_bytes), Some(max_refs));

    // Over-limit (> MAX_MESH_MATERIAL_SLOTS) fails closed on both encode and decode.
    let over_refs = vec![1u64; MAX_MESH_MATERIAL_SLOTS + 1];
    assert!(encode_component_ref_list(&over_refs).is_none());
    let over_bytes = vec![0u8; (MAX_MESH_MATERIAL_SLOTS + 1) * 8];
    assert!(!is_valid_mesh_material_slots_bytes(&over_bytes));
    assert!(decode_component_ref_list(&over_bytes).is_none());

    // Non-multiple of 8 bytes fails closed.
    for bad_len in [1usize, 4, 7, 9, 15, MAX_MESH_MATERIAL_SLOTS_BYTES - 1] {
        let bad = vec![0u8; bad_len];
        assert!(
            !is_valid_mesh_material_slots_bytes(&bad),
            "len {bad_len} must fail closed"
        );
        assert!(decode_component_ref_list(&bad).is_none());
    }
}

#[test]
fn uix_phase_b_field_ids_and_bands() {
    let assigned = [
        (42u16, 0u32, edit_field_id::TEXT_FIELD_TEXT),
        (42, 1, edit_field_id::TEXT_FIELD_PLACEHOLDER),
        (42, 2, edit_field_id::TEXT_FIELD_MAX_CHARS),
        (42, 3, edit_field_id::TEXT_FIELD_IS_PASSWORD),
        (42, 4, edit_field_id::TEXT_FIELD_READ_ONLY),
        (42, 5, edit_field_id::TEXT_FIELD_TEXT_COLOR),
        (42, 6, edit_field_id::TEXT_FIELD_CARET_COLOR),
        (42, 7, edit_field_id::TEXT_FIELD_SELECTION_COLOR),
        (42, 8, edit_field_id::TEXT_FIELD_FONT_SIZE),
        (43, 0, edit_field_id::MODAL_OVERLAY_ACTIVE),
        (43, 1, edit_field_id::MODAL_OVERLAY_DIM_COLOR),
        (43, 2, edit_field_id::MODAL_OVERLAY_CLOSE_ON_BACKDROP),
        (43, 3, edit_field_id::MODAL_OVERLAY_Z_ORDER),
        (44, 0, edit_field_id::GRID_LAYOUT_CELL_SIZE),
        (44, 1, edit_field_id::GRID_LAYOUT_PADDING),
        (44, 2, edit_field_id::GRID_LAYOUT_COLUMNS),
        (44, 3, edit_field_id::GRID_LAYOUT_ALIGN),
        (45, 0, edit_field_id::CONTENT_SIZE_FITTER_HORIZONTAL),
        (45, 1, edit_field_id::CONTENT_SIZE_FITTER_VERTICAL),
    ];
    for (disc, local, fid) in assigned {
        assert_eq!(edit_field_id::component_field_id(disc, local), Some(fid));
        assert!(edit_field_id::is_in_component_band(disc, fid));
        assert!(is_ui_field_id(fid));
        assert!(known_field_id(fid));
    }
    for unassigned in [4209u32, 4299, 4304, 4399, 4404, 4499, 4502, 4599] {
        assert!(!known_field_id(unassigned));
        assert!(!is_ui_field_id(unassigned));
    }
}
