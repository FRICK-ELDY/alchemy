//! Thin public facade over [`super::components`] for Ring 1 `ComponentKind`, `ComponentSpec`,
//! `FieldSpec`, and `NODE_FIELD_SPECS` (S1 / s-769).
//!
//! Guarantees:
//! - Preserves all existing `scene_store` public re-exports without behavior change.
//! - Delegates every definition to the modular [`super::components`] tree.
//!
//! Non-guarantees:
//! - Dense Transform (`POS_*` / `ROT_QUAT` / `SCALE_*`) — those live in Ring 2 (`SimArena`).

#![forbid(unsafe_code)]

pub use super::components::{
    categories_with_component_specs, category_path_children, category_path_children_from,
    component_specs_in_category, component_specs_with_role, decode_component_ref_prop,
    decode_entity_ref_prop, encode_component_ref_prop, encode_entity_ref_prop, lookup_field_spec,
    sphere_preset_index_for_segments, sphere_segment_count_for_preset, CategoryPathChildren,
    ColliderAssetView, ComponentCategory, ComponentKind, ComponentRole, ComponentSpec, FieldSpec,
    FieldValueKind, MaterialAssetView, MeshAssetView, ResolvedRendererView, ALL_COMPONENT_SPECS,
    BOX_COLLIDER_COMPONENT_SPEC, BOX_MESH_COMPONENT_SPEC, GRABBABLE_COMPONENT_SPEC,
    LIGHT_COMPONENT_SPEC, LIGHT_FIELD_SPECS, LOGIC_COMPONENT_SPEC, LOGIC_FIELD_SPECS,
    MATERIAL_COMPONENT_SPEC, MATERIAL_FIELD_SPECS, MAX_CATEGORY_PATH_SUBCATEGORIES,
    MESH_RENDERER_COMPONENT_SPEC, NODE_FIELD_SPECS, OBJECT_ROOT_COMPONENT_SPEC,
    SPHERE_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_DEFAULT_RADIUS, SPHERE_MESH_COMPONENT_SPEC,
    SPHERE_MESH_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_SEGMENTS_PRESET, SPHERE_MESH_SEGMENT_COUNTS,
    SPHERE_MESH_SEGMENT_PRESET_LABELS,
};
