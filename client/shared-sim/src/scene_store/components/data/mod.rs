//! Data / metadata marker component specifications (`Data`, s-769).
//!
//! Guarantees: wiring-only category module for data and boundary marker specs.
//! Non-guarantees: runtime hierarchy traversal (see `scene_store::projection`).

mod object_root;

pub use object_root::OBJECT_ROOT_COMPONENT_SPEC;
