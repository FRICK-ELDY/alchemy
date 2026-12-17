//! Node-level sparse field specifications (`NODE_FIELD_SPECS`, S1 / S12 / S13 / s-769 / s-773).
//!
//! Guarantees:
//! - Single source of truth for sparse node properties (`FLAGS`, `COLOR_RGBA`, `BLAKE3`,
//!   `HALF_EXTENT`, `NODE_NAME`, `NODE_ACTIVE`, `PRIMITIVE_KIND`).
//! - All IDs remain in the frozen legacy `edit_field_id` band (`1..=99`).
//! - `FLAGS` retains `SCENE_FLAG_LOCKED` as the canonical edit-protection ACL bit; deprecated
//!   node-level shape/grab runtime handling (`HALF_EXTENT`, `PRIMITIVE_KIND`,
//!   `SCENE_FLAG_GRABBABLE`) is isolated behind [`super::super::legacy_compat`] (s-773).
//!
//! Non-guarantees:
//! - Dense Transform (`POS_*` / `ROT_QUAT` / `SCALE_*`) — those live in Ring 2 (`SimArena`).

use alchemy_protocol::{edit_field_id, primitive_kind};

use super::super::PropValue;
use super::spec::{
    decode_blake3_hex_prop, decode_bool_prop, decode_f32_prop, decode_f32x4_prop,
    decode_node_name_prop, decode_u32_prop, encode_bool_prop, encode_bytes_prop, encode_f32_prop,
    encode_f32x4_prop, encode_u32_prop, validate_any_bool, validate_any_u32, validate_blake3_hex,
    validate_color_rgba, validate_node_name, validate_positive_f32, validate_primitive_kind,
    FieldSpec, FieldValueKind,
};

/// Sparse field specifications attached directly to a Scene Store node.
pub static NODE_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::FLAGS,
        label: "Flags",
        kind: FieldValueKind::U32Flags,
        default_value: || PropValue::U32(0),
        validate: validate_any_u32,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::COLOR_RGBA,
        label: "Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4([1.0, 1.0, 1.0, 1.0]),
        validate: validate_color_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    // Note: `default_value` is empty bytes ("no mesh") and intentionally does NOT
    // satisfy `validate` (which requires a 64-char lowercase hex BLAKE3 digest).
    FieldSpec {
        field_id: edit_field_id::BLAKE3,
        label: "Mesh Blake3",
        kind: FieldValueKind::Blake3Hex,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_blake3_hex,
        wire_encode: encode_bytes_prop,
        wire_decode: decode_blake3_hex_prop,
    },
    // Note: `default_value` is 0.0 ("not a box") and intentionally does NOT
    // satisfy `validate` (which requires a finite positive half-extent in meters; S12).
    FieldSpec {
        field_id: edit_field_id::HALF_EXTENT,
        label: "Half Extent",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(0.0),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::NODE_NAME,
        label: "Name",
        kind: FieldValueKind::Utf8Name,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_node_name,
        wire_encode: encode_bytes_prop,
        wire_decode: decode_node_name_prop,
    },
    FieldSpec {
        field_id: edit_field_id::NODE_ACTIVE,
        label: "Active",
        kind: FieldValueKind::Bool,
        default_value: || PropValue::Bool(true),
        validate: validate_any_bool,
        wire_encode: encode_bool_prop,
        wire_decode: decode_bool_prop,
    },
    FieldSpec {
        field_id: edit_field_id::PRIMITIVE_KIND,
        label: "Primitive Kind",
        kind: FieldValueKind::U32Enum {
            labels: &["Empty", "Box", "Sphere"],
        },
        default_value: || PropValue::U32(primitive_kind::EMPTY),
        validate: validate_primitive_kind,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];
