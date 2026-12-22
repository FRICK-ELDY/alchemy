//! Optional progressive garden scenery, particles, and quality switching (`gateway_scene/scenery/`, s-985).
//!
//! Guarantees:
//! - Adds optional scenery strictly in `SkyGradient -> DistantScenery -> Particles` order using
//!   async CPU preparation separated from chunked GPU application.
//! - Caps per-frame GPU upload bytes (`MAX_SCENERY_UPLOAD_BYTES_PER_FRAME`) and resident memory
//!   (`MAX_SCENERY_RESIDENT_BYTES`) with zero per-frame heap allocations.
//! - Degrades cleanly to minimal static garden on missing/corrupt assets, room entry during loading,
//!   `lightweight_display`, `reduced_motion`, or performance budget overrun.
//!
//! Non-guarantees:
//! - Real-time backdrop blur, external network asset fetching, or new dependencies.

#![forbid(unsafe_code)]

mod assets;
mod frame;
mod gpu;
mod metrics;
#[cfg(test)]
mod metrics_tests;
mod quality;
mod staging;
#[cfg(test)]
mod tests;
mod worker;

pub use frame::GardenSceneryFrame;
pub(crate) use gpu::GardenSceneryGpu;
pub use quality::GardenQualityPrefs;
pub use staging::GardenSceneryController;
