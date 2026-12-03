//! XR presentation backend contract (OpenXR vs emulator).
//!
//! Guarantees: documents the lifecycle / sample / submit seam for x0121+;
//! P0 ships the trait skeleton only — OpenXR stays in `wgpu_session`.
//! Non-guarantees: emulator implementation (→ x0121); conformance.

use super::sample::XrInputSample;

/// Backend-owned eye color/depth targets for one frame (GPU stays outside Core).
#[allow(dead_code)] // Wired by x0121 when GPU targets enter Core::step.
pub struct EyeTargets<'a> {
    pub color: [&'a wgpu::TextureView; 2],
    pub depth: [&'a wgpu::TextureView; 2],
}

/// Lifecycle + I/O for an XR session backend.
///
/// P0: unused by `wgpu_session` (OpenXR path still inlined). x0121 implements
/// `EmuBackend` and eventually wraps OpenXR behind this trait.
#[allow(dead_code)] // Skeleton for x0121; keep API visible without forcing wiring.
pub trait XrBackend {
    /// Wait for the next frame; fill `sample` (poses + buttons). Return false to stop.
    fn begin_frame(&mut self, sample: &mut XrInputSample) -> bool;

    /// Eye render targets when `sample.should_render && sample.vr_active`.
    fn eye_targets(&mut self) -> Option<EyeTargets<'_>>;

    /// Submit layers / mark frame complete after Core step (+ optional GPU draws).
    fn end_frame(&mut self, rendered: bool);

    /// Request session exit (Desktop Exit / ctrl-c).
    fn request_exit(&mut self);
}
