//! Asset provider component specifications (`Assets/*`, s-769).
//!
//! Guarantees: wiring-only category module for material and procedural mesh specs.
//! Non-guarantees: asset I/O or GPU buffer allocation.

mod materials;
mod procedural_meshes;

pub use materials::{MATERIAL_COMPONENT_SPEC, MATERIAL_FIELD_SPECS};
pub use procedural_meshes::BOX_MESH_COMPONENT_SPEC;
