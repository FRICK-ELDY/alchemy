//! `AvatarRoot` component specification (`Data / Avatar` category, band `4600..=4699` · s-1148).
//!
//! Guarantees:
//! - Marks an avatar prefab root slot in `SceneStore` with `AVATAR_ASSET_URI`, `AVATAR_OWNER_SUB`,
//!   `AVATAR_EYE_HEIGHT_M`, and `AVATAR_SCHEMA_VERSION`.
//! - Leaves `arena_summary_bit = None` so physics/render dense summary tables never bloat.
//! - Rejects malformed `alch://` URIs, oversized/control-char/untrimmed `owner_sub`, non-finite or
//!   out-of-range `eye_height_m`, and unknown schema versions fail-closed.
//!
//! Non-guarantees:
//! - Ownership ACL enforcement (see `host-server::edit::acl::avatar`).

use alchemy_protocol::{
    decode_avatar_owner_sub, edit_field_id, is_valid_avatar_eye_height_m,
    is_valid_avatar_owner_sub, is_valid_avatar_schema_version, AVATAR_EYE_HEIGHT_DEFAULT_M,
    AVATAR_EYE_HEIGHT_MAX_M, AVATAR_EYE_HEIGHT_MIN_M, AVATAR_SCHEMA_VERSION_V1,
};

use super::super::super::PropValue;
use super::super::catalog::ComponentKind;
use super::super::roles::ComponentRole;
use super::super::spec::{
    decode_asset_uri_prop, decode_f32_prop, decode_u32_prop, encode_asset_uri_prop,
    encode_bytes_prop, encode_f32_prop, encode_u32_prop, validate_asset_uri, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};

fn decode_avatar_owner_sub_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_avatar_owner_sub(bytes).map(|s| PropValue::Bytes(s.as_bytes().to_vec()))
}

fn validate_avatar_owner_sub_prop(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    core::str::from_utf8(b).is_ok_and(is_valid_avatar_owner_sub)
}

fn validate_avatar_eye_height_prop(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(h) if is_valid_avatar_eye_height_m(*h))
}

fn validate_avatar_schema_version_prop(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(ver) if is_valid_avatar_schema_version(*ver))
}

/// Sparse field specifications for [`ComponentKind::AvatarRoot`] (band `4600..=4699` · s-1148).
pub static AVATAR_ROOT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::AVATAR_ASSET_URI,
        label: "Asset URI",
        kind: FieldValueKind::AssetUri,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_asset_uri,
        wire_encode: encode_asset_uri_prop,
        wire_decode: decode_asset_uri_prop,
    },
    FieldSpec {
        field_id: edit_field_id::AVATAR_OWNER_SUB,
        label: "Owner Sub",
        kind: FieldValueKind::Utf8Text,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_avatar_owner_sub_prop,
        wire_encode: encode_bytes_prop,
        wire_decode: decode_avatar_owner_sub_prop,
    },
    FieldSpec {
        field_id: edit_field_id::AVATAR_EYE_HEIGHT_M,
        label: "Eye Height (m)",
        kind: FieldValueKind::F32Range {
            min: AVATAR_EYE_HEIGHT_MIN_M,
            max: AVATAR_EYE_HEIGHT_MAX_M,
        },
        default_value: || PropValue::F32(AVATAR_EYE_HEIGHT_DEFAULT_M),
        validate: validate_avatar_eye_height_prop,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::AVATAR_SCHEMA_VERSION,
        label: "Schema Version",
        kind: FieldValueKind::U32Range {
            min: AVATAR_SCHEMA_VERSION_V1,
            max: AVATAR_SCHEMA_VERSION_V1,
        },
        default_value: || PropValue::U32(AVATAR_SCHEMA_VERSION_V1),
        validate: validate_avatar_schema_version_prop,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::AvatarRoot`] (`k = 46`, band `4600..=4699`).
pub static AVATAR_ROOT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::AvatarRoot,
    title: "AvatarRoot",
    role: ComponentRole::Avatar,
    category: ComponentCategory::Data,
    category_path: &["Data", "Avatar"],
    arena_summary_bit: None,
    fields: AVATAR_ROOT_FIELD_SPECS,
};
