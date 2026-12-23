use super::*;
use crate::{
    decode_asset_uri, encode_asset_uri, is_valid_asset_uri, texture_color_space,
    texture_filter_mode, texture_wrap_mode,
};

#[test]
fn texture_2d_field_ids_band_and_fail_closed() {
    let fields = [
        (0u32, edit_field_id::TEXTURE_2D_ASSET_URI),
        (1, edit_field_id::TEXTURE_2D_COLOR_SPACE),
        (2, edit_field_id::TEXTURE_2D_WRAP_MODE),
        (3, edit_field_id::TEXTURE_2D_FILTER_MODE),
    ];
    let mut seen = std::collections::HashSet::new();
    for (local_idx, id) in fields {
        assert!(seen.insert(id), "duplicate Texture2D field_id {id}");
        assert_eq!(edit_field_id::component_field_id(38, local_idx), Some(id));
        assert!(edit_field_id::is_in_component_band(38, id));
        assert!(!edit_field_id::is_legacy_frozen(id));
        assert!(is_texture_2d_field_id(id));
        assert!(known_field_id(id));
        assert!(!is_static_mesh_field_id(id));
        assert!(!is_material_or_light_field_id(id));
    }

    // Unassigned offsets in band 3800..=3899 and adjacent unallocated bands fail closed.
    for unknown in [3799u32, 3804, 3850, 3899] {
        assert!(
            !is_texture_2d_field_id(unknown),
            "unknown id {unknown} must not match is_texture_2d_field_id"
        );
        assert!(
            !known_field_id(unknown),
            "unknown id {unknown} must fail closed in known_field_id"
        );
    }
    assert!(!is_texture_2d_field_id(edit_field_id::LILTOON_BASE_COLOR));
}

#[test]
fn texture_2d_enum_validators_fail_closed() {
    // Color space: 0 = sRGB, 1 = Linear.
    assert!(texture_color_space::is_valid(texture_color_space::SRGB));
    assert!(texture_color_space::is_valid(texture_color_space::LINEAR));
    assert!(!texture_color_space::is_valid(2));
    assert!(!texture_color_space::is_valid(u32::MAX));

    // Wrap mode: 0 = Repeat, 1 = Clamp, 2 = Mirror.
    assert!(texture_wrap_mode::is_valid(texture_wrap_mode::REPEAT));
    assert!(texture_wrap_mode::is_valid(texture_wrap_mode::CLAMP));
    assert!(texture_wrap_mode::is_valid(texture_wrap_mode::MIRROR));
    assert!(!texture_wrap_mode::is_valid(3));
    assert!(!texture_wrap_mode::is_valid(u32::MAX));

    // Filter mode: 0 = Linear, 1 = Nearest.
    assert!(texture_filter_mode::is_valid(texture_filter_mode::LINEAR));
    assert!(texture_filter_mode::is_valid(texture_filter_mode::NEAREST));
    assert!(!texture_filter_mode::is_valid(2));
    assert!(!texture_filter_mode::is_valid(u32::MAX));
}

#[test]
fn texture_2d_asset_uri_validation_fail_closed() {
    let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let rel = format!("alch:///blob/{hex}");
    let upper = format!(
        "alch://ASSETS.EXAMPLE.COM/blob/{}",
        hex.to_ascii_uppercase()
    );
    let expected_norm = format!("alch://assets.example.com/blob/{hex}");

    assert!(is_valid_asset_uri(""));
    assert!(is_valid_asset_uri(&rel));
    assert_eq!(decode_asset_uri(rel.as_bytes()), Some(rel.clone()));
    assert_eq!(
        encode_asset_uri(&upper).as_deref(),
        Some(expected_norm.as_bytes())
    );
    assert_eq!(decode_asset_uri(upper.as_bytes()), Some(expected_norm));

    // External HTTP(S), malformed digest, private host, query/fragment all fail closed.
    for bad in [
        "https://example.com/tex.png",
        "http://127.0.0.1/tex.png",
        "alch://127.0.0.1/blob/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "alch:///blob/not-a-64-hex",
        "alch:///vcs/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "alch:///blob/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef?x=1",
    ] {
        assert!(!is_valid_asset_uri(bad), "expected reject for {bad}");
        assert!(decode_asset_uri(bad.as_bytes()).is_none());
    }
}
