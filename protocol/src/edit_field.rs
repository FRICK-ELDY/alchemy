//! EditSetField value encodings + BLAKE3 optimistic-lock hashes (x00b3 / x00f2).

use crate::edit_field_id;

/// Maximum UTF-8 byte length for a node name (`edit_field_id::NODE_NAME` · S13).
pub const MAX_NODE_NAME_BYTES: usize = 64;

/// Maximum UTF-8 byte length for a World UI text label (`edit_field_id::UI_TEXT_CONTENT`).
pub const MAX_UI_TEXT_BYTES: usize = 256;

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

/// True when `field_id` is a Material or Light sparse property (R1-4).
#[inline]
pub fn is_material_or_light_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::MATERIAL_SHADER
            | edit_field_id::MATERIAL_METALLIC
            | edit_field_id::MATERIAL_ROUGHNESS
            | edit_field_id::MATERIAL_EMISSIVE_RGBA
            | edit_field_id::LIGHT_KIND
            | edit_field_id::LIGHT_COLOR_RGBA
            | edit_field_id::LIGHT_RANGE
            | edit_field_id::LIGHT_SPOT_ANGLES
    )
}

/// True when `field_id` is a Dual-AST Logic sparse property (S15).
#[inline]
pub fn is_logic_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::LOGIC_KIND
            | edit_field_id::LOGIC_SOURCE_ENTITY
            | edit_field_id::LOGIC_SOURCE_COMPONENT
            | edit_field_id::LOGIC_TARGET_ENTITY
            | edit_field_id::LOGIC_TARGET_COMPONENT
            | edit_field_id::LOGIC_TARGET_OP
            | edit_field_id::LOGIC_COMPARE_OP
            | edit_field_id::LOGIC_VALUE_A
            | edit_field_id::LOGIC_VALUE_B
            | edit_field_id::LOGIC_PULSE
    )
}

/// True when `field_id` is a procedural-box / Resonite-like sparse property (s-714).
#[inline]
pub fn is_procedural_box_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::GRABBABLE_SCALABLE
            | edit_field_id::BOX_MESH_SIZE
            | edit_field_id::BOX_MESH_UV_SCALE
            | edit_field_id::MESH_RENDERER_MESH
            | edit_field_id::MESH_RENDERER_MATERIAL
            | edit_field_id::BOX_COLLIDER_SIZE
    )
}

/// True when `field_id` is a procedural-sphere component property (`SphereMesh` / `SphereCollider` · s-772).
#[inline]
pub fn is_procedural_sphere_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::SPHERE_MESH_RADIUS
            | edit_field_id::SPHERE_MESH_SEGMENTS
            | edit_field_id::SPHERE_COLLIDER_RADIUS
    )
}

/// True when `field_id` is a World UI component property (`UiCanvas`..`UiButton`, bands `1100..=1699`).
#[inline]
pub fn is_ui_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::UI_CANVAS_WIDTH_M
            | edit_field_id::UI_CANVAS_HEIGHT_M
            | edit_field_id::UI_CANVAS_RES_X
            | edit_field_id::UI_CANVAS_RES_Y
            | edit_field_id::UI_CANVAS_BG_COLOR
            | edit_field_id::UI_CANVAS_INTERACTABLE
            | edit_field_id::UI_RECT_ANCHORS
            | edit_field_id::UI_RECT_OFFSETS
            | edit_field_id::UI_LAYOUT_DIRECTION
            | edit_field_id::UI_LAYOUT_SPACING
            | edit_field_id::UI_LAYOUT_PADDING
            | edit_field_id::UI_LAYOUT_ALIGN
            | edit_field_id::UI_IMAGE_COLOR
            | edit_field_id::UI_IMAGE_BORDER_COLOR
            | edit_field_id::UI_IMAGE_CORNER_RADIUS
            | edit_field_id::UI_IMAGE_BORDER_WIDTH
            | edit_field_id::UI_TEXT_CONTENT
            | edit_field_id::UI_TEXT_COLOR
            | edit_field_id::UI_TEXT_SIZE
            | edit_field_id::UI_TEXT_ALIGN
            | edit_field_id::UI_BUTTON_HOVER_COLOR
            | edit_field_id::UI_BUTTON_PRESS_COLOR
            | edit_field_id::UI_BUTTON_PULSE
    )
}

/// True when `field_id` is a `RigidBody` component property (band `1700..=1799` · s-787 / s-789).
#[inline]
pub fn is_rigid_body_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::RIGID_BODY_MOTION_TYPE
            | edit_field_id::RIGID_BODY_MASS
            | edit_field_id::RIGID_BODY_GRAVITY_SCALE
            | edit_field_id::RIGID_BODY_LINEAR_DAMPING
    )
}

/// True when `field_id` is a `QuadMesh` component property (band `1800..=1899` · s-812).
#[inline]
pub fn is_procedural_quad_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::QUAD_MESH_WIDTH | edit_field_id::QUAD_MESH_DEPTH
    )
}

/// True when `field_id` is a `StaticMesh` component property (band `1900..=1999` · s-814).
#[inline]
pub fn is_static_mesh_field_id(field_id: u32) -> bool {
    matches!(field_id, edit_field_id::STATIC_MESH_ASSET_URI)
}

/// True when `field_id` is a known SetField id (x00b3 + x00f2 POS + S8 ROT/SCALE + R1-4 Material/Light + S13 Node Name/Active + S15 Logic + s-714 procedural box + s-772 procedural sphere + World UI + s-787 RigidBody + s-812 QuadMesh + s-814 StaticMesh).
pub fn known_field_id(field_id: u32) -> bool {
    matches!(
        field_id,
        edit_field_id::FLAGS
            | edit_field_id::COLOR_RGBA
            | edit_field_id::BLAKE3
            | edit_field_id::POS_X
            | edit_field_id::POS_Y
            | edit_field_id::POS_Z
            | edit_field_id::NODE_NAME
            | edit_field_id::NODE_ACTIVE
            | edit_field_id::ROT_QUAT
            | edit_field_id::SCALE_X
            | edit_field_id::SCALE_Y
            | edit_field_id::SCALE_Z
    ) || is_material_or_light_field_id(field_id)
        || is_logic_field_id(field_id)
        || is_procedural_box_field_id(field_id)
        || is_procedural_sphere_field_id(field_id)
        || is_ui_field_id(field_id)
        || is_rigid_body_field_id(field_id)
        || is_procedural_quad_field_id(field_id)
        || is_static_mesh_field_id(field_id)
}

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
mod tests {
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

        // World UI component bands (`k=11..=16` → `1100..=1699`).
        let ui_fields = [
            (11u16, edit_field_id::UI_CANVAS_WIDTH_M),
            (11u16, edit_field_id::UI_CANVAS_HEIGHT_M),
            (11u16, edit_field_id::UI_CANVAS_RES_X),
            (11u16, edit_field_id::UI_CANVAS_RES_Y),
            (11u16, edit_field_id::UI_CANVAS_BG_COLOR),
            (11u16, edit_field_id::UI_CANVAS_INTERACTABLE),
            (12u16, edit_field_id::UI_RECT_ANCHORS),
            (12u16, edit_field_id::UI_RECT_OFFSETS),
            (13u16, edit_field_id::UI_LAYOUT_DIRECTION),
            (13u16, edit_field_id::UI_LAYOUT_SPACING),
            (13u16, edit_field_id::UI_LAYOUT_PADDING),
            (13u16, edit_field_id::UI_LAYOUT_ALIGN),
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
        ];
        for (kind_disc, id) in ui_fields {
            assert!(!edit_field_id::is_legacy_frozen(id));
            assert!(edit_field_id::is_in_component_band(kind_disc, id));
            assert!(known_field_id(id));
            assert!(is_ui_field_id(id));
        }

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

        // StaticMesh component band (`k=19` → `1900..=1999`; s-814).
        let static_mesh_fields = [(19u16, edit_field_id::STATIC_MESH_ASSET_URI)];
        for (kind_disc, id) in static_mesh_fields {
            assert!(!edit_field_id::is_legacy_frozen(id));
            assert!(edit_field_id::is_in_component_band(kind_disc, id));
            assert!(known_field_id(id), "expected known_field_id({id})");
            assert!(is_static_mesh_field_id(id));
        }

        // Every known_field_id must lie either in legacy frozen 1..=99 or in an allocated
        // component band (900..=1999).
        assert!(!known_field_id(0));
        for id in 1..=2100 {
            if known_field_id(id) {
                assert!(
                    edit_field_id::is_legacy_frozen(id)
                        || (9u16..=19u16).any(|k| edit_field_id::is_in_component_band(k, id)),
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
}
