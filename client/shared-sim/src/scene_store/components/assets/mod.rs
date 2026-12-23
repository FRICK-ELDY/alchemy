//! Asset provider component specifications (`Assets/*`, s-769).
//!
//! Guarantees: wiring-only category module for material and procedural mesh specs.
//! Non-guarantees: asset I/O or GPU buffer allocation.

mod materials;
mod procedural_meshes;
mod shaders;
mod static_meshes;
mod textures;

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
pub use shaders::{
    ShaderMode, SHADER_ROOT_COMPONENT_SPEC, SHADER_ROOT_DEFAULT_MODE, SHADER_ROOT_FIELD_SPECS,
    SHADER_ROOT_MODE_LABELS, SHADER_ROOT_SCHEMA_VERSION_V1,
};
pub use static_meshes::{STATIC_MESH_COMPONENT_SPEC, STATIC_MESH_FIELD_SPECS};
pub use textures::{
    TextureColorSpace, TextureFilterMode, TextureWrapMode, TEXTURE_2D_COLOR_SPACE_LABELS,
    TEXTURE_2D_COMPONENT_SPEC, TEXTURE_2D_DEFAULT_COLOR_SPACE, TEXTURE_2D_DEFAULT_FILTER_MODE,
    TEXTURE_2D_DEFAULT_WRAP_MODE, TEXTURE_2D_FIELD_SPECS, TEXTURE_2D_FILTER_MODE_LABELS,
    TEXTURE_2D_WRAP_MODE_LABELS,
};
