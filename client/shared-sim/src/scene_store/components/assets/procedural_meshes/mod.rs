//! Procedural mesh component specifications (`Assets / Procedural Meshes`, s-769).
//!
//! Guarantees: wiring-only subcategory module for procedural mesh specs.
//! Non-guarantees: runtime vertex generation or mesh baking.

mod box_mesh;
mod cone_mesh;
mod quad_mesh;
mod sphere_mesh;

pub use box_mesh::BOX_MESH_COMPONENT_SPEC;
pub use cone_mesh::{
    cone_preset_index_for_sides, cone_sides_count_for_preset, CONE_MESH_COMPONENT_SPEC,
    CONE_MESH_DEFAULT_HEIGHT, CONE_MESH_DEFAULT_RADIUS, CONE_MESH_DEFAULT_SIDES_PRESET,
    CONE_MESH_SIDES_COUNTS, CONE_MESH_SIDES_PRESET_LABELS,
};
pub use quad_mesh::{QUAD_MESH_COMPONENT_SPEC, QUAD_MESH_DEFAULT_DEPTH, QUAD_MESH_DEFAULT_WIDTH};
pub use sphere_mesh::{
    sphere_preset_index_for_segments, sphere_segment_count_for_preset, SPHERE_MESH_COMPONENT_SPEC,
    SPHERE_MESH_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_SEGMENTS_PRESET, SPHERE_MESH_SEGMENT_COUNTS,
    SPHERE_MESH_SEGMENT_PRESET_LABELS,
};
