//! Static asset mesh component specifications (`Assets / Static Meshes`, s-814).
//!
//! Guarantees: wiring-only category module for static mesh provider specs.
//! Non-guarantees: asset HTTP I/O, GLB decoding, or GPU buffer allocation.

mod static_mesh;

pub use static_mesh::{STATIC_MESH_COMPONENT_SPEC, STATIC_MESH_FIELD_SPECS};
