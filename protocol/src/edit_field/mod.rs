//! EditSetField value encodings + BLAKE3 optimistic-lock hashes (x00b3 / x00f2).

use crate::edit_field_id;

/// Maximum UTF-8 byte length for a node name (`edit_field_id::NODE_NAME` · S13).
pub const MAX_NODE_NAME_BYTES: usize = 64;

/// Maximum UTF-8 byte length for a World UI text label (`edit_field_id::UI_TEXT_CONTENT`).
pub const MAX_UI_TEXT_BYTES: usize = 256;

/// Maximum submesh material slots on a single `MeshRenderer` (`edit_field_id::MESH_RENDERER_MATERIALS` · s-1103).
pub const MAX_MESH_MATERIAL_SLOTS: usize = 16;

/// Maximum wire byte length for `edit_field_id::MESH_RENDERER_MATERIALS` (`MAX_MESH_MATERIAL_SLOTS * 8` · s-1103).
pub const MAX_MESH_MATERIAL_SLOTS_BYTES: usize = MAX_MESH_MATERIAL_SLOTS * 8;

/// Maximum ops allowed in one atomic multi-op `EditProposal` batch (S13).
pub const MAX_EDIT_BATCH_OPS: usize = 32;

/// DoS ceilings for `EditSpawnPrefab` (S13).
pub const MAX_PREFAB_SPAWN_NODES: usize = 64;
pub const MAX_PREFAB_SPAWN_COMPONENTS: usize = 256;
pub const MAX_PREFAB_SPAWN_PROPS_PER_ITEM: usize = 32;

/// Validate a node display name (UTF-8, ≤ 64 bytes, no ASCII control characters; S13).
pub fn is_valid_node_name(name: &str) -> bool {
    name.len() <= MAX_NODE_NAME_BYTES && !name.bytes().any(|b| b < 0x20 || b == 0x7F)
}

/// Encode node display name as UTF-8 bytes; `None` if invalid (S13).
pub fn encode_node_name(name: &str) -> Option<Vec<u8>> {
    is_valid_node_name(name).then(|| name.as_bytes().to_vec())
}

/// Decode node display name from UTF-8 bytes; `None` if invalid (S13).
pub fn decode_node_name(value: &[u8]) -> Option<&str> {
    if value.len() > MAX_NODE_NAME_BYTES {
        return None;
    }
    let s = std::str::from_utf8(value).ok()?;
    is_valid_node_name(s).then_some(s)
}

/// Validate a World UI text string (UTF-8, ≤ [`MAX_UI_TEXT_BYTES`], no ASCII control characters).
pub fn is_valid_ui_text(text: &str) -> bool {
    text.len() <= MAX_UI_TEXT_BYTES && !text.bytes().any(|b| b < 0x20 || b == 0x7F)
}

/// Encode World UI text as UTF-8 bytes; `None` if invalid.
pub fn encode_ui_text(text: &str) -> Option<Vec<u8>> {
    is_valid_ui_text(text).then(|| text.as_bytes().to_vec())
}

/// Decode World UI text from UTF-8 bytes; `None` if invalid.
pub fn decode_ui_text(value: &[u8]) -> Option<&str> {
    if value.len() > MAX_UI_TEXT_BYTES {
        return None;
    }
    let s = std::str::from_utf8(value).ok()?;
    is_valid_ui_text(s).then_some(s)
}

/// Encode boolean field as 1 byte (`0` / `1`; S13).
pub fn encode_bool_u8(v: bool) -> [u8; 1] {
    [u8::from(v)]
}

/// Decode boolean field from 1 byte (`0` / `1`); `None` for any other length or value (S13).
pub fn decode_bool_u8(value: &[u8]) -> Option<bool> {
    match value {
        [0] => Some(false),
        [1] => Some(true),
        _ => None,
    }
}

/// Encode EntityRef (`u32` LE, 0 = unset/null reference; S11).
pub fn encode_entity_ref(entity_id: u32) -> [u8; 4] {
    entity_id.to_le_bytes()
}

/// Decode EntityRef; `None` if length ≠ 4 (S11).
pub fn decode_entity_ref(value: &[u8]) -> Option<u32> {
    let b: [u8; 4] = value.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

/// Encode ComponentRef (`u64` LE, 0 = unset/null reference; S11).
pub fn encode_component_ref(component_id: u64) -> [u8; 8] {
    component_id.to_le_bytes()
}

/// Decode ComponentRef; `None` if length ≠ 8 (S11).
pub fn decode_component_ref(value: &[u8]) -> Option<u64> {
    let b: [u8; 8] = value.try_into().ok()?;
    Some(u64::from_le_bytes(b))
}

/// True when `value` is a valid canonical `N × u64` LE `ComponentRef` array with
/// `N <= MAX_MESH_MATERIAL_SLOTS` (empty permitted; non-multiple of 8 or oversized fails closed · s-1103).
#[inline]
pub fn is_valid_mesh_material_slots_bytes(value: &[u8]) -> bool {
    value.len().is_multiple_of(8) && value.len() <= MAX_MESH_MATERIAL_SLOTS_BYTES
}

/// Encode `MeshRenderer.Materials` (`N × u64` LE `ComponentRef` array, `N <= MAX_MESH_MATERIAL_SLOTS` · s-1103).
///
/// Returns `None` fail-closed if `refs.len() > MAX_MESH_MATERIAL_SLOTS`.
pub fn encode_component_ref_list(refs: &[u64]) -> Option<Vec<u8>> {
    if refs.len() > MAX_MESH_MATERIAL_SLOTS {
        return None;
    }
    let mut out = Vec::with_capacity(refs.len() * 8);
    for &cid in refs {
        out.extend_from_slice(&cid.to_le_bytes());
    }
    Some(out)
}

/// Decode `MeshRenderer.Materials` (`N × u64` LE `ComponentRef` array, `N <= MAX_MESH_MATERIAL_SLOTS` · s-1103).
///
/// Returns `None` fail-closed if `value.len()` is not a multiple of 8 or exceeds `MAX_MESH_MATERIAL_SLOTS_BYTES`.
pub fn decode_component_ref_list(value: &[u8]) -> Option<Vec<u64>> {
    if !is_valid_mesh_material_slots_bytes(value) {
        return None;
    }
    let mut out = Vec::with_capacity(value.len() / 8);
    for chunk in value.as_chunks::<8>().0 {
        out.push(u64::from_le_bytes(*chunk));
    }
    Some(out)
}

/// Encode FLAGS field (`u32` LE).
pub fn encode_flags(flags: u32) -> [u8; 4] {
    flags.to_le_bytes()
}

/// Decode FLAGS; `None` if length ≠ 4.
pub fn decode_flags(value: &[u8]) -> Option<u32> {
    let b: [u8; 4] = value.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

/// Encode COLOR_RGBA (`4×f32` LE).
pub fn encode_color_rgba(rgba: [f32; 4]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, c) in rgba.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&c.to_le_bytes());
    }
    out
}

/// Decode COLOR_RGBA; `None` if length ≠ 16 or any component non-finite.
pub fn decode_color_rgba(value: &[u8]) -> Option<[f32; 4]> {
    if value.len() != 16 {
        return None;
    }
    let mut rgba = [0f32; 4];
    for (i, slot) in rgba.iter_mut().enumerate() {
        let b: [u8; 4] = value[i * 4..i * 4 + 4].try_into().ok()?;
        let v = f32::from_le_bytes(b);
        if !v.is_finite() {
            return None;
        }
        *slot = v;
    }
    Some(rgba)
}

/// Encode scalar `f32` LE (Material / Light scalar fields; R1-4).
pub fn encode_f32(v: f32) -> [u8; 4] {
    v.to_le_bytes()
}

/// Decode scalar `f32` LE; `None` if length ≠ 4 or non-finite.
pub fn decode_f32(value: &[u8]) -> Option<f32> {
    let b: [u8; 4] = value.try_into().ok()?;
    let v = f32::from_le_bytes(b);
    v.is_finite().then_some(v)
}

/// Encode `3×f32` LE (BoxMesh / BoxCollider Size · s-714).
pub fn encode_f32x3(v: [f32; 3]) -> [u8; 12] {
    let mut out = [0u8; 12];
    for (i, c) in v.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&c.to_le_bytes());
    }
    out
}

/// Decode `3×f32` LE; `None` if length ≠ 12 or any component non-finite.
pub fn decode_f32x3(value: &[u8]) -> Option<[f32; 3]> {
    if value.len() != 12 {
        return None;
    }
    let mut out = [0f32; 3];
    for (i, slot) in out.iter_mut().enumerate() {
        let b: [u8; 4] = value[i * 4..i * 4 + 4].try_into().ok()?;
        let v = f32::from_le_bytes(b);
        if !v.is_finite() {
            return None;
        }
        *slot = v;
    }
    Some(out)
}

/// Encode POS axis (`f64` LE) — Inspector world position (x00f2).
pub fn encode_f64(v: f64) -> [u8; 8] {
    v.to_le_bytes()
}

/// Decode POS axis; `None` if length ≠ 8 or non-finite.
pub fn decode_f64(value: &[u8]) -> Option<f64> {
    let b: [u8; 8] = value.try_into().ok()?;
    let v = f64::from_le_bytes(b);
    v.is_finite().then_some(v)
}

/// General-purpose BLAKE3-256 of arbitrary bytes.
///
/// Prefer this over [`field_value_hash`] when the caller is **not** SetField
/// optimistic locking (e.g. op_chain digests). Same algorithm; clearer ownership.
pub fn blake3_hash_32(value: &[u8]) -> [u8; 32] {
    *blake3::hash(value).as_bytes()
}

/// Domain separation prefix for [`UNSET_FIELD_HASH`].
pub const UNSET_FIELD_HASH_DOMAIN: &[u8] = b"alchemy.edit_field.unset.v1\0";

/// Sentinel 32-byte hash representing an unset sparse field in CAS mode
/// (`EditSetField.expected_value_hash.len() == 32`).
///
/// Equals `blake3_hash_32(UNSET_FIELD_HASH_DOMAIN)`. Callers must use this
/// sentinel rather than hashing an implicit default value when asserting that
/// a field has not been written yet.
pub const UNSET_FIELD_HASH: [u8; 32] = [
    0xa0, 0xb5, 0xfc, 0x59, 0xad, 0x90, 0xb1, 0x7d, 0xb8, 0x5a, 0xd8, 0xff, 0x5c, 0xce, 0xa4, 0x37,
    0x82, 0x0e, 0x8f, 0x29, 0xa4, 0x61, 0x0a, 0x7d, 0x9b, 0x65, 0x77, 0x77, 0x14, 0xb8, 0x4d, 0x8b,
];

/// BLAKE3-256 of a SetField value blob (optimistic lock).
///
/// Thin alias of [`blake3_hash_32`] — SetField callers keep this name.
pub fn field_value_hash(value: &[u8]) -> [u8; 32] {
    blake3_hash_32(value)
}

/// Hash for the current FLAGS value.
pub fn hash_flags(flags: u32) -> [u8; 32] {
    field_value_hash(&encode_flags(flags))
}

/// Hash for the current COLOR_RGBA value.
pub fn hash_color_rgba(rgba: [f32; 4]) -> [u8; 32] {
    field_value_hash(&encode_color_rgba(rgba))
}

/// Hash for the current BLAKE3 hex string (UTF-8 bytes as stored on the wire value).
pub fn hash_blake3_hex(hex: &str) -> [u8; 32] {
    field_value_hash(hex.as_bytes())
}

/// Hash for a scalar `f32` LE blob (Material / Light scalar fields; R1-4).
pub fn hash_f32(v: f32) -> [u8; 32] {
    field_value_hash(&encode_f32(v))
}

/// Hash for a POS axis (`f64` LE blob).
pub fn hash_f64(v: f64) -> [u8; 32] {
    field_value_hash(&encode_f64(v))
}

/// Hash for an EntityRef (`u32` LE blob; S11).
pub fn hash_entity_ref(entity_id: u32) -> [u8; 32] {
    field_value_hash(&encode_entity_ref(entity_id))
}

/// Hash for a ComponentRef (`u64` LE blob; S11).
pub fn hash_component_ref(component_id: u64) -> [u8; 32] {
    field_value_hash(&encode_component_ref(component_id))
}

mod avatar;
mod avatar_band_checks;
mod band_checks;
mod known;
mod lil_toon_band_checks;
mod material_dynamic_params;
mod ui_phase_b_band_checks;

pub use avatar::{
    decode_avatar_eye_height_m, decode_avatar_owner_sub, decode_avatar_schema_version,
    encode_avatar_eye_height_m, encode_avatar_owner_sub, encode_avatar_schema_version,
    is_valid_avatar_eye_height_m, is_valid_avatar_owner_sub, is_valid_avatar_schema_version,
    is_valid_non_empty_avatar_owner_sub, AVATAR_EYE_HEIGHT_DEFAULT_M, AVATAR_EYE_HEIGHT_MAX_M,
    AVATAR_EYE_HEIGHT_MIN_M, AVATAR_SCHEMA_VERSION_V1, MAX_AVATAR_OWNER_SUB_BYTES,
};
pub use known::{
    is_avatar_field_id, is_formula_field_id, is_lil_toon_field_id, is_logic_field_id,
    is_material_or_light_field_id, is_planar_mirror_field_id, is_procedural_box_field_id,
    is_procedural_cone_field_id, is_procedural_quad_field_id, is_procedural_sphere_field_id,
    is_rigid_body_field_id, is_shader_node_field_id, is_shader_root_field_id,
    is_static_mesh_field_id, is_texture_2d_field_id, is_ui_field_id, known_field_id,
};
pub use material_dynamic_params::{
    is_valid_material_dynamic_param_name, is_valid_material_dynamic_params_bytes,
    MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES, MATERIAL_DYNAMIC_PARAMS_MAGIC,
    MATERIAL_DYNAMIC_PARAMS_VERSION, MATERIAL_DYNAMIC_PARAM_TAG_COLOR,
    MATERIAL_DYNAMIC_PARAM_TAG_FLOAT, MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF,
    MATERIAL_DYNAMIC_PARAM_TAG_VEC4, MAX_MATERIAL_DYNAMIC_PARAMS_BYTES,
    MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES, MAX_MATERIAL_DYNAMIC_PARAM_NAME_BYTES,
};

/// Encode a unit quaternion `[qx, qy, qz, qw]` as 32-byte little-endian `f64` (S8).
#[inline]
pub fn encode_quat_f64(q: [f64; 4]) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, v) in q.iter().enumerate() {
        out[i * 8..(i + 1) * 8].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// Decode a 32-byte little-endian `f64` quaternion; rejects non-finite or near-zero norm and normalizes.
#[inline]
pub fn decode_quat_f64(bytes: &[u8]) -> Option<[f64; 4]> {
    if bytes.len() != 32 {
        return None;
    }
    let mut q = [0.0_f64; 4];
    for (i, dst) in q.iter_mut().enumerate() {
        let v = f64::from_le_bytes(bytes[i * 8..(i + 1) * 8].try_into().ok()?);
        if !v.is_finite() {
            return None;
        }
        *dst = v;
    }
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if !len_sq.is_finite() || len_sq < 1e-12 {
        return None;
    }
    let inv = len_sq.sqrt().recip();
    Some([q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv])
}

/// Hash a canonical unit quaternion `[f64; 4]` for `EditSetField.expected_value_hash` (S8).
#[inline]
pub fn hash_quat_f64(q: [f64; 4]) -> [u8; 32] {
    field_value_hash(&encode_quat_f64(q))
}

/// True when `field_id` is an Inspector rotation quaternion field (S8).
#[inline]
pub fn is_rot_field_id(field_id: u32) -> bool {
    field_id == edit_field_id::ROT_QUAT
}

/// True when `field_id` is an Inspector scale axis (S8).
#[inline]
pub fn is_scale_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::SCALE_X | edit_field_id::SCALE_Y | edit_field_id::SCALE_Z
    )
}

/// Map SCALE field_id → axis index 0..2 (S8).
#[inline]
pub fn scale_field_axis(field_id: u32) -> Option<usize> {
    match field_id {
        edit_field_id::SCALE_X => Some(0),
        edit_field_id::SCALE_Y => Some(1),
        edit_field_id::SCALE_Z => Some(2),
        _ => None,
    }
}

/// True when `field_id` is a Transform field (`POS_*` / `ROT_QUAT` / `SCALE_*`) (S8).
#[inline]
pub fn is_transform_field_id(field_id: u32) -> bool {
    is_pos_field_id(field_id) || is_rot_field_id(field_id) || is_scale_field_id(field_id)
}

/// True when `field_id` is an Inspector world-position axis (x00f2).
#[inline]
pub fn is_pos_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::POS_X | edit_field_id::POS_Y | edit_field_id::POS_Z
    )
}

/// Map POS field_id → axis index 0..2.
#[inline]
pub fn pos_field_axis(field_id: u32) -> Option<usize> {
    match field_id {
        edit_field_id::POS_X => Some(0),
        edit_field_id::POS_Y => Some(1),
        edit_field_id::POS_Z => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod avatar_tests;
#[cfg(test)]
mod cone_tests;
#[cfg(test)]
mod lil_toon_tests;
#[cfg(test)]
mod material_dynamic_params_tests;
#[cfg(test)]
mod shader_node_tests;
#[cfg(test)]
mod shader_root_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod texture_2d_tests;
