//! Canonical wire binary pack validator for `edit_field_id::MATERIAL_DYNAMIC_PARAMS` (s-1050).
//!
//! # Guarantees
//! - Empty slice (`b""`) is the unique canonical encoding of "no overrides".
//! - Non-empty blobs follow:
//!   `[magic: 4B = b"ADPM"][version: 1B = 1][entry_count: 1B (1..=40)]` followed by `entry_count`
//!   entries strictly sorted by UTF-8 `name` ascending (`prev < curr`, no duplicates):
//!   `[name_len: u8 (1..=64)][name: ASCII shader ident][tag: u8 (0..=3)][payload: 4|16|16|8 B]`.
//! - Fails closed on payloads exceeding [`MAX_MATERIAL_DYNAMIC_PARAMS_BYTES`] (aligned with
//!   `MAX_SCENE_SNAPSHOT_PROP_BYTES = 1024`), wrong magic/version, zero entry count with header,
//!   invalid identifiers, unsorted or duplicate names, unknown tags, non-finite floats (`NaN`/`Inf`),
//!   truncated frames, or trailing bytes.
//!
//! # Non-guarantees
//! - Shader schema reconciliation or GPU 16-byte uniform layout packing (see `alchemy-shared-sim`).

/// 4-byte magic prefix for canonical `MATERIAL_DYNAMIC_PARAMS` binary packs (s-1050).
pub const MATERIAL_DYNAMIC_PARAMS_MAGIC: [u8; 4] = *b"ADPM";

/// Wire format version for `MATERIAL_DYNAMIC_PARAMS` binary packs (s-1050).
pub const MATERIAL_DYNAMIC_PARAMS_VERSION: u8 = 1;

/// Maximum wire byte length for `MATERIAL_DYNAMIC_PARAMS` (aligned with `MAX_SCENE_SNAPSHOT_PROP_BYTES`).
pub const MAX_MATERIAL_DYNAMIC_PARAMS_BYTES: usize = 1_024;

/// Maximum parameter override entries per material (`MAX_SHADER_PARAMS(32) + MAX_SHADER_TEX_SLOTS(8)`).
pub const MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES: usize = 40;

/// Maximum UTF-8 byte length for a dynamic parameter identifier (`[A-Za-z_][A-Za-z0-9_]*`).
pub const MAX_MATERIAL_DYNAMIC_PARAM_NAME_BYTES: usize = 64;

/// Payload tag: scalar `f32` LE (4 bytes, finite).
pub const MATERIAL_DYNAMIC_PARAM_TAG_FLOAT: u8 = 0;
/// Payload tag: linear RGBA `4×f32` LE (16 bytes, all finite).
pub const MATERIAL_DYNAMIC_PARAM_TAG_COLOR: u8 = 1;
/// Payload tag: `4×f32` LE vector (16 bytes, all finite).
pub const MATERIAL_DYNAMIC_PARAM_TAG_VEC4: u8 = 2;
/// Payload tag: `Texture2D` `ComponentRef` `u64` LE (8 bytes).
pub const MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF: u8 = 3;

/// Header byte size (`magic(4) + version(1) + entry_count(1)`).
pub const MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES: usize = 6;

/// True when `name` is a valid ASCII shader parameter identifier (`[A-Za-z_][A-Za-z0-9_]*`, `1..=64` B).
#[inline]
pub fn is_valid_material_dynamic_param_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_MATERIAL_DYNAMIC_PARAM_NAME_BYTES {
        return false;
    }
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Fail-closed wire validator for `edit_field_id::MATERIAL_DYNAMIC_PARAMS` byte blobs (s-1050).
pub fn is_valid_material_dynamic_params_bytes(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.len() > MAX_MATERIAL_DYNAMIC_PARAMS_BYTES
        || bytes.len() < MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES
    {
        return false;
    }
    if bytes[0..4] != MATERIAL_DYNAMIC_PARAMS_MAGIC {
        return false;
    }
    if bytes[4] != MATERIAL_DYNAMIC_PARAMS_VERSION {
        return false;
    }
    let entry_count = usize::from(bytes[5]);
    if entry_count == 0 || entry_count > MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES {
        return false;
    }

    let mut cursor = MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES;
    let mut prev_name: Option<&str> = None;

    for _ in 0..entry_count {
        if cursor >= bytes.len() {
            return false;
        }
        let name_len = usize::from(bytes[cursor]);
        cursor += 1;
        if name_len == 0
            || name_len > MAX_MATERIAL_DYNAMIC_PARAM_NAME_BYTES
            || cursor + name_len >= bytes.len()
        {
            return false;
        }
        let Ok(name) = core::str::from_utf8(&bytes[cursor..cursor + name_len]) else {
            return false;
        };
        if !is_valid_material_dynamic_param_name(name) {
            return false;
        }
        if let Some(prev) = prev_name {
            if prev >= name {
                return false;
            }
        }
        prev_name = Some(name);
        cursor += name_len;

        let tag = bytes[cursor];
        cursor += 1;
        match tag {
            MATERIAL_DYNAMIC_PARAM_TAG_FLOAT => {
                if cursor + 4 > bytes.len() {
                    return false;
                }
                let Ok(raw) = <[u8; 4]>::try_from(&bytes[cursor..cursor + 4]) else {
                    return false;
                };
                if !f32::from_le_bytes(raw).is_finite() {
                    return false;
                }
                cursor += 4;
            }
            MATERIAL_DYNAMIC_PARAM_TAG_COLOR | MATERIAL_DYNAMIC_PARAM_TAG_VEC4 => {
                if cursor + 16 > bytes.len() {
                    return false;
                }
                for lane in 0..4 {
                    let start = cursor + lane * 4;
                    let Ok(raw) = <[u8; 4]>::try_from(&bytes[start..start + 4]) else {
                        return false;
                    };
                    if !f32::from_le_bytes(raw).is_finite() {
                        return false;
                    }
                }
                cursor += 16;
            }
            MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF => {
                if cursor + 8 > bytes.len() {
                    return false;
                }
                cursor += 8;
            }
            _ => return false,
        }
    }

    cursor == bytes.len()
}
