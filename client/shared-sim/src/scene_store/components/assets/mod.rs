//! Asset provider component specifications (`Assets/*`, s-769).
//!
//! Guarantees: wiring-only category module for material and procedural mesh specs.
//! Non-guarantees: asset I/O or GPU buffer allocation.

mod materials;
mod procedural_meshes;
mod static_meshes;

pub use materials::{MATERIAL_COMPONENT_SPEC, MATERIAL_FIELD_SPECS};
pub use procedural_meshes::{
    cone_preset_index_for_sides, cone_sides_count_for_preset, sphere_preset_index_for_segments,
    sphere_segment_count_for_preset, BOX_MESH_COMPONENT_SPEC, CONE_MESH_COMPONENT_SPEC,
    CONE_MESH_DEFAULT_HEIGHT, CONE_MESH_DEFAULT_RADIUS, CONE_MESH_DEFAULT_SIDES_PRESET,
    CONE_MESH_SIDES_COUNTS, CONE_MESH_SIDES_PRESET_LABELS, QUAD_MESH_COMPONENT_SPEC,
    QUAD_MESH_DEFAULT_DEPTH, QUAD_MESH_DEFAULT_WIDTH, SPHERE_MESH_COMPONENT_SPEC,
    SPHERE_MESH_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_SEGMENTS_PRESET, SPHERE_MESH_SEGMENT_COUNTS,
    SPHERE_MESH_SEGMENT_PRESET_LABELS,
};
pub use static_meshes::{STATIC_MESH_COMPONENT_SPEC, STATIC_MESH_FIELD_SPECS};
