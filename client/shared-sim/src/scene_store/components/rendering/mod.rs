//! Rendering component specifications (`Rendering`, s-769).
//!
//! Guarantees: wiring-only category module for rendering component specs.
//! Non-guarantees: GPU draw pass execution or wgpu pipeline state.

mod mesh_renderer;

pub use mesh_renderer::MESH_RENDERER_COMPONENT_SPEC;
