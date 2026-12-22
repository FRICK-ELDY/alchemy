//! Pack Dash / Context paint into Spatial Lens GPU panels (x00f8 S3 / x00fa F3 / x00ff / x0100).
//!
//! Guarantees: [`super::paint`] → GpuUiPrim; XR head-locked / world board headers with
//! unscaled pose + meter dimensions; Desktop **screen-space** pack (`world_matrix = I`);
//! Desktop snaps **layout hit/draw edges** to the pixel grid (foundation F3).
//! Dash chrome / page and Context radial are [`super::paint::AdaptedLayout`] (x0100).
//! Clean Dash frames reuse the previous GPU pack when [`DashPackKey`] matches (issue #316).
//! Non-guarantees: PNG icons;
//! **MSDF glyph sub-pixel positions** (character-edge integerization is out of scope).
//! GPU transfer dirty/partial is in `SpatialLensGpu::upload` (x00f8 S4).

#![forbid(unsafe_code)]

mod layers;
mod pack;
mod screen_fit;
mod viewport;

pub use self::pack::{DashHudKey, DashPackKey, DashPanelPack};
#[allow(unused_imports)] // public re-export matching pre-split dash_panel surface
pub use self::screen_fit::{
    context_board_world_matrix, dash_board_world_matrix_at, desktop_dash_pointer_from_cursor,
    desktop_dash_screen_fit, desktop_dash_view_proj, DesktopDashScreenFit, DESKTOP_QUAD_DISTANCE,
    DESKTOP_QUAD_HEIGHT, DESKTOP_QUAD_WIDTH, QUAD_DISTANCE, QUAD_HEIGHT, QUAD_WIDTH,
};
#[allow(unused_imports)]
pub use self::viewport::{
    compute_initial_desktop_window_logical_size, sanitize_scale_factor, DesktopDashViewportMode,
    DesktopViewportController, DesktopViewportSnapshot, ViewportCommitResult,
    DEFAULT_DESKTOP_WINDOW_H_DP, DEFAULT_DESKTOP_WINDOW_W_DP, FALLBACK_DESKTOP_WINDOW_H_DP,
    FALLBACK_DESKTOP_WINDOW_W_DP, MIN_DESKTOP_WINDOW_H_DP, MIN_DESKTOP_WINDOW_W_DP,
};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod viewport_tests;
