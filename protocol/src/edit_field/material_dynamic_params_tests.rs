//! Unit tests for `MATERIAL_DYNAMIC_PARAMS` (band `100..=199`) and binary pack validation (s-1050).

use crate::edit_field::{
    is_material_or_light_field_id, is_valid_material_dynamic_param_name,
    is_valid_material_dynamic_params_bytes, known_field_id, MATERIAL_DYNAMIC_PARAMS_MAGIC,
    MATERIAL_DYNAMIC_PARAMS_VERSION, MATERIAL_DYNAMIC_PARAM_TAG_COLOR,
    MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF,
    MATERIAL_DYNAMIC_PARAM_TAG_VEC4, MAX_MATERIAL_DYNAMIC_PARAMS_BYTES,
    MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES,
};
use crate::edit_field_id;

fn build_pack(entries: &[(&str, u8, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&MATERIAL_DYNAMIC_PARAMS_MAGIC);
    out.push(MATERIAL_DYNAMIC_PARAMS_VERSION);
    out.push(entries.len() as u8);
    for &(name, tag, payload) in entries {
        out.push(name.len() as u8);
        out.extend_from_slice(name.as_bytes());
        out.push(tag);
        out.extend_from_slice(payload);
    }
    out
}

#[test]
fn material_dynamic_params_field_id_registered_in_material_band() {
    assert_eq!(edit_field_id::MATERIAL_DYNAMIC_PARAMS, 101);
    assert_eq!(
        edit_field_id::component_field_id(1, 1),
        Some(edit_field_id::MATERIAL_DYNAMIC_PARAMS)
    );
    assert!(edit_field_id::is_in_component_band(
        1,
        edit_field_id::MATERIAL_DYNAMIC_PARAMS
    ));
    assert!(!edit_field_id::is_legacy_frozen(
        edit_field_id::MATERIAL_DYNAMIC_PARAMS
    ));
    assert!(is_material_or_light_field_id(
        edit_field_id::MATERIAL_DYNAMIC_PARAMS
    ));
    assert!(known_field_id(edit_field_id::MATERIAL_DYNAMIC_PARAMS));
}

#[test]
fn material_dynamic_params_valid_empty_and_typed_entries() {
    assert!(is_valid_material_dynamic_params_bytes(&[]));

    let mut color = [0u8; 16];
    for (i, v) in [0.2f32, 0.4, 0.6, 1.0].iter().enumerate() {
        color[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let mut vec4 = [0u8; 16];
    for (i, v) in [-1.5f32, 0.0, 2.5, 4.0].iter().enumerate() {
        vec4[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let float_b = 0.75f32.to_le_bytes();
    let tex_b = 42u64.to_le_bytes();

    let packed = build_pack(&[
        ("albedo_tex", MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF, &tex_b),
        ("base_tint", MATERIAL_DYNAMIC_PARAM_TAG_COLOR, &color),
        ("roughness", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &float_b),
        ("uv_st", MATERIAL_DYNAMIC_PARAM_TAG_VEC4, &vec4),
    ]);
    assert!(is_valid_material_dynamic_params_bytes(&packed));
}

#[test]
fn material_dynamic_params_rejects_malformed_headers_and_trailing_bytes() {
    // Non-canonical zero-entry header.
    let zero_header = build_pack(&[]);
    assert!(!is_valid_material_dynamic_params_bytes(&zero_header));

    // Wrong magic.
    let float_b = 1.0f32.to_le_bytes();
    let mut bad_magic = build_pack(&[("gain", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &float_b)]);
    bad_magic[0] = b'X';
    assert!(!is_valid_material_dynamic_params_bytes(&bad_magic));

    // Wrong version.
    let mut bad_ver = build_pack(&[("gain", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &float_b)]);
    bad_ver[4] = 2;
    assert!(!is_valid_material_dynamic_params_bytes(&bad_ver));

    // Trailing byte.
    let mut trailing = build_pack(&[("gain", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &float_b)]);
    trailing.push(0);
    assert!(!is_valid_material_dynamic_params_bytes(&trailing));

    // Truncated payload.
    let mut truncated = build_pack(&[("gain", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &float_b)]);
    truncated.pop();
    assert!(!is_valid_material_dynamic_params_bytes(&truncated));

    // Unknown tag.
    let unknown_tag = build_pack(&[("gain", 99, &float_b)]);
    assert!(!is_valid_material_dynamic_params_bytes(&unknown_tag));
}

#[test]
fn material_dynamic_params_rejects_non_finite_floats() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let fb = bad.to_le_bytes();
        let pack_f = build_pack(&[("gain", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &fb)]);
        assert!(!is_valid_material_dynamic_params_bytes(&pack_f));

        let mut c = [0u8; 16];
        c[8..12].copy_from_slice(&fb);
        let pack_c = build_pack(&[("tint", MATERIAL_DYNAMIC_PARAM_TAG_COLOR, &c)]);
        assert!(!is_valid_material_dynamic_params_bytes(&pack_c));

        let pack_v = build_pack(&[("vec", MATERIAL_DYNAMIC_PARAM_TAG_VEC4, &c)]);
        assert!(!is_valid_material_dynamic_params_bytes(&pack_v));
    }
}

#[test]
fn material_dynamic_params_rejects_unsorted_duplicate_and_invalid_names() {
    let fb = 1.0f32.to_le_bytes();
    // Unsorted names.
    let unsorted = build_pack(&[
        ("zeta", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &fb),
        ("alpha", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &fb),
    ]);
    assert!(!is_valid_material_dynamic_params_bytes(&unsorted));

    // Duplicate names.
    let dup = build_pack(&[
        ("alpha", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &fb),
        ("alpha", MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &fb),
    ]);
    assert!(!is_valid_material_dynamic_params_bytes(&dup));

    // Invalid identifier names.
    for bad_name in ["", "1abc", "foo-bar", "foo bar", "a\0b"] {
        assert!(!is_valid_material_dynamic_param_name(bad_name));
        let pack = build_pack(&[(bad_name, MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &fb)]);
        assert!(!is_valid_material_dynamic_params_bytes(&pack));
    }
}

#[test]
fn material_dynamic_params_enforces_entry_and_byte_ceilings() {
    let fb = 1.0f32.to_le_bytes();
    // Over entry ceiling (41 entries).
    let names: Vec<String> = (0..=MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES)
        .map(|i| format!("p_{i:02}"))
        .collect();
    let entries: Vec<(&str, u8, &[u8])> = names
        .iter()
        .map(|n| (n.as_str(), MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, &fb[..]))
        .collect();
    let too_many = build_pack(&entries);
    assert!(!is_valid_material_dynamic_params_bytes(&too_many));

    // Over max bytes (> 1024 B) even when entry count <= 40.
    let long_names: Vec<String> = (0..18)
        .map(|i| format!("param_{i:02}_{}", "a".repeat(52)))
        .collect();
    let v4 = [0u8; 16];
    let long_entries: Vec<(&str, u8, &[u8])> = long_names
        .iter()
        .map(|n| (n.as_str(), MATERIAL_DYNAMIC_PARAM_TAG_VEC4, &v4[..]))
        .collect();
    let oversized = build_pack(&long_entries);
    assert!(oversized.len() > MAX_MATERIAL_DYNAMIC_PARAMS_BYTES);
    assert!(!is_valid_material_dynamic_params_bytes(&oversized));
}
