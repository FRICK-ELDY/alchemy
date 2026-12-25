//! Unit tests for `AvatarRoot` (`4600..`) and `AvatarWearer` (`4700..`) wire field contracts (s-1148).

use super::{
    decode_avatar_eye_height_m, decode_avatar_owner_sub, decode_avatar_schema_version,
    encode_avatar_eye_height_m, encode_avatar_owner_sub, encode_avatar_schema_version,
    is_avatar_field_id, is_valid_avatar_eye_height_m, is_valid_avatar_owner_sub,
    is_valid_avatar_schema_version, is_valid_non_empty_avatar_owner_sub, known_field_id,
    AVATAR_EYE_HEIGHT_DEFAULT_M, AVATAR_EYE_HEIGHT_MAX_M, AVATAR_EYE_HEIGHT_MIN_M,
    AVATAR_SCHEMA_VERSION_V1, MAX_AVATAR_OWNER_SUB_BYTES,
};
use crate::{decode_asset_uri, edit_field_id};

#[test]
fn avatar_known_field_ids_accept_assigned_and_reject_unassigned_offsets() {
    let assigned = [
        edit_field_id::AVATAR_ASSET_URI,
        edit_field_id::AVATAR_OWNER_SUB,
        edit_field_id::AVATAR_EYE_HEIGHT_M,
        edit_field_id::AVATAR_SCHEMA_VERSION,
        edit_field_id::AVATAR_WEARER_ASSET_URI,
        edit_field_id::AVATAR_WEARER_SOURCE_NODE,
    ];
    for id in assigned {
        assert!(is_avatar_field_id(id), "expected avatar field id {id}");
        assert!(known_field_id(id), "expected known field id {id}");
    }

    for unassigned in (4604..=4699).chain(4702..=4799) {
        assert!(
            !is_avatar_field_id(unassigned),
            "unassigned avatar offset {unassigned} must fail closed"
        );
        assert!(
            !known_field_id(unassigned),
            "unassigned avatar offset {unassigned} must not be known"
        );
    }
}

#[test]
fn avatar_owner_sub_validates_length_utf8_trim_and_control_chars() {
    assert!(is_valid_avatar_owner_sub(""));
    assert!(!is_valid_non_empty_avatar_owner_sub(""));
    assert!(is_valid_non_empty_avatar_owner_sub("user-alice-001"));

    let max_ok = "a".repeat(MAX_AVATAR_OWNER_SUB_BYTES);
    assert!(is_valid_non_empty_avatar_owner_sub(&max_ok));
    let Some(enc) = encode_avatar_owner_sub(&max_ok) else {
        panic!("max-length owner sub should encode");
    };
    assert_eq!(decode_avatar_owner_sub(&enc), Some(max_ok.as_str()));

    let too_long = "a".repeat(MAX_AVATAR_OWNER_SUB_BYTES + 1);
    assert!(!is_valid_avatar_owner_sub(&too_long));
    assert_eq!(encode_avatar_owner_sub(&too_long), None);
    assert_eq!(decode_avatar_owner_sub(too_long.as_bytes()), None);

    for bad in [
        " leading",
        "trailing ",
        "alice\nbob",
        "alice\0bob",
        "alice\x7fbob",
        "alice\u{0085}bob",
    ] {
        assert!(!is_valid_avatar_owner_sub(bad), "should reject {bad:?}");
        assert_eq!(encode_avatar_owner_sub(bad), None);
        assert_eq!(decode_avatar_owner_sub(bad.as_bytes()), None);
    }
    assert_eq!(decode_avatar_owner_sub(&[0xFF, 0xFE]), None);
}

#[test]
fn avatar_eye_height_rejects_non_finite_and_out_of_range() {
    assert!(is_valid_avatar_eye_height_m(AVATAR_EYE_HEIGHT_MIN_M));
    assert!(is_valid_avatar_eye_height_m(AVATAR_EYE_HEIGHT_DEFAULT_M));
    assert!(is_valid_avatar_eye_height_m(AVATAR_EYE_HEIGHT_MAX_M));

    let Some(enc) = encode_avatar_eye_height_m(AVATAR_EYE_HEIGHT_DEFAULT_M) else {
        panic!("default eye height should encode");
    };
    assert_eq!(
        decode_avatar_eye_height_m(&enc),
        Some(AVATAR_EYE_HEIGHT_DEFAULT_M)
    );

    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -1.0,
        0.0,
        AVATAR_EYE_HEIGHT_MIN_M - 0.01,
        AVATAR_EYE_HEIGHT_MAX_M + 0.01,
    ] {
        assert!(!is_valid_avatar_eye_height_m(bad), "should reject {bad:?}");
        assert_eq!(encode_avatar_eye_height_m(bad), None);
        assert_eq!(decode_avatar_eye_height_m(&bad.to_le_bytes()), None);
    }
    assert_eq!(decode_avatar_eye_height_m(&[0, 0, 0]), None);
}

#[test]
fn avatar_schema_version_enforces_v1_fail_closed() {
    assert!(is_valid_avatar_schema_version(AVATAR_SCHEMA_VERSION_V1));
    let Some(enc) = encode_avatar_schema_version(AVATAR_SCHEMA_VERSION_V1) else {
        panic!("v1 schema version should encode");
    };
    assert_eq!(
        decode_avatar_schema_version(&enc),
        Some(AVATAR_SCHEMA_VERSION_V1)
    );

    for bad in [0u32, 2, 99, u32::MAX] {
        assert!(!is_valid_avatar_schema_version(bad));
        assert_eq!(encode_avatar_schema_version(bad), None);
        assert_eq!(decode_avatar_schema_version(&bad.to_le_bytes()), None);
    }
    assert_eq!(decode_avatar_schema_version(&[1, 0]), None);
}

#[test]
fn avatar_asset_uri_reuses_fail_closed_asset_uri_contract() {
    let valid = "alch:///blob/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    assert_eq!(decode_asset_uri(valid.as_bytes()), Some(valid.to_string()));
    assert_eq!(decode_asset_uri(b""), Some(String::new()));
    assert_eq!(decode_asset_uri(b"https://example.com/avatar.vrm"), None);
    assert_eq!(decode_asset_uri(b"alch:///blob/not-a-blake3"), None);
}
