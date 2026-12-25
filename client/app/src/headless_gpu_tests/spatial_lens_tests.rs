//! Headless `wgpu` rendering regression tests for `SpatialLensGpu` and UIX primitives
//! (`OutlinedArc` annular sector SDF, `RoundedBox`, and `FlatRect`; s-1095).

#![forbid(unsafe_code)]

use glam::{Mat4, Vec3};

use crate::spatial_lens::gpu::SpatialLensGpu;
use crate::spatial_lens::prim::{
    outlined_arc_payload, pack_panel_kind, pack_rgba8, rounded_box_payload, GpuPanelHeader,
    GpuUiPrim, UiPrimKind,
};

use super::harness::{HeadlessGpu, DEFAULT_HEIGHT, DEFAULT_WIDTH, OFFSCREEN_FORMAT};

#[test]
fn spatial_lens_renders_outlined_arc_rounded_box_and_flat_rect() -> Result<(), String> {
    let gpu = HeadlessGpu::new()?;
    let mut lens_gpu = gpu
        .with_validation_scope("SpatialLensGpu::new", || {
            SpatialLensGpu::new(&gpu.device, &gpu.queue, OFFSCREEN_FORMAT)
        })?
        .map_err(|err| format!("SpatialLensGpu::new failed: {err:#}"))?;

    // Panel centered at origin in XY plane, 128x128 logical px mapped 1:1 to a 2m x 2m world board.
    let panel_w = 128.0f32;
    let panel_h = 128.0f32;
    let full_clip = [0.0, 0.0, panel_w, panel_h];

    // 1. FlatRect in bottom-left quadrant (panel-local Y-up, bright red).
    let flat_rect = GpuUiPrim {
        rect: [4.0, 4.0, 36.0, 28.0],
        clip_rect: full_clip,
        payload: [0; 4],
        panel_and_kind: pack_panel_kind(0, UiPrimKind::FlatRect, 0),
        color_rgba: pack_rgba8(235, 30, 30, 255),
        border_rgba: 0,
        binding_id: 1,
    };

    // 2. RoundedBox in top-right quadrant (panel-local Y-up, bright green with white border).
    let rounded_box = GpuUiPrim {
        rect: [84.0, 92.0, 38.0, 30.0],
        clip_rect: full_clip,
        payload: rounded_box_payload(6.0, 2.0, 0.0),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
        color_rgba: pack_rgba8(25, 225, 45, 255),
        border_rgba: pack_rgba8(255, 255, 255, 255),
        binding_id: 2,
    };

    // 3. OutlinedArc centered in the panel, upper semicircle (mid = +PI/2, half_sweep = PI/3),
    //    inner_ratio = 0.45, outer_ratio = 0.90 (bright cyan).
    let outlined_arc = GpuUiPrim {
        rect: [14.0, 14.0, 100.0, 100.0],
        clip_rect: full_clip,
        payload: outlined_arc_payload(
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::FRAC_PI_3,
            0.45,
            0.90,
            2.0,
        ),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::OutlinedArc, 0),
        color_rgba: pack_rgba8(20, 210, 240, 255),
        border_rgba: pack_rgba8(240, 250, 255, 255),
        binding_id: 3,
    };

    let prims = [flat_rect, rounded_box, outlined_arc];
    let header = GpuPanelHeader {
        world_matrix: Mat4::IDENTITY.to_cols_array_2d(),
        dimensions: [panel_w, panel_h, 2.0, 2.0],
        prim_start_index: 0,
        prim_count: prims.len() as u32,
        lod_level: 0,
        _pad: 0,
    };

    lens_gpu.upload(&gpu.device, &gpu.queue, &[header], &prims);

    let target = gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("headless-spatial-lens-encoder"),
        });

    // Clear color + depth before SpatialLensGpu's LoadOp::Load composite pass.
    {
        let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("headless-spatial-lens-clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
    }

    // Orthographic camera covering exactly [-1, +1] in X and Y so panel [0..128] maps 1:1 to pixels.
    let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 2.0), Vec3::ZERO, Vec3::Y);
    let proj = Mat4::orthographic_rh(-1.0, 1.0, -1.0, 1.0, 0.1, 10.0);
    lens_gpu.draw(
        &mut encoder,
        &gpu.queue,
        &target.color_view,
        &target.depth_view,
        view,
        proj,
    );

    let img = gpu.submit_and_readback_rgba8(encoder, &target)?;
    assert!(
        img.non_black_count() > 500,
        "expected visible SpatialLensGpu UI primitives, got {}",
        img.non_black_count()
    );

    // FlatRect at panel-local [4..40, 4..32] (bottom-left, Y-up) → image rows y=96..124: red dominant.
    let flat_rgb = img.mean_rgb_in_rect(10, 102, 32, 118);
    assert!(
        flat_rgb[0] > 150.0 && flat_rgb[0] > flat_rgb[1] + 80.0 && flat_rgb[0] > flat_rgb[2] + 80.0,
        "expected red FlatRect in bottom-left, got RGB={flat_rgb:?}"
    );

    // RoundedBox at panel-local [84..122, 92..122] (top-right, Y-up) → image rows y=6..36: green dominant.
    let box_rgb = img.mean_rgb_in_rect(92, 14, 114, 28);
    assert!(
        box_rgb[1] > 140.0 && box_rgb[1] > box_rgb[0] + 60.0 && box_rgb[1] > box_rgb[2] + 60.0,
        "expected green RoundedBox in top-right, got RGB={box_rgb:?}"
    );

    // OutlinedArc top-middle ring body (r ≈ 0.675 * 50px = 34px above center y=64 → y ≈ 30): cyan.
    let arc_body = img.mean_rgb_in_rect(58, 26, 70, 36);
    assert!(
        arc_body[1] > 120.0 && arc_body[2] > 140.0 && arc_body[2] > arc_body[0] + 60.0,
        "expected cyan OutlinedArc sector body, got RGB={arc_body:?}"
    );

    // OutlinedArc inner hole (center of panel x=64, y=64) must remain black background.
    let arc_hole = img.mean_rgb_in_rect(58, 58, 70, 70);
    assert!(
        arc_hole[0] < 10.0 && arc_hole[1] < 10.0 && arc_hole[2] < 10.0,
        "expected transparent inner hole in OutlinedArc, got RGB={arc_hole:?}"
    );

    // Opposite lower sector (below center, y ≈ 98) is outside the upper arc sweep → black.
    let arc_outside = img.mean_rgb_in_rect(58, 94, 70, 104);
    assert!(
        arc_outside[0] < 10.0 && arc_outside[1] < 10.0 && arc_outside[2] < 10.0,
        "expected black background outside OutlinedArc sweep, got RGB={arc_outside:?}"
    );

    Ok(())
}
