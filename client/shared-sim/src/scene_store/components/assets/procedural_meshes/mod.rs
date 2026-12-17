//! Procedural mesh component specifications (`Assets / Procedural Meshes`, s-769).
//!
//! Guarantees: wiring-only subcategory module for procedural mesh specs.
//! Non-guarantees: runtime vertex generation or mesh baking.

mod box_mesh;

pub use box_mesh::BOX_MESH_COMPONENT_SPEC;
