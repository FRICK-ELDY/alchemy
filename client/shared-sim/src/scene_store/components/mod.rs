//! Modular Ring 1 component registry organized by Resonite-aligned categories (s-769).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Single source of truth for `ComponentKind`, `ComponentSpec`, `FieldSpec`, and `NODE_FIELD_SPECS`.
//!
//! Non-guarantees:
//! - Dynamic/untrusted runtime component registration or Ring 2 dense transforms.

mod assets;
mod catalog;
mod data;
mod interaction;
mod node_fields;
mod physics;
mod rendering;
mod roles;
mod spec;
mod ui;
mod world;

#[cfg(test)]
mod tests;

pub use assets::{
    sphere_preset_index_for_segments, sphere_segment_count_for_preset, BOX_MESH_COMPONENT_SPEC,
    MATERIAL_COMPONENT_SPEC, MATERIAL_FIELD_SPECS, QUAD_MESH_COMPONENT_SPEC,
    QUAD_MESH_DEFAULT_DEPTH, QUAD_MESH_DEFAULT_WIDTH, SPHERE_MESH_COMPONENT_SPEC,
    SPHERE_MESH_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_SEGMENTS_PRESET, SPHERE_MESH_SEGMENT_COUNTS,
    SPHERE_MESH_SEGMENT_PRESET_LABELS, STATIC_MESH_COMPONENT_SPEC, STATIC_MESH_FIELD_SPECS,
};
pub use catalog::{
    categories_with_component_specs, category_path_children, category_path_children_from,
    component_specs_in_category, component_specs_with_role, lookup_field_spec,
    CategoryPathChildren, ComponentKind, ALL_COMPONENT_SPECS, MAX_CATEGORY_PATH_SUBCATEGORIES,
};
pub use data::OBJECT_ROOT_COMPONENT_SPEC;
pub use interaction::GRABBABLE_COMPONENT_SPEC;
pub use node_fields::NODE_FIELD_SPECS;
pub use physics::{
    RigidBodyMotionType, BOX_COLLIDER_COMPONENT_SPEC, RIGID_BODY_COMPONENT_SPEC,
    RIGID_BODY_DEFAULT_GRAVITY_SCALE, RIGID_BODY_DEFAULT_LINEAR_DAMPING, RIGID_BODY_DEFAULT_MASS,
    RIGID_BODY_DEFAULT_MOTION_TYPE, RIGID_BODY_FIELD_SPECS, RIGID_BODY_GRAVITY_SCALE_MAX,
    RIGID_BODY_GRAVITY_SCALE_MIN, RIGID_BODY_LINEAR_DAMPING_MAX, RIGID_BODY_LINEAR_DAMPING_MIN,
    RIGID_BODY_MOTION_TYPE_LABELS, SPHERE_COLLIDER_COMPONENT_SPEC, SPHERE_COLLIDER_DEFAULT_RADIUS,
};
pub use rendering::MESH_RENDERER_COMPONENT_SPEC;
pub use roles::{
    ColliderAssetView, ComponentRole, MaterialAssetView, MeshAssetView, ResolvedRendererView,
    RigidBodyView,
};
pub use spec::{
    decode_component_ref_prop, decode_entity_ref_prop, encode_component_ref_prop,
    encode_entity_ref_prop, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};
pub use ui::{
    HORIZONTAL_LAYOUT_COMPONENT_SPEC, HORIZONTAL_LAYOUT_FIELD_SPECS, LAYOUT_ELEMENT_COMPONENT_SPEC,
    LAYOUT_ELEMENT_FIELD_SPECS, LAYOUT_ELEMENT_MAX_FLEX, LAYOUT_ELEMENT_MAX_SIZE_PX,
    LAYOUT_ELEMENT_UNSET, MASK_COMPONENT_SPEC, MASK_FIELD_SPECS, UI_BUTTON_COMPONENT_SPEC,
    UI_BUTTON_DEFAULT_HOVER_COLOR, UI_BUTTON_DEFAULT_PRESS_COLOR, UI_BUTTON_FIELD_SPECS,
    UI_CANVAS_COMPONENT_SPEC, UI_CANVAS_DEFAULT_BG_COLOR, UI_CANVAS_DEFAULT_HEIGHT_M,
    UI_CANVAS_DEFAULT_RES_X, UI_CANVAS_DEFAULT_RES_Y, UI_CANVAS_DEFAULT_WIDTH_M,
    UI_CANVAS_FIELD_SPECS, UI_IMAGE_COMPONENT_SPEC, UI_IMAGE_DEFAULT_BORDER_COLOR,
    UI_IMAGE_DEFAULT_BORDER_WIDTH, UI_IMAGE_DEFAULT_COLOR, UI_IMAGE_DEFAULT_CORNER_RADIUS,
    UI_IMAGE_FIELD_SPECS, UI_LAYOUT_DEFAULT_PADDING, UI_LAYOUT_DEFAULT_SPACING,
    UI_RECT_COMPONENT_SPEC, UI_RECT_DEFAULT_ANCHORS, UI_RECT_DEFAULT_OFFSETS, UI_RECT_FIELD_SPECS,
    UI_TEXT_COMPONENT_SPEC, UI_TEXT_DEFAULT_COLOR, UI_TEXT_DEFAULT_SIZE, UI_TEXT_FIELD_SPECS,
    VERTICAL_LAYOUT_COMPONENT_SPEC, VERTICAL_LAYOUT_FIELD_SPECS,
};
pub use world::{
    LIGHT_COMPONENT_SPEC, LIGHT_FIELD_SPECS, LOGIC_COMPONENT_SPEC, LOGIC_FIELD_SPECS,
    LOGIC_SCALAR_MAX, LOGIC_SCALAR_MIN, LOGIC_VALUE_B_MAX,
};
