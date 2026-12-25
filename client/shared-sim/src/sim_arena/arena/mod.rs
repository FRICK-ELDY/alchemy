//! Three SoA faces, end-of-tick role rotation, 2-frame dirty Carry-Over (x00db),
//! and SimPatch Drain onto Work (x00df).

mod durable;
mod face;
mod patches;
mod rotation;
mod state;

#[cfg(test)]
mod tests;

pub use face::{FaceRole, SimFace};
pub use state::SimArena;
