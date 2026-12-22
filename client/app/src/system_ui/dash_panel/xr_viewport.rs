//! XR Dash physical-dimensions-based variable viewport (s-994).
//!
//! Guarantees:
//! - Derives XR Dash logical dimensions in dmm (`1 dp = 1 dmm`, i.e. apparent size in mm at 1 m)
//!   solely from the board's physical dimensions (`width_m`, `height_m`) and head distance
//!   (`distance_m`), independent of Desktop window size.
//! - Sanitizes non-finite or non-positive inputs back to the default XR board meters so
//!   division by zero or NaN never reaches layout, GPU headers, or ray hit-testing.
//! - Provides a single [`XrDashViewport::header`] constructor shared by GPU packing and ray
//!   hit-testing so draw and laser hit always reference the exact same board.
//!
//! Non-guarantees:
//! - Desktop window viewport or OS DPI scaling (see [`super::viewport`]).
//! - Context Radial or Virtual Keyboard independent coordinate systems.

use alchemy_ui_core::PanelSize;
use glam::{Quat, Vec3};

use crate::spatial_lens::GpuPanelHeader;

use super::screen_fit::{dash_board_world_matrix_at, QUAD_DISTANCE, QUAD_HEIGHT, QUAD_WIDTH};

/// Minimum allowed physical board edge (meters) to avoid degenerate projections.
pub const MIN_XR_BOARD_EDGE_M: f32 = 0.2;
/// Maximum allowed physical board edge (meters).
pub const MAX_XR_BOARD_EDGE_M: f32 = 6.0;
/// Minimum allowed head-to-board distance (meters).
pub const MIN_XR_BOARD_DISTANCE_M: f32 = 0.4;
/// Maximum allowed head-to-board distance (meters).
pub const MAX_XR_BOARD_DISTANCE_M: f32 = 6.0;

/// Single immutable XR Dash board snapshot shared by layout, GPU pack, and ray hit-testing.
///
/// Formula (`1 dp = 1 dmm` = apparent millimeters at 1 m):
/// `logical_w_dmm = (width_m / distance_m) * 1000.0`
/// `logical_h_dmm = (height_m / distance_m) * 1000.0`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XrDashViewport {
    pub width_m: f32,
    pub height_m: f32,
    pub distance_m: f32,
    pub logical_w_dmm: f32,
    pub logical_h_dmm: f32,
    pub panel_size: PanelSize,
}

impl Default for XrDashViewport {
    fn default() -> Self {
        Self::from_meters(QUAD_WIDTH, QUAD_HEIGHT, QUAD_DISTANCE)
    }
}

impl XrDashViewport {
    /// Build an XR Dash viewport from physical board dimensions (meters) and distance (meters).
    ///
    /// Non-finite or non-positive values fall back to the default XR board constants before
    /// clamping to safe physical bounds.
    pub fn from_meters(width_m: f32, height_m: f32, distance_m: f32) -> Self {
        let w = sanitize_meters(
            width_m,
            QUAD_WIDTH,
            MIN_XR_BOARD_EDGE_M,
            MAX_XR_BOARD_EDGE_M,
        );
        let h = sanitize_meters(
            height_m,
            QUAD_HEIGHT,
            MIN_XR_BOARD_EDGE_M,
            MAX_XR_BOARD_EDGE_M,
        );
        let d = sanitize_meters(
            distance_m,
            QUAD_DISTANCE,
            MIN_XR_BOARD_DISTANCE_M,
            MAX_XR_BOARD_DISTANCE_M,
        );
        let logical_w_dmm = ((w / d) * 1000.0).max(1.0);
        let logical_h_dmm = ((h / d) * 1000.0).max(1.0);
        Self {
            width_m: w,
            height_m: h,
            distance_m: d,
            logical_w_dmm,
            logical_h_dmm,
            panel_size: PanelSize::new(logical_w_dmm, logical_h_dmm),
        }
    }

    /// Build the head-locked [`GpuPanelHeader`] shared by GPU draw packing and ray hit-testing.
    #[inline]
    pub fn header(&self, head_pos: Vec3, head_orient: Quat) -> GpuPanelHeader {
        GpuPanelHeader {
            world_matrix: dash_board_world_matrix_at(head_pos, head_orient, self.distance_m)
                .to_cols_array_2d(),
            dimensions: [
                self.logical_w_dmm,
                self.logical_h_dmm,
                self.width_m,
                self.height_m,
            ],
            prim_start_index: 0,
            prim_count: 0,
            lod_level: 0,
            _pad: 0,
        }
    }
}

#[inline]
fn sanitize_meters(value: f32, fallback: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value.clamp(min, max)
    } else {
        fallback.clamp(min, max)
    }
}

#[cfg(test)]
mod tests {
    use alchemy_ui_core::Breakpoint;

    use super::*;

    #[test]
    fn default_xr_viewport_computes_dmm_from_physical_meters_and_distance() {
        let vp = XrDashViewport::default();
        assert!((vp.width_m - QUAD_WIDTH).abs() < 1e-6);
        assert!((vp.height_m - QUAD_HEIGHT).abs() < 1e-6);
        assert!((vp.distance_m - QUAD_DISTANCE).abs() < 1e-6);
        let expected_w = (QUAD_WIDTH / QUAD_DISTANCE) * 1000.0;
        let expected_h = (QUAD_HEIGHT / QUAD_DISTANCE) * 1000.0;
        assert!((vp.logical_w_dmm - expected_w).abs() < 1e-3);
        assert!((vp.logical_h_dmm - expected_h).abs() < 1e-3);
        assert_eq!(vp.panel_size.breakpoint(), Breakpoint::Md);
    }

    #[test]
    fn distance_and_size_drive_dmm_and_breakpoints() {
        let close = XrDashViewport::from_meters(1.2, 0.675, 1.0);
        assert!((close.logical_w_dmm - 1200.0).abs() < 1e-3);
        assert!((close.logical_h_dmm - 675.0).abs() < 1e-3);
        assert_eq!(close.panel_size.breakpoint(), Breakpoint::Lg);

        let far = XrDashViewport::from_meters(1.2, 0.675, 2.0);
        assert!((far.logical_w_dmm - 600.0).abs() < 1e-3);
        assert!((far.logical_h_dmm - 337.5).abs() < 1e-3);
        assert_eq!(far.panel_size.breakpoint(), Breakpoint::Base);
    }

    #[test]
    fn invalid_inputs_fall_back_safely() {
        let vp = XrDashViewport::from_meters(f32::NAN, -1.0, 0.0);
        assert_eq!(vp, XrDashViewport::default());
        let clamped = XrDashViewport::from_meters(100.0, 0.01, 0.05);
        assert!((clamped.width_m - MAX_XR_BOARD_EDGE_M).abs() < 1e-6);
        assert!((clamped.height_m - MIN_XR_BOARD_EDGE_M).abs() < 1e-6);
        assert!((clamped.distance_m - MIN_XR_BOARD_DISTANCE_M).abs() < 1e-6);
    }

    #[test]
    fn header_matches_viewport_dimensions() {
        let vp = XrDashViewport::from_meters(1.5, 0.9, 1.5);
        let h = vp.header(Vec3::new(0.0, 1.6, 0.0), Quat::IDENTITY);
        assert_eq!(
            h.dimensions,
            [vp.logical_w_dmm, vp.logical_h_dmm, vp.width_m, vp.height_m]
        );
    }
}
