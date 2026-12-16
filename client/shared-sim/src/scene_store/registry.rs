//! Single static registry for `ComponentKind`, `ComponentSpec`, and `FieldSpec` (S1).
//!
//! Guarantees:
//! - One source of truth for sparse field types, value ranges, default [`PropValue`],
//!   and wire encode/decode shared by host quarantine (`host-server`) and client UI (`client/app`).
//! - Fixed [`ComponentKind`] registry (no dynamic untrusted script/component loading).
//!
//! Non-guarantees:
//! - Dense Transform (`POS_*` / `ROT_*` / `SCALE_*`) — those live in Ring 2 (`EpochSheet`/`SimArena`).
//! - Dynamic user-defined Dual-AST shader uniform slices (future slice).

#![forbid(unsafe_code)]

use alchemy_protocol::{
    decode_bool_u8, decode_color_rgba, decode_component_ref, decode_entity_ref, decode_f32,
    decode_f32x3, decode_flags, decode_node_name, edit_field_id, encode_bool_u8, encode_color_rgba,
    encode_component_ref, encode_entity_ref, encode_f32, encode_f32x3, encode_flags,
    is_valid_node_name, primitive_kind,
};

use super::PropValue;

/// Inspector / browser category for [`ComponentSpec`] (s-714 · Resonite-inspired).
///
/// Guarantees: browser UI lists kinds via [`ComponentSpec::category`] only (no hardcoded kind lists).
/// Non-guarantees: full Resonite category tree, Hidden components, plugins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentCategory {
    Assets,
    Rendering,
    Physics,
    Interaction,
    Data,
    World,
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
            Self::Uncategorized => "Uncategorized",
        }
    }
}

/// Fixed component kind registry (Ring 1 Scene Store).
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentKind {
    Material = 1,
    Light = 2,
    /// Sandboxed Dual-AST reactive logic node (S15).
    Logic = 3,
    /// Object boundary marker (Resonite ObjectRoot · s-714). Fields: none (Enabled via SetComponentEnabled).
    ObjectRoot = 4,
    /// Grab capability marker (execution projection · s-715).
    Grabbable = 5,
    /// Procedural box mesh params (shape SSoT · s-714 / s-715).
    BoxMesh = 6,
    /// Draw binding Mesh Ref + Material Ref (summary ownership moves here in s-715).
    MeshRenderer = 7,
    /// Box collider half-extent (execution projection · s-715).
    BoxCollider = 8,
}

impl ComponentKind {
    /// Total number of registered component kinds (for fixed-size kind-indexed tables · S17).
    pub const COUNT: usize = 8;

    /// Dense 0-based index into kind-indexed tables (`0..Self::COUNT`).
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Material => 0,
            Self::Light => 1,
            Self::Logic => 2,
            Self::ObjectRoot => 3,
            Self::Grabbable => 4,
            Self::BoxMesh => 5,
            Self::MeshRenderer => 6,
            Self::BoxCollider => 7,
        }
    }

    /// Convert to wire/digest `u16` discriminant.
    #[inline]
    pub const fn as_u16(self) -> u16 {
        self as u16
    }

    /// Parse from wire/digest `u16` discriminant (unknown → `None` · host quarantine fail-closed).
    #[inline]
    pub const fn from_u16(v: u16) -> Option<Self> {
        match v {
            1 => Some(Self::Material),
            2 => Some(Self::Light),
            3 => Some(Self::Logic),
            4 => Some(Self::ObjectRoot),
            5 => Some(Self::Grabbable),
            6 => Some(Self::BoxMesh),
            7 => Some(Self::MeshRenderer),
            8 => Some(Self::BoxCollider),
            _ => None,
        }
    }

    /// Ring 2 [`crate::sim_arena`] summary bit mapped to this component kind (S4 · §5.3 / S15).
    ///
    /// s-715 (W1): draw summary is owned by [`Self::MeshRenderer`] only (`COMP_MESH_RENDER`).
    /// [`Self::Material`] no longer projects that bit (design §8.1). Collider / Grab follow
    /// [`Self::BoxCollider`] / [`Self::Grabbable`].
    #[inline]
    pub const fn arena_summary_bit(self) -> Option<u64> {
        match self {
            Self::Material | Self::ObjectRoot | Self::BoxMesh => None,
            Self::MeshRenderer => Some(crate::sim_arena::COMP_MESH_RENDER),
            Self::BoxCollider => Some(crate::sim_arena::COMP_COLLIDER),
            Self::Grabbable => Some(crate::sim_arena::COMP_GRABBABLE),
            Self::Light => Some(crate::sim_arena::COMP_LIGHT),
            Self::Logic => Some(crate::sim_arena::COMP_LOGIC),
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
    F32Range {
        min: f32,
        max: f32,
    },
    F32Positive,
    /// `3×f32` LE vector (BoxMesh / BoxCollider Size · s-714).
    F32x3,
    ColorRgba,
    SpotAngles,
    Blake3Hex,
    /// Reference to an EntityId (`0` = unset; S11).
    EntityRef,
    /// Reference to a ComponentId (`0` = unset; S11).
    ComponentRef,
    /// UTF-8 node display name (≤ 64 bytes, no ASCII control characters; S13).
    Utf8Name,
    /// Monotonic trigger pulse counter (`U32`, incremented via Fire button / interact; S15).
    TriggerPulse,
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
    pub category: ComponentCategory,
    /// Optional Ring 2 (`SimArena`) summary bitmask (`COMP_*`) projected on attach/enable changes.
    ///
    /// Must match [`ComponentKind::arena_summary_bit`] for kinds that already project.
    /// New s-714 kinds keep `None` until s-715 switches draw/collider/grab projection.
    pub arena_summary_bit: Option<u64>,
    pub fields: &'static [FieldSpec],
}

impl ComponentSpec {
    /// Look up the static [`ComponentSpec`] for `kind`.
    #[inline]
    pub const fn lookup(kind: ComponentKind) -> &'static ComponentSpec {
        match kind {
            ComponentKind::Material => &MATERIAL_COMPONENT_SPEC,
            ComponentKind::Light => &LIGHT_COMPONENT_SPEC,
            ComponentKind::Logic => &LOGIC_COMPONENT_SPEC,
            ComponentKind::ObjectRoot => &OBJECT_ROOT_COMPONENT_SPEC,
            ComponentKind::Grabbable => &GRABBABLE_COMPONENT_SPEC,
            ComponentKind::BoxMesh => &BOX_MESH_COMPONENT_SPEC,
            ComponentKind::MeshRenderer => &MESH_RENDERER_COMPONENT_SPEC,
            ComponentKind::BoxCollider => &BOX_COLLIDER_COMPONENT_SPEC,
        }
    }

    /// Look up a [`FieldSpec`] belonging to this component by `field_id`.
    pub fn field(&self, field_id: u32) -> Option<&'static FieldSpec> {
        self.fields.iter().find(|f| f.field_id == field_id)
    }
}

/// Specs in `category` (deterministic `ALL_COMPONENT_SPECS` order). Empty categories yield empty.
#[inline]
pub fn component_specs_in_category(category: ComponentCategory) -> Vec<&'static ComponentSpec> {
    ALL_COMPONENT_SPECS
        .iter()
        .copied()
        .filter(|spec| spec.category == category)
        .collect()
}

/// Non-empty categories with their kinds (for component browser · s-716).
#[inline]
pub fn categories_with_component_specs() -> Vec<(ComponentCategory, Vec<&'static ComponentSpec>)> {
    ComponentCategory::ALL
        .iter()
        .copied()
        .filter_map(|category| {
            let specs = component_specs_in_category(category);
            (!specs.is_empty()).then_some((category, specs))
        })
        .collect()
}

// --- Shared codecs & validators ---

fn encode_u32_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::U32(u) => Some(encode_flags(u).to_vec()),
        _ => None,
    }
}

fn decode_u32_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_flags(bytes).map(PropValue::U32)
}

fn encode_f32_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::F32(f) => Some(encode_f32(f).to_vec()),
        _ => None,
    }
}

fn decode_f32_prop(bytes: &[u8]) -> Option<PropValue> {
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

fn encode_f32x3_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::F32x3(a) => Some(encode_f32x3(a).to_vec()),
        _ => None,
    }
}

fn decode_f32x3_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_f32x3(bytes).map(PropValue::F32x3)
}

fn encode_f32x4_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::F32x4(a) => Some(encode_color_rgba(a).to_vec()),
        _ => None,
    }
}

fn decode_f32x4_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_color_rgba(bytes).map(PropValue::F32x4)
}

fn encode_bytes_prop(v: &PropValue) -> Option<Vec<u8>> {
    match v {
        PropValue::Bytes(b) => Some(b.clone()),
        _ => None,
    }
}

fn decode_blake3_hex_prop(bytes: &[u8]) -> Option<PropValue> {
    if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut lower = Vec::with_capacity(64);
    lower.extend(bytes.iter().map(u8::to_ascii_lowercase));
    Some(PropValue::Bytes(lower))
}

fn encode_bool_prop(v: &PropValue) -> Option<Vec<u8>> {
    match *v {
        PropValue::Bool(b) => Some(encode_bool_u8(b).to_vec()),
        _ => None,
    }
}

fn decode_bool_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_bool_u8(bytes).map(PropValue::Bool)
}

fn validate_any_bool(v: &PropValue) -> bool {
    matches!(v, PropValue::Bool(_))
}

fn decode_node_name_prop(bytes: &[u8]) -> Option<PropValue> {
    decode_node_name(bytes).map(|s| PropValue::Bytes(s.as_bytes().to_vec()))
}

fn validate_node_name(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    std::str::from_utf8(b).is_ok_and(is_valid_node_name)
}

fn validate_primitive_kind(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if primitive_kind::is_valid(*k))
}

fn validate_any_u32(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(_))
}

fn validate_color_rgba(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if c.iter().all(|x| x.is_finite()))
}

fn validate_non_neg_rgba(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x4(c) if c.iter().all(|&x| x.is_finite() && x >= 0.0))
}

fn validate_blake3_hex(v: &PropValue) -> bool {
    let PropValue::Bytes(b) = v else {
        return false;
    };
    b.len() == 64 && b.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_material_shader(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 1)
}

fn validate_metallic(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if f.is_finite() && (0.0..=1.0).contains(f))
}

fn validate_roughness(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if f.is_finite() && (0.04..=1.0).contains(f))
}

fn validate_light_kind(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 3)
}

fn validate_positive_f32(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(r) if r.is_finite() && *r > 0.0)
}

fn validate_spot_angles(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(a)
            if a.iter().all(|x| x.is_finite())
                && (-1.0..=1.0).contains(&a[0])
                && (-1.0..=1.0).contains(&a[1])
                && a[0] >= a[1]
    )
}

fn validate_logic_kind(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 7)
}

fn validate_logic_target_op(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 7)
}

fn validate_logic_compare_op(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(k) if *k <= 4)
}

fn validate_logic_scalar(v: &PropValue) -> bool {
    matches!(v, PropValue::F32(f) if f.is_finite() && (-1000.0..=1000.0).contains(f))
}

fn validate_entity_ref(v: &PropValue) -> bool {
    matches!(v, PropValue::EntityRef(_))
}

fn validate_component_ref(v: &PropValue) -> bool {
    matches!(v, PropValue::ComponentRef(_))
}

fn validate_positive_f32x3(v: &PropValue) -> bool {
    matches!(v, PropValue::F32x3(a) if a.iter().all(|&x| x.is_finite() && x > 0.0))
}

// --- Node-level sparse fields ---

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

// --- Component specs ---

static MATERIAL_SHADER_LABELS: &[&str] = &["PBS", "Toon"];
static LIGHT_KIND_LABELS: &[&str] = &["None", "Directional", "Point", "Spot"];

pub static MATERIAL_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::MATERIAL_SHADER,
        label: "Shader",
        kind: FieldValueKind::U32Enum {
            labels: MATERIAL_SHADER_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_material_shader,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_METALLIC,
        label: "Metallic",
        kind: FieldValueKind::F32Range { min: 0.0, max: 1.0 },
        default_value: || PropValue::F32(0.0),
        validate: validate_metallic,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_ROUGHNESS,
        label: "Roughness",
        kind: FieldValueKind::F32Range {
            min: 0.04,
            max: 1.0,
        },
        default_value: || PropValue::F32(0.5),
        validate: validate_roughness,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MATERIAL_EMISSIVE_RGBA,
        label: "Emissive",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        validate: validate_non_neg_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
];

pub static LIGHT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::LIGHT_KIND,
        label: "Kind",
        kind: FieldValueKind::U32Enum {
            labels: LIGHT_KIND_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_light_kind,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LIGHT_COLOR_RGBA,
        label: "Color",
        kind: FieldValueKind::ColorRgba,
        default_value: || PropValue::F32x4([1.0, 1.0, 1.0, 1.0]),
        validate: validate_non_neg_rgba,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LIGHT_RANGE,
        label: "Range",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(10.0),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LIGHT_SPOT_ANGLES,
        label: "Spot Angles",
        kind: FieldValueKind::SpotAngles,
        default_value: || PropValue::F32x4([0.95, 0.85, 0.0, 0.0]),
        validate: validate_spot_angles,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
];

static LOGIC_KIND_LABELS: &[&str] = &[
    "Switch", "Timer", "Variable", "Branch", "Driver", "MathLerp", "MathAdd", "MathMul",
];
static LOGIC_TARGET_OP_LABELS: &[&str] = &[
    "ToggleLight",
    "LightIntensity",
    "SetEmissive",
    "MoveDoorY",
    "RotateDoorYaw",
    "SetNodeActive",
    "ToggleVar",
    "SetFieldF32",
];
static LOGIC_COMPARE_OP_LABELS: &[&str] = &["Truthy", "Equal", "Greater", "Less", "Not"];

pub static LOGIC_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::LOGIC_KIND,
        label: "Logic Kind",
        kind: FieldValueKind::U32Enum {
            labels: LOGIC_KIND_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_logic_kind,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_PULSE,
        label: "Trigger",
        kind: FieldValueKind::TriggerPulse,
        default_value: || PropValue::U32(0),
        validate: validate_any_u32,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_SOURCE_ENTITY,
        label: "Src Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_SOURCE_COMPONENT,
        label: "Src Comp",
        kind: FieldValueKind::ComponentRef,
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_TARGET_ENTITY,
        label: "Dst Entity",
        kind: FieldValueKind::EntityRef,
        default_value: || PropValue::EntityRef(0),
        validate: validate_entity_ref,
        wire_encode: encode_entity_ref_prop,
        wire_decode: decode_entity_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_TARGET_COMPONENT,
        label: "Dst Comp",
        kind: FieldValueKind::ComponentRef,
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_TARGET_OP,
        label: "Target Op",
        kind: FieldValueKind::U32Enum {
            labels: LOGIC_TARGET_OP_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_logic_target_op,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_COMPARE_OP,
        label: "Compare",
        kind: FieldValueKind::U32Enum {
            labels: LOGIC_COMPARE_OP_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_logic_compare_op,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_VALUE_A,
        label: "Value A",
        kind: FieldValueKind::F32Range {
            min: -1000.0,
            max: 1000.0,
        },
        default_value: || PropValue::F32(0.0),
        validate: validate_logic_scalar,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::LOGIC_VALUE_B,
        label: "Value B",
        kind: FieldValueKind::F32Range {
            min: -1000.0,
            max: 1000.0,
        },
        default_value: || PropValue::F32(1.0),
        validate: validate_logic_scalar,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

pub static MATERIAL_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Material,
    // Wire discriminant stays `Material`; browser display name is PBS Metallic (s-714).
    title: "PBS Metallic",
    category: ComponentCategory::Assets,
    // s-715: Material no longer owns COMP_MESH_RENDER (MeshRenderer does).
    arena_summary_bit: None,
    fields: MATERIAL_FIELD_SPECS,
};

pub static LIGHT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Light,
    title: "Light",
    category: ComponentCategory::World,
    arena_summary_bit: Some(crate::sim_arena::COMP_LIGHT),
    fields: LIGHT_FIELD_SPECS,
};

pub static LOGIC_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Logic,
    title: "Logic",
    category: ComponentCategory::Uncategorized,
    arena_summary_bit: Some(crate::sim_arena::COMP_LOGIC),
    fields: LOGIC_FIELD_SPECS,
};

/// ObjectRoot: marker only (Enabled via `SetComponentEnabled`; no sparse fields · s-714).
pub static OBJECT_ROOT_FIELD_SPECS: &[FieldSpec] = &[];

pub static OBJECT_ROOT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::ObjectRoot,
    title: "ObjectRoot",
    category: ComponentCategory::Data,
    arena_summary_bit: None,
    fields: OBJECT_ROOT_FIELD_SPECS,
};

pub static GRABBABLE_FIELD_SPECS: &[FieldSpec] = &[FieldSpec {
    field_id: edit_field_id::GRABBABLE_SCALABLE,
    label: "Scalable",
    kind: FieldValueKind::Bool,
    default_value: || PropValue::Bool(true),
    validate: validate_any_bool,
    wire_encode: encode_bool_prop,
    wire_decode: decode_bool_prop,
}];

pub static GRABBABLE_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Grabbable,
    title: "Grabbable",
    category: ComponentCategory::Interaction,
    arena_summary_bit: Some(crate::sim_arena::COMP_GRABBABLE),
    fields: GRABBABLE_FIELD_SPECS,
};

pub static BOX_MESH_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::BOX_MESH_SIZE,
        label: "Size",
        kind: FieldValueKind::F32x3,
        default_value: || PropValue::F32x3([0.5, 0.5, 0.5]),
        validate: validate_positive_f32x3,
        wire_encode: encode_f32x3_prop,
        wire_decode: decode_f32x3_prop,
    },
    FieldSpec {
        field_id: edit_field_id::BOX_MESH_UV_SCALE,
        label: "UV Scale",
        kind: FieldValueKind::F32x3,
        default_value: || PropValue::F32x3([1.0, 1.0, 1.0]),
        validate: validate_positive_f32x3,
        wire_encode: encode_f32x3_prop,
        wire_decode: decode_f32x3_prop,
    },
];

pub static BOX_MESH_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::BoxMesh,
    title: "BoxMesh",
    category: ComponentCategory::Assets,
    arena_summary_bit: None,
    fields: BOX_MESH_FIELD_SPECS,
};

/// Mesh／Material FieldSpec defaults use `ComponentRef(0)` as the **unset** sentinel
/// (s-734). Draw projection treats `0` as unresolved — never as same-entity implicit.
pub static MESH_RENDERER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::MESH_RENDERER_MESH,
        label: "Mesh",
        kind: FieldValueKind::ComponentRef,
        // Unset sentinel (not an implicit same-entity pick).
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MESH_RENDERER_MATERIAL,
        label: "Material",
        kind: FieldValueKind::ComponentRef,
        // Unset sentinel (not an implicit same-entity pick).
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
];

pub static MESH_RENDERER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::MeshRenderer,
    title: "MeshRenderer",
    category: ComponentCategory::Rendering,
    arena_summary_bit: Some(crate::sim_arena::COMP_MESH_RENDER),
    fields: MESH_RENDERER_FIELD_SPECS,
};

pub static BOX_COLLIDER_FIELD_SPECS: &[FieldSpec] = &[FieldSpec {
    field_id: edit_field_id::BOX_COLLIDER_SIZE,
    label: "Size",
    kind: FieldValueKind::F32x3,
    default_value: || PropValue::F32x3([0.5, 0.5, 0.5]),
    validate: validate_positive_f32x3,
    wire_encode: encode_f32x3_prop,
    wire_decode: decode_f32x3_prop,
}];

pub static BOX_COLLIDER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::BoxCollider,
    title: "BoxCollider",
    category: ComponentCategory::Physics,
    arena_summary_bit: Some(crate::sim_arena::COMP_COLLIDER),
    fields: BOX_COLLIDER_FIELD_SPECS,
};

/// All registered component specifications in deterministic order.
pub static ALL_COMPONENT_SPECS: &[&ComponentSpec] = &[
    &MATERIAL_COMPONENT_SPEC,
    &LIGHT_COMPONENT_SPEC,
    &LOGIC_COMPONENT_SPEC,
    &OBJECT_ROOT_COMPONENT_SPEC,
    &GRABBABLE_COMPONENT_SPEC,
    &BOX_MESH_COMPONENT_SPEC,
    &MESH_RENDERER_COMPONENT_SPEC,
    &BOX_COLLIDER_COMPONENT_SPEC,
];

/// Look up any sparse [`FieldSpec`] (node-level or component-level) by wire `field_id`.
pub fn lookup_field_spec(field_id: u32) -> Option<&'static FieldSpec> {
    if let Some(spec) = NODE_FIELD_SPECS.iter().find(|f| f.field_id == field_id) {
        return Some(spec);
    }
    for comp in ALL_COMPONENT_SPECS {
        if let Some(spec) = comp.field(field_id) {
            return Some(spec);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_kind_u16_roundtrip() {
        let kinds = [
            ComponentKind::Material,
            ComponentKind::Light,
            ComponentKind::Logic,
            ComponentKind::ObjectRoot,
            ComponentKind::Grabbable,
            ComponentKind::BoxMesh,
            ComponentKind::MeshRenderer,
            ComponentKind::BoxCollider,
        ];
        assert_eq!(kinds.len(), ComponentKind::COUNT);
        for kind in kinds {
            assert_eq!(ComponentKind::from_u16(kind.as_u16()), Some(kind));
            assert!(kind.index() < ComponentKind::COUNT);
        }
        assert_eq!(ComponentKind::from_u16(0), None);
        assert_eq!(ComponentKind::from_u16(9), None);
        assert_eq!(ComponentKind::from_u16(99), None);
    }

    #[test]
    fn host_quarantine_accepts_new_kinds_rejects_unknown() {
        // Mirrors host `ComponentKind::from_u16` fail-closed gate (edit AttachComponent).
        for kind in [
            ComponentKind::ObjectRoot,
            ComponentKind::Grabbable,
            ComponentKind::BoxMesh,
            ComponentKind::MeshRenderer,
            ComponentKind::BoxCollider,
        ] {
            assert!(ComponentKind::from_u16(kind.as_u16()).is_some());
        }
        assert!(ComponentKind::from_u16(0).is_none());
        assert!(ComponentKind::from_u16(u16::MAX).is_none());
    }

    #[test]
    fn w1_mesh_renderer_owns_mesh_render_summary_bits() {
        assert_eq!(ComponentKind::Material.arena_summary_bit(), None);
        assert_eq!(
            ComponentSpec::lookup(ComponentKind::Material).arena_summary_bit,
            None
        );
        assert_eq!(
            ComponentKind::MeshRenderer.arena_summary_bit(),
            Some(crate::sim_arena::COMP_MESH_RENDER)
        );
        assert_eq!(
            ComponentKind::BoxCollider.arena_summary_bit(),
            Some(crate::sim_arena::COMP_COLLIDER)
        );
        assert_eq!(
            ComponentKind::Grabbable.arena_summary_bit(),
            Some(crate::sim_arena::COMP_GRABBABLE)
        );
        assert_eq!(ComponentKind::ObjectRoot.arena_summary_bit(), None);
        assert_eq!(ComponentKind::BoxMesh.arena_summary_bit(), None);
        assert_eq!(
            ComponentSpec::lookup(ComponentKind::MeshRenderer).arena_summary_bit,
            Some(crate::sim_arena::COMP_MESH_RENDER)
        );
        assert_eq!(
            ComponentSpec::lookup(ComponentKind::BoxCollider).arena_summary_bit,
            Some(crate::sim_arena::COMP_COLLIDER)
        );
        assert_eq!(
            ComponentSpec::lookup(ComponentKind::Grabbable).arena_summary_bit,
            Some(crate::sim_arena::COMP_GRABBABLE)
        );
    }

    #[test]
    fn category_lists_kinds_including_legacy() {
        let listed = categories_with_component_specs();
        let titles: Vec<&str> = listed.iter().map(|(c, _)| c.title()).collect();
        assert_eq!(
            titles,
            vec![
                "Assets",
                "Rendering",
                "Physics",
                "Interaction",
                "Data",
                "World",
                "Uncategorized",
            ]
        );

        let assets: Vec<_> = component_specs_in_category(ComponentCategory::Assets)
            .iter()
            .map(|s| (s.kind, s.title))
            .collect();
        assert_eq!(
            assets,
            vec![
                (ComponentKind::Material, "PBS Metallic"),
                (ComponentKind::BoxMesh, "BoxMesh"),
            ]
        );
        assert_eq!(
            component_specs_in_category(ComponentCategory::World)[0].kind,
            ComponentKind::Light
        );
        assert_eq!(
            component_specs_in_category(ComponentCategory::Uncategorized)[0].kind,
            ComponentKind::Logic
        );
        assert_eq!(
            component_specs_in_category(ComponentCategory::Rendering)[0].kind,
            ComponentKind::MeshRenderer
        );
        assert_eq!(
            component_specs_in_category(ComponentCategory::Physics)[0].kind,
            ComponentKind::BoxCollider
        );
        assert_eq!(
            component_specs_in_category(ComponentCategory::Interaction)[0].kind,
            ComponentKind::Grabbable
        );
        assert_eq!(
            component_specs_in_category(ComponentCategory::Data)[0].kind,
            ComponentKind::ObjectRoot
        );
        assert_eq!(ALL_COMPONENT_SPECS.len(), ComponentKind::COUNT);
    }

    #[test]
    fn all_sparse_fields_are_registered_and_roundtrip_defaults() {
        let ids = [
            edit_field_id::FLAGS,
            edit_field_id::COLOR_RGBA,
            edit_field_id::MATERIAL_SHADER,
            edit_field_id::MATERIAL_METALLIC,
            edit_field_id::MATERIAL_ROUGHNESS,
            edit_field_id::MATERIAL_EMISSIVE_RGBA,
            edit_field_id::LIGHT_KIND,
            edit_field_id::LIGHT_COLOR_RGBA,
            edit_field_id::LIGHT_RANGE,
            edit_field_id::LIGHT_SPOT_ANGLES,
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
            edit_field_id::GRABBABLE_SCALABLE,
            edit_field_id::BOX_MESH_SIZE,
            edit_field_id::BOX_MESH_UV_SCALE,
            edit_field_id::MESH_RENDERER_MESH,
            edit_field_id::MESH_RENDERER_MATERIAL,
            edit_field_id::BOX_COLLIDER_SIZE,
        ];
        for id in ids {
            let spec = lookup_field_spec(id).unwrap_or_else(|| panic!("missing FieldSpec {id}"));
            let def = spec.default_prop();
            assert!((spec.validate)(&def), "default must validate for {id}");
            let enc = spec
                .encode(&def)
                .unwrap_or_else(|| panic!("default encode failed for {id}"));
            let dec = spec
                .decode_and_validate(&enc)
                .unwrap_or_else(|| panic!("default roundtrip failed for {id}"));
            assert_eq!(dec, def);
        }
        // BLAKE3 is registered; empty default is intentionally not a valid 64-hex hash.
        let b3 = lookup_field_spec(edit_field_id::BLAKE3).expect("BLAKE3 spec");
        let hex = "a".repeat(64);
        assert_eq!(
            b3.decode_and_validate(hex.as_bytes()),
            Some(PropValue::Bytes(hex.into_bytes()))
        );
        assert_eq!(b3.decode_and_validate(b"not-a-hash"), None);

        // HALF_EXTENT is registered; 0.0 default is intentionally not a box (>0.0 required; S12).
        let he = lookup_field_spec(edit_field_id::HALF_EXTENT).expect("HALF_EXTENT spec");
        assert_eq!(
            he.decode_and_validate(&encode_f32(0.25)),
            Some(PropValue::F32(0.25))
        );
        assert_eq!(he.decode_and_validate(&encode_f32(0.0)), None);
        assert_eq!(he.decode_and_validate(&encode_f32(-0.5)), None);
    }

    #[test]
    fn range_validation_rejects_out_of_bounds() {
        let shader = lookup_field_spec(edit_field_id::MATERIAL_SHADER).unwrap();
        assert!(shader.decode_and_validate(&encode_flags(1)).is_some());
        assert!(shader.decode_and_validate(&encode_flags(2)).is_none());

        let metallic = lookup_field_spec(edit_field_id::MATERIAL_METALLIC).unwrap();
        assert!(metallic.decode_and_validate(&encode_f32(0.5)).is_some());
        assert!(metallic.decode_and_validate(&encode_f32(-0.01)).is_none());
        assert!(metallic.decode_and_validate(&encode_f32(1.01)).is_none());

        let roughness = lookup_field_spec(edit_field_id::MATERIAL_ROUGHNESS).unwrap();
        assert!(roughness.decode_and_validate(&encode_f32(0.04)).is_some());
        assert!(roughness.decode_and_validate(&encode_f32(0.03)).is_none());

        let range = lookup_field_spec(edit_field_id::LIGHT_RANGE).unwrap();
        assert!(range.decode_and_validate(&encode_f32(0.1)).is_some());
        assert!(range.decode_and_validate(&encode_f32(0.0)).is_none());
        assert!(range.decode_and_validate(&encode_f32(-5.0)).is_none());

        let spot = lookup_field_spec(edit_field_id::LIGHT_SPOT_ANGLES).unwrap();
        assert!(spot
            .decode_and_validate(&encode_color_rgba([0.9, 0.8, 0.0, 0.0]))
            .is_some());
        assert!(spot
            .decode_and_validate(&encode_color_rgba([0.7, 0.8, 0.0, 0.0]))
            .is_none());

        let size = lookup_field_spec(edit_field_id::BOX_MESH_SIZE).unwrap();
        assert!(size
            .decode_and_validate(&encode_f32x3([0.5, 0.5, 0.5]))
            .is_some());
        assert!(size
            .decode_and_validate(&encode_f32x3([0.0, 0.5, 0.5]))
            .is_none());
        assert!(size
            .decode_and_validate(&encode_f32x3([-1.0, 0.5, 0.5]))
            .is_none());

        let collider = lookup_field_spec(edit_field_id::BOX_COLLIDER_SIZE).unwrap();
        assert!(collider
            .decode_and_validate(&encode_f32x3([1.0, 2.0, 3.0]))
            .is_some());
        assert!(collider
            .decode_and_validate(&encode_f32x3([1.0, 0.0, 3.0]))
            .is_none());
    }
}
