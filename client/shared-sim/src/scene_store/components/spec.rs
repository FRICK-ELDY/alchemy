//! Core component & field specification types and shared wire codecs/validators (S1 / s-714 / s-769).
//!
//! Guarantees:
//! - One definition of [`ComponentCategory`], [`FieldValueKind`], [`FieldSpec`], and [`ComponentSpec`]
//!   shared across all component modules under [`super`].
//! - Fail-closed wire encode/decode and domain validators shared by host quarantine and client UI.
//!
//! Non-guarantees:
//! - Concrete `ComponentKind` table wiring (see [`super::catalog`]) or node-level fields
//!   (see [`super::node_fields`]).

use alchemy_protocol::{
    decode_asset_uri, decode_bool_u8, decode_color_rgba, decode_component_ref, decode_entity_ref,
    decode_f32, decode_f32x3, decode_flags, decode_node_name, decode_ui_text, encode_bool_u8,
    encode_color_rgba, encode_component_ref, encode_entity_ref, encode_f32, encode_f32x3,
    encode_flags, is_valid_asset_uri, is_valid_material_dynamic_params_bytes,
    is_valid_mesh_material_slots_bytes, is_valid_node_name, is_valid_ui_text, primitive_kind,
};

use super::super::PropValue;
use super::catalog::ComponentKind;
use super::roles::ComponentRole;

/// Inspector / browser category for [`ComponentSpec`] (s-714 · Resonite-inspired).
///
/// Guarantees: browser UI lists kinds via [`ComponentSpec::category`] / [`ComponentSpec::category_path`]
/// only (no hardcoded kind lists).
/// Non-guarantees: full Resonite category tree, Hidden components, plugins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentCategory {
    Assets,
    Rendering,
    Physics,
    Interaction,
    Data,
    World,
    UI,
    Uncategorized,
}

impl ComponentCategory {
    /// Categories that currently have at least one registered kind (deterministic order).
    pub const ALL: &'static [ComponentCategory] = &[
        Self::Assets,
        Self::Rendering,
        Self::Physics,
        Self::Interaction,
        Self::Data,
        Self::World,
        Self::UI,
        Self::Uncategorized,
    ];

    /// Stable UI / docs label for this category.
    #[inline]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Assets => "Assets",
            Self::Rendering => "Rendering",
            Self::Physics => "Physics",
            Self::Interaction => "Interaction",
            Self::Data => "Data",
            Self::World => "World",
            Self::UI => "UI",
            Self::Uncategorized => "Uncategorized",
        }
    }
}

/// Logical value kind for UI widget dispatch and validation metadata.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FieldValueKind {
    /// Reserved for boolean node/component fields (e.g. `Active`, `cast_shadow`).
    Bool,
    U32Flags,
    U32Enum {
        labels: &'static [&'static str],
    },
    /// Bounded unsigned 32-bit integer (e.g. schema version, field ID, integer constant · s-909).
    U32Range {
        min: u32,
        max: u32,
    },
    F32Range {
        min: f32,
        max: f32,
    },
    F32Positive,
    /// `3×f32` LE vector (BoxMesh / BoxCollider Size · s-714).
    F32x3,
    /// `4×f32` LE numeric tuple (e.g. `RectTransform` Anchors/Offsets, Layout Padding · s-866).
    F32x4 {
        labels: [&'static str; 4],
        min: f32,
        max: f32,
    },
    ColorRgba,
    SpotAngles,
    Blake3Hex,
    /// Reference to an EntityId (`0` = unset; S11).
    EntityRef,
    /// Reference to a ComponentId (`0` = unset; S11 / s-770).
    ///
    /// Wire `EditSetField` still quarantines type/length (`u64`) only; `accepts` is enforced
    /// fail-closed at resolution (`resolve_component_ref_by_role`) and in the Inspector picker.
    /// `None` permits any role (e.g. `Logic` `SOURCE/TARGET_COMPONENT`).
    ComponentRef {
        accepts: Option<ComponentRole>,
    },
    /// UTF-8 node display name (≤ 64 bytes, no ASCII control characters; S13).
    Utf8Name,
    /// UTF-8 World UI text label (≤ 256 bytes, no ASCII control characters).
    Utf8Text,
    /// Federated `alch://` Asset URI (empty or `alch://[<authority>]/blob/<64-hex>`; ≤ 256 bytes · s-814).
    AssetUri,
    /// Monotonic trigger pulse counter (`U32`, incremented via Fire button / interact; S15).
    TriggerPulse,
    /// Canonical typed dynamic shader parameter override pack (`ADPM` v1, `<= 1024` B · s-1050).
    MaterialDynamicParams,
    /// Ordered array of `ComponentRef` (`N × u64` LE, `N <= max_slots`; empty permitted · s-1103).
    ComponentRefList {
        accepts: Option<ComponentRole>,
        max_slots: usize,
    },
}

impl FieldValueKind {
    /// If this field is a `ComponentRef`, return its accepted role filter (`None` = any role).
    #[inline]
    pub const fn component_ref_accepts(self) -> Option<Option<ComponentRole>> {
        match self {
            Self::ComponentRef { accepts } => Some(accepts),
            _ => None,
        }
    }

    /// True iff this field is a `ComponentRef` that accepts `role`.
    #[inline]
    pub const fn accepts_component_role(self, role: ComponentRole) -> bool {
        match self {
            Self::ComponentRef { accepts: None } => true,
            Self::ComponentRef {
                accepts: Some(expected),
            } => expected as u8 == role as u8,
            _ => false,
        }
    }
}

/// Single specification for a sparse property field (node or component).
pub struct FieldSpec {
    pub field_id: u32,
    pub label: &'static str,
    pub kind: FieldValueKind,
    pub default_value: fn() -> PropValue,
    pub validate: fn(&PropValue) -> bool,
    pub wire_encode: fn(&PropValue) -> Option<Vec<u8>>,
    pub wire_decode: fn(&[u8]) -> Option<PropValue>,
}

impl FieldSpec {
    /// Decode wire bytes and validate against this field's domain constraints.
    #[inline]
    pub fn decode_and_validate(&self, bytes: &[u8]) -> Option<PropValue> {
        (self.wire_decode)(bytes).filter(|v| (self.validate)(v))
    }

    /// Encode a [`PropValue`] to wire bytes (`None` if `value` has an unexpected variant).
    #[inline]
    pub fn encode(&self, value: &PropValue) -> Option<Vec<u8>> {
        (self.wire_encode)(value)
    }

    /// Return the canonical default [`PropValue`] for this field.
    #[inline]
    pub fn default_prop(&self) -> PropValue {
        (self.default_value)()
    }
}

/// Single specification for a registered component kind.
pub struct ComponentSpec {
    pub kind: ComponentKind,
    pub title: &'static str,
    /// Functional role used by rendering, physics, and `ComponentRef` resolution (s-770).
    pub role: ComponentRole,
    /// Legacy 1-level category (kept compatible during s-769 / s-771 migration).
    pub category: ComponentCategory,
    /// Resonite-aligned hierarchical category path (e.g. `&["Assets", "Procedural Meshes"]` · s-769).
    ///
    /// Invariant: non-empty slice of non-empty segments, with `category_path[0] == category.title()`.
    pub category_path: &'static [&'static str],
    /// Optional Ring 2 (`SimArena`) summary bitmask (`COMP_*`) projected on attach/enable changes.
    pub arena_summary_bit: Option<u64>,
    pub fields: &'static [FieldSpec],
}

impl ComponentSpec {
    /// Look up a [`FieldSpec`] belonging to this component by `field_id`.
    pub fn field(&self, field_id: u32) -> Option<&'static FieldSpec> {
        self.fields.iter().find(|f| f.field_id == field_id)
    }
}

// --- Shared codecs & validators ---

pub(super) fn encode_u32_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::U32(u) => Some(encode_flags(u).to_vec()),
        _ => None,
    }
}

pub(super) fn decode_u32_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_flags(bytes).map(PropValue::U32)
}

pub(super) fn encode_f32_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::F32(f) => Some(encode_f32(f).to_vec()),
        _ => None,
    }
}

pub(super) fn decode_f32_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_f32(bytes).map(PropValue::F32)
}

/// Encode [`PropValue::EntityRef`] to 4-byte LE wire bytes (`None` on variant mismatch; S11).
pub fn encode_entity_ref_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::EntityRef(id) => Some(encode_entity_ref(id).to_vec()),
        _ => None,
    }
}

/// Decode 4-byte LE wire bytes into [`PropValue::EntityRef`] (S11).
pub fn decode_entity_ref_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_entity_ref(bytes).map(PropValue::EntityRef)
}

/// Encode [`PropValue::ComponentRef`] to 8-byte LE wire bytes (`None` on variant mismatch; S11).
pub fn encode_component_ref_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::ComponentRef(id) => Some(encode_component_ref(id).to_vec()),
        _ => None,
    }
}

/// Decode 8-byte LE wire bytes into [`PropValue::ComponentRef`] (S11).
pub fn decode_component_ref_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_component_ref(bytes).map(PropValue::ComponentRef)
}

pub(super) fn encode_f32x3_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::F32x3(a) => Some(encode_f32x3(a).to_vec()),
        _ => None,
    }
}

pub(super) fn decode_f32x3_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_f32x3(bytes).map(PropValue::F32x3)
}

pub(super) fn encode_f32x4_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::F32x4(a) => Some(encode_color_rgba(a).to_vec()),
        _ => None,
    }
}

pub(super) fn decode_f32x4_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_color_rgba(bytes).map(PropValue::F32x4)
}

pub(super) fn encode_bytes_prop(v: &PropValue) -> Option<Vec<u8>> {
    match v {
        PropValue::Bytes(b) => Some(b.clone()),
        _ => None,
    }
}

pub(super) fn decode_blake3_hex_prop(bytes: &[u8]) -> Option<PropValue> {
    if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut lower = Vec::with_capacity(64);
    lower.extend(bytes.iter().map(u8::to_ascii_lowercase));
    Some(PropValue::Bytes(lower))
}

pub(super) fn encode_bool_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::Bool(b) => Some(encode_bool_u8(b).to_vec()),
        _ => None,
    }
}

pub(super) fn decode_bool_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_bool_u8(bytes).map(PropValue::Bool)
}

pub(super) fn validate_any_bool(v: &PropValue) -> bool {
    matches!(v, PropValue::Bool(_))
}

pub(super) fn decode_node_name_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_node_name(bytes).map(|s| PropValue::Bytes(s.as_bytes().to_vec()))
}

pub(super) fn validate_node_name(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    std::str::from_utf8(b).is_ok_and(is_valid_node_name)
}

pub(super) fn decode_ui_text_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_ui_text(bytes).map(|s| PropValue::Bytes(s.as_bytes().to_vec()))
}

pub(super) fn validate_ui_text(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    std::str::from_utf8(b).is_ok_and(is_valid_ui_text)
}

pub(super) fn encode_asset_uri_prop(v: &PropValue) -> Option<Vec<u8>> {
    let PropValue::Bytes(b) = v else {
        return None;
    };
    decode_asset_uri(b).map(String::into_bytes)
}

pub(super) fn decode_asset_uri_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_asset_uri(bytes).map(|s| PropValue::Bytes(s.into_bytes()))
}

pub(super) fn validate_asset_uri(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    std::str::from_utf8(b).is_ok_and(is_valid_asset_uri)
}

pub(super) fn validate_primitive_kind(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if primitive_kind::is_valid(*k))
}

pub(super) fn validate_any_u32(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(_))
}

pub(super) fn validate_color_rgba(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if c.iter().all(|x| x.is_finite()))
}

pub(super) fn validate_non_neg_rgba(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if c.iter().all(|&x| x.is_finite() && x >= 0.0))
}

pub(super) fn validate_blake3_hex(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    b.len() == 64 && b.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn validate_positive_f32(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(r) if r.is_finite() && *r > 0.0)
}

pub(super) fn validate_entity_ref(v: &PropValue) -> bool {
    matches!(v, PropValue::EntityRef(_))
}

pub(super) fn validate_component_ref(v: &PropValue) -> bool {
    matches!(v, PropValue::ComponentRef(_))
}

pub(super) fn validate_positive_f32x3(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x3(a) if a.iter().all(|&x| x.is_finite() && x > 0.0))
}

pub(super) fn validate_finite_f32x3(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x3(a) if a.iter().all(|x| x.is_finite()))
}

pub(super) fn validate_material_dynamic_params(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    is_valid_material_dynamic_params_bytes(b)
}

pub(super) fn encode_material_dynamic_params_prop(v: &PropValue) -> Option<Vec<u8>> {
    let PropValue::Bytes(b) = v else {
        return None;
    };
    is_valid_material_dynamic_params_bytes(b).then(|| b.clone())
}

pub(super) fn decode_material_dynamic_params_prop(bytes: &[u8]) -> Option<PropValue> {
    is_valid_material_dynamic_params_bytes(bytes).then(|| PropValue::Bytes(bytes.to_vec()))
}

pub(super) fn validate_mesh_material_slots(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    is_valid_mesh_material_slots_bytes(b)
}

pub(super) fn encode_mesh_material_slots_prop(v: &PropValue) -> Option<Vec<u8>> {
    let PropValue::Bytes(b) = v else {
        return None;
    };
    is_valid_mesh_material_slots_bytes(b).then(|| b.clone())
}

pub(super) fn decode_mesh_material_slots_prop(bytes: &[u8]) -> Option<PropValue> {
    is_valid_mesh_material_slots_bytes(bytes).then(|| PropValue::Bytes(bytes.to_vec()))
}
