//! `QuadMesh` procedural mesh component specification (`Assets / Procedural Meshes`, s-812).
//!
//! Guarantees:
//! - Defines finite positive `Width` (local X) and `Depth` (local Z) fields (`F32Positive`).
//! - Both field IDs reside in the `ComponentKind::QuadMesh = 18` band (`1800..=1899`).
//! - Pure asset provider (`arena_summary_bit = None`, `ComponentRole::Mesh`).
//!
//! Non-guarantees:
//! - Mesh baking, double-sided winding, or runtime vertex generation (handled by client scene projection).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32_prop, encode_f32_prop, validate_positive_f32, ComponentCategory, ComponentSpec,
    FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default `QuadMesh` full width along local X in meters when unset.
pub const QUAD_MESH_DEFAULT_WIDTH: f32 = 1.0;

/// Default `QuadMesh` full depth along local Z in meters when unset.
pub const QUAD_MESH_DEFAULT_DEPTH: f32 = 1.0;

/// Sparse field specifications for [`ComponentKind::QuadMesh`].
static QUAD_MESH_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::QUAD_MESH_WIDTH,
        label: "Width",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(QUAD_MESH_DEFAULT_WIDTH),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::QUAD_MESH_DEPTH,
        label: "Depth",
        kind: FieldValueKind::F32Positive,
        default_value: || PropValue::F32(QUAD_MESH_DEFAULT_DEPTH),
        validate: validate_positive_f32,
        wire_encode: encode_f32_prop,
        wire_decode: decode_f32_prop,
    },
];

/// Static component specification for [`ComponentKind::QuadMesh`].
pub static QUAD_MESH_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::QuadMesh,
    title: "QuadMesh",
    role: ComponentRole::Mesh,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Procedural Meshes"],
    arena_summary_bit: None,
    fields: QUAD_MESH_FIELD_SPECS,
};
