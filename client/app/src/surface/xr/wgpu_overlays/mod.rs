//! XR-only wgpu overlays: laser + controller render models + 3D Gizmo (x0051).
//!
//! Guarantees: draw order world→controllers→SpatialLensGpu(dash)→laser is enforced by
//! the session caller; no `openxr` types here.
//! Non-guarantees: Dash paint (→ SpatialLensGpu · x00f8 S3); PBR; multiview.

mod gizmo;
mod laser;
mod laser_geometry;
mod pipelines;
mod session_overlays;

#[cfg(test)]
mod tests;

pub use gizmo::GizmoOverlay;
pub use laser::LaserBeamOverlay;
#[allow(unused_imports)]
// Re-exported as part of `LaserBeamOverlay` / `XrOverlays` public signature.
pub use laser::PreparedLaser;
pub use laser_geometry::{LaserBeamDraw, LASER_BEAM_SLOTS};
pub use session_overlays::{GpuController, XrOverlays};
