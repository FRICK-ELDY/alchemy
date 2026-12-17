//! Material asset component specifications (`Assets / Materials`, s-769).
//!
//! Guarantees: wiring-only subcategory module for material specs.
//! Non-guarantees: shader compilation or GPU material uniform packing.

mod pbs_metallic;

pub use pbs_metallic::{MATERIAL_COMPONENT_SPEC, MATERIAL_FIELD_SPECS};
