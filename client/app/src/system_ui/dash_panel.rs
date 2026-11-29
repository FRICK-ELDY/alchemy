//! Pack Dash / Context `LayoutTree` into Spatial Lens GPU panels (x00f8 S3).
//!
//! Guarantees: paint_adapter → GpuUiPrim; head-locked / world board headers with
//! unscaled pose + meter dimensions (matches instanced vs_panel_plate).
//! Non-guarantees: dirty gating (→ S4); PNG icons; Desktop pixel snap (→ F3).

#![forbid(unsafe_code)]

use glam::{Mat4, Quat, Vec3};

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};

use super::layout::LayoutTree;

/// Head-locked dash board size / distance (meters). Shared with XR ray hit (`surface/xr/input`).
pub const QUAD_WIDTH: f32 = 1.2;
pub const QUAD_HEIGHT: f32 = 0.675; // 16:9
pub const QUAD_DISTANCE: f32 = 1.4;
use super::paint_adapter::{adapt_layout_tree, pack_paint_to_gpu, AdaptedLayout, GpuPrimSpan};

/// Scratch reused across frames (avoid per-frame alloc churn before S4 pools).
#[derive(Default)]
pub struct DashPanelPack {
    pub adapted: AdaptedLayout,
    pub prims: Vec<GpuUiPrim>,
    pub spans: Vec<GpuPrimSpan>,
    pub header: Option<GpuPanelHeader>,
}

impl DashPanelPack {
    pub fn clear(&mut self) {
        self.adapted.clear();
        self.prims.clear();
        self.spans.clear();
        self.header = None;
    }

    /// Pack `tree` for a head-locked dash board (Desktop + XR).
    #[allow(clippy::too_many_arguments)]
    pub fn pack_dash(
        &mut self,
        tree: &LayoutTree,
        canvas_w: f32,
        canvas_h: f32,
        head_pos: Vec3,
        head_orient: Quat,
        panel_index: u16,
        prim_start: u32,
    ) {
        self.pack_with_pose(
            tree,
            canvas_w,
            canvas_h,
            QUAD_WIDTH,
            QUAD_HEIGHT,
            dash_board_world_matrix(head_pos, head_orient),
            panel_index,
            prim_start,
        );
    }

    /// Pack `tree` for an arbitrary world board (Context radial).
    #[allow(clippy::too_many_arguments)]
    pub fn pack_board(
        &mut self,
        tree: &LayoutTree,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
        world_matrix: Mat4,
        panel_index: u16,
        prim_start: u32,
    ) {
        self.pack_with_pose(
            tree,
            canvas_w,
            canvas_h,
            width_m,
            height_m,
            world_matrix,
            panel_index,
            prim_start,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn pack_with_pose(
        &mut self,
        tree: &LayoutTree,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
        world_matrix: Mat4,
        panel_index: u16,
        prim_start: u32,
    ) {
        self.clear();
        adapt_layout_tree(tree, &mut self.adapted);
        pack_paint_to_gpu(
            &self.adapted,
            canvas_w,
            canvas_h,
            panel_index,
            &mut self.prims,
            &mut self.spans,
        );
        let count = self.prims.len() as u32;
        self.header = Some(GpuPanelHeader {
            world_matrix: world_matrix.to_cols_array_2d(),
            dimensions: [canvas_w, canvas_h, width_m, height_m],
            // GpuUiPrim has no buffer offset — header.prim_start_index places the span.
            prim_start_index: prim_start,
            prim_count: count,
            lod_level: 0,
            _pad: 0,
        });
    }
}

/// Unscaled board pose (center + orientation). Scale lives in `GpuPanelHeader.dimensions`.
#[inline]
pub fn dash_board_world_matrix(head_pos: Vec3, head_orient: Quat) -> Mat4 {
    let forward = head_orient * Vec3::NEG_Z;
    let center = head_pos + forward * QUAD_DISTANCE;
    Mat4::from_rotation_translation(head_orient, center)
}

/// Context radial board pose (unscaled; meters in header.dimensions).
#[inline]
pub fn context_board_world_matrix(center: Vec3, face_orient: Quat) -> Mat4 {
    Mat4::from_rotation_translation(face_orient, center)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_ui::layout::{Color, Rect};

    #[test]
    fn pack_dash_emits_header_and_prims() {
        let mut tree = LayoutTree::default();
        tree.push_rect(
            Rect::new(0.0, 0.0, 100.0, 50.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
        );
        let mut pack = DashPanelPack::default();
        pack.pack_dash(&tree, 960.0, 540.0, Vec3::ZERO, Quat::IDENTITY, 0, 0);
        let h = pack.header.expect("header");
        assert_eq!(h.prim_count, 1);
        assert_eq!(h.dimensions[2], QUAD_WIDTH);
        assert_eq!(h.dimensions[3], QUAD_HEIGHT);
        assert_eq!(pack.prims.len(), 1);
    }
}
