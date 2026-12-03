//! One frame of XR input in stage space (OpenXR-agnostic).
//!
//! Guarantees: `Copy` sample reused across frames (no per-frame allocation);
//! poses are stage-space glam; backends fill this before `XrFrameCore::step`.
//! Non-guarantees: OpenXR conformance; tracking quality.

use glam::{Quat, Vec2, Vec3};

/// Per-eye view pose + FOV (tangent half-angles: left, right, up, down).
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // Filled by OpenXR path; draw still uses locate_views (x0120).
pub struct XrEyeView {
    pub pose: (Vec3, Quat),
    pub fov: [f32; 4],
}

impl Default for XrEyeView {
    fn default() -> Self {
        Self {
            pose: (Vec3::ZERO, Quat::IDENTITY),
            fov: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

/// One frame of XR input in stage space. Reused buffer; no per-frame allocation.
#[derive(Clone, Copy, Debug)]
pub struct XrInputSample {
    pub head: (Vec3, Quat),
    pub eyes: [XrEyeView; 2],
    /// `[left, right]`; `None` = untracked.
    pub aim: [Option<(Vec3, Quat)>; 2],
    pub menu: bool,
    pub context: [bool; 2],
    pub select: bool,
    pub trigger: [f32; 2],
    pub grab: [f32; 2],
    pub stick: [Vec2; 2],
    /// Presentation gate: companion owns present when false.
    pub vr_active: bool,
    /// Compositor wants layers this frame.
    pub should_render: bool,
}

impl Default for XrInputSample {
    fn default() -> Self {
        Self {
            head: (Vec3::ZERO, Quat::IDENTITY),
            eyes: [XrEyeView::default(); 2],
            aim: [None, None],
            menu: false,
            context: [false, false],
            select: false,
            trigger: [0.0, 0.0],
            grab: [0.0, 0.0],
            stick: [Vec2::ZERO; 2],
            vr_active: true,
            should_render: true,
        }
    }
}
