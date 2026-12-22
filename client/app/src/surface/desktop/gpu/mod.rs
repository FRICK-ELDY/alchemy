//! Desktop wgpu surface, depth buffer, and overlay pipelines (`DesktopGpu`).
//!
//! Guarantees: owns swapchain surface configuration, depth view, `SceneGpu`, `GatewaySceneRenderer`,
//! `SpatialLensGpu`, `LaserBeamOverlay`, and `GizmoOverlay` for one Desktop window.
//! Non-guarantees: winit event loop policy, input capture, or session/auth state.

mod overlay;
mod renderer;

pub(super) use renderer::DesktopGpu;
