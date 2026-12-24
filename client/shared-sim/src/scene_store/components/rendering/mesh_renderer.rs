//! `MeshRenderer` component specification (`Rendering`, s-714 / s-715 / s-734 / s-769 / s-1103).
//!
//! Guarantees:
//! - Owns Ring 2 `COMP_MESH_RENDER` summary projection.
//! - Uses `ComponentRef(0)` as the unset sentinel for explicit `Mesh` / `Material` links.
//! - Supports ordered submesh material slot arrays via `MESH_RENDERER_MATERIALS` (700, up to
//!   `MAX_MESH_MATERIAL_SLOTS = 16` slots) while keeping frozen `MESH_RENDERER_MATERIAL` (64).
//!
//! Non-guarantees:
//! - More than `MAX_MESH_MATERIAL_SLOTS` slots or implicit `0` same-entity fallback (rejected at draw projection).

use alchemy_protocol::{edit_field_id, MAX_MESH_MATERIAL_SLOTS};

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_component_ref_prop, decode_mesh_material_slots_prop, encode_component_ref_prop,
    encode_mesh_material_slots_prop, validate_component_ref, validate_mesh_material_slots,
    ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Mesh／Material FieldSpec defaults use `ComponentRef(0)` as the **unset** sentinel
/// (s-734). Draw projection treats `0` as unresolved — never as same-entity implicit.
static MESH_RENDERER_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::MESH_RENDERER_MESH,
        label: "Mesh",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Mesh),
        },
        // Unset sentinel (not an implicit same-entity pick).
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MESH_RENDERER_MATERIAL,
        label: "Material",
        kind: FieldValueKind::ComponentRef {
            accepts: Some(ComponentRole::Material),
        },
        // Unset sentinel (not an implicit same-entity pick).
        default_value: || PropValue::ComponentRef(0),
        validate: validate_component_ref,
        wire_encode: encode_component_ref_prop,
        wire_decode: decode_component_ref_prop,
    },
    FieldSpec {
        field_id: edit_field_id::MESH_RENDERER_MATERIALS,
        label: "Materials",
        kind: FieldValueKind::ComponentRefList {
            accepts: Some(ComponentRole::Material),
            max_slots: MAX_MESH_MATERIAL_SLOTS,
        },
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_mesh_material_slots,
        wire_encode: encode_mesh_material_slots_prop,
        wire_decode: decode_mesh_material_slots_prop,
    },
];

/// Static component specification for [`ComponentKind::MeshRenderer`].
pub static MESH_RENDERER_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::MeshRenderer,
    title: "MeshRenderer",
    role: ComponentRole::Renderer,
    category: ComponentCategory::Rendering,
    category_path: &["Rendering"],
    arena_summary_bit: Some(crate::sim_arena::COMP_MESH_RENDER),
    fields: MESH_RENDERER_FIELD_SPECS,
};
