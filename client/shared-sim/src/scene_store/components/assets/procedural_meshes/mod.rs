//! Procedural mesh component specifications (`Assets / Procedural Meshes`, s-769).
//!
//! Guarantees: wiring-only subcategory module for procedural mesh specs.
//! Non-guarantees: runtime vertex generation or mesh baking.

mod box_mesh;
mod quad_mesh;
mod sphere_mesh;

pub use box_mesh::BOX_MESH_COMPONENT_SPEC;
pub use quad_mesh::{QUAD_MESH_COMPONENT_SPEC, QUAD_MESH_DEFAULT_DEPTH, QUAD_MESH_DEFAULT_WIDTH};
pub use sphere_mesh::{
    sphere_preset_index_for_segments, sphere_segment_count_for_preset, SPHERE_MESH_COMPONENT_SPEC,
    SPHERE_MESH_DEFAULT_RADIUS, SPHERE_MESH_DEFAULT_SEGMENTS_PRESET, SPHERE_MESH_SEGMENT_COUNTS,
    SPHERE_MESH_SEGMENT_PRESET_LABELS,
};
