//! Rendering component specifications (`Rendering`, s-769).
//!
//! Guarantees: wiring-only category module for rendering component specs.
//! Non-guarantees: GPU draw pass execution or wgpu pipeline state.

mod mesh_renderer;
mod planar_mirror;

pub use mesh_renderer::MESH_RENDERER_COMPONENT_SPEC;
pub use planar_mirror::{
    PlanarMirrorLayerMode, PlanarMirrorView, PLANAR_MIRROR_COMPONENT_SPEC,
    PLANAR_MIRROR_DEFAULT_LAYER_MODE, PLANAR_MIRROR_DEFAULT_MAX_DISTANCE,
    PLANAR_MIRROR_DEFAULT_RESOLUTION_SCALE, PLANAR_MIRROR_FIELD_SPECS,
    PLANAR_MIRROR_LAYER_MODE_LABELS, PLANAR_MIRROR_MAX_MAX_DISTANCE,
    PLANAR_MIRROR_MAX_RESOLUTION_SCALE, PLANAR_MIRROR_MIN_MAX_DISTANCE,
    PLANAR_MIRROR_MIN_RESOLUTION_SCALE,
};
