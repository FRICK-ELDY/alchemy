//! `SimArena` `SimFace` GPU interpolate compute shader path (s-1122).
//!
//! Guarantees: [`shaders::INTERP_WGSL`] matches [`crate::sync::epoch_view::GpuEpochRow`]
//! packed from [`alchemy_shared_sim::sim_arena::SimFace`] (including `STATE_TELEPORT_THIS_TICK`
//! snap and camera-relative `cell_rel_offset`); naga validates entry `cs_interpolate_entities`.

#![allow(dead_code, unused_imports)]

pub mod compute_interp;
pub mod shaders;

pub use compute_interp::{validate_interp_wgsl, INTERP_ENTRY_POINT};
pub use shaders::INTERP_WGSL;
