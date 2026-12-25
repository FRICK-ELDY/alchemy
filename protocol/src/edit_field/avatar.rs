//! `AvatarRoot` (`4600..`) and `AvatarWearer` (`4700..`) wire field codecs and fail-closed validators (s-1148).
//!
//! Guarantees:
//! - Enforces UTF-8, byte-length ceiling (`MAX_AVATAR_OWNER_SUB_BYTES = 128`), trimmed boundaries,
//!   and absence of ASCII / Unicode control characters for `AVATAR_OWNER_SUB`.
//! - Enforces finite, bounded `f32` (`0.2..=3.5` m) for `AVATAR_EYE_HEIGHT_M` and strict `1..=1`
//!   for `AVATAR_SCHEMA_VERSION`.
//!
//! Non-guarantees:
//! - Ownership ACL enforcement (see `host-server::edit::acl`) or `alch://` URI parsing
//!   (see [`crate::asset_uri`]).

use super::{decode_f32, decode_flags, encode_f32, encode_flags};

/// Maximum UTF-8 byte length for `edit_field_id::AVATAR_OWNER_SUB` (aligned with `EDIT_SCOPE_OWNER_SUB`).
pub const MAX_AVATAR_OWNER_SUB_BYTES: usize = 128;

/// Minimum allowed standing eye height in meters for `edit_field_id::AVATAR_EYE_HEIGHT_M`.
pub const AVATAR_EYE_HEIGHT_MIN_M: f32 = 0.2;

/// Maximum allowed standing eye height in meters for `edit_field_id::AVATAR_EYE_HEIGHT_M`.
pub const AVATAR_EYE_HEIGHT_MAX_M: f32 = 3.5;

/// Default standing eye height in meters for `edit_field_id::AVATAR_EYE_HEIGHT_M`.
pub const AVATAR_EYE_HEIGHT_DEFAULT_M: f32 = 1.6;

/// Supported schema version v1 for `edit_field_id::AVATAR_SCHEMA_VERSION`.
pub const AVATAR_SCHEMA_VERSION_V1: u32 = 1;

/// Validate an `AVATAR_OWNER_SUB` string (empty allowed for default/unset; non-empty must be
/// trimmed UTF-8 ≤ [`MAX_AVATAR_OWNER_SUB_BYTES`] with no ASCII or Unicode control characters).
pub fn is_valid_avatar_owner_sub(sub: &str) -> bool {
    if sub.len() > MAX_AVATAR_OWNER_SUB_BYTES {
        return false;
    }
    if sub.is_empty() {
        return true;
    }
    sub.trim() == sub
        && !sub.bytes().any(|b| b < 0x20 || b == 0x7F)
        && !sub.chars().any(char::is_control)
}

/// Validate a non-empty `AVATAR_OWNER_SUB` string (required for ownership / wear ACL grants).
pub fn is_valid_non_empty_avatar_owner_sub(sub: &str) -> bool {
    !sub.is_empty() && is_valid_avatar_owner_sub(sub)
}

/// Encode `AVATAR_OWNER_SUB` as UTF-8 bytes; `None` if invalid.
pub fn encode_avatar_owner_sub(sub: &str) -> Option<Vec<u8>> {
    is_valid_avatar_owner_sub(sub).then(|| sub.as_bytes().to_vec())
}

/// Decode `AVATAR_OWNER_SUB` from UTF-8 bytes; `None` if invalid.
pub fn decode_avatar_owner_sub(value: &[u8]) -> Option<&str> {
    if value.len() > MAX_AVATAR_OWNER_SUB_BYTES {
        return None;
    }
    let s = core::str::from_utf8(value).ok()?;
    is_valid_avatar_owner_sub(s).then_some(s)
}

/// True iff `eye_height_m` is finite and within [`AVATAR_EYE_HEIGHT_MIN_M`]..=[`AVATAR_EYE_HEIGHT_MAX_M`].
#[inline]
pub fn is_valid_avatar_eye_height_m(eye_height_m: f32) -> bool {
    eye_height_m.is_finite()
        && (AVATAR_EYE_HEIGHT_MIN_M..=AVATAR_EYE_HEIGHT_MAX_M).contains(&eye_height_m)
}

/// Encode `AVATAR_EYE_HEIGHT_M` as 4-byte `f32` LE; `None` if out of range or non-finite.
pub fn encode_avatar_eye_height_m(eye_height_m: f32) -> Option<[u8; 4]> {
    is_valid_avatar_eye_height_m(eye_height_m).then(|| encode_f32(eye_height_m))
}

/// Decode `AVATAR_EYE_HEIGHT_M` from 4-byte `f32` LE; `None` if wrong length, non-finite, or out of range.
pub fn decode_avatar_eye_height_m(value: &[u8]) -> Option<f32> {
    decode_f32(value).filter(|&v| is_valid_avatar_eye_height_m(v))
}

/// True iff `version` is a supported `AvatarRoot` schema version (`1..=1`).
#[inline]
pub const fn is_valid_avatar_schema_version(version: u32) -> bool {
    version == AVATAR_SCHEMA_VERSION_V1
}

/// Encode `AVATAR_SCHEMA_VERSION` as 4-byte `u32` LE; `None` if unsupported.
pub fn encode_avatar_schema_version(version: u32) -> Option<[u8; 4]> {
    is_valid_avatar_schema_version(version).then(|| encode_flags(version))
}

/// Decode `AVATAR_SCHEMA_VERSION` from 4-byte `u32` LE; `None` if wrong length or unsupported.
pub fn decode_avatar_schema_version(value: &[u8]) -> Option<u32> {
    decode_flags(value).filter(|&v| is_valid_avatar_schema_version(v))
}
