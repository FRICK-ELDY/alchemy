//! Per-frame OpenXR controller pose update, GPU upload, and dual-eye render submission.
//!
//! Guarantees: draw order world → gizmo → controllers → SpatialLensGpu(dash/panels) → lasers
//! for each stereo eye, with single-upload preparation before the eye loop.
//! Non-guarantees: OpenXR swapchain acquire/release or session drop order (see [`super::loop_run`]).

use glam::Mat4;
use openxr as xr;

use super::super::core::{XrFrameCore, XrFrameDraw};
use super::super::input::{openxr_pose_to_isometry, LASER_RADIUS};
use super::super::math::{projection_from_fov_default, view_from_pose};
use super::super::render_model::RenderModelCache;
use super::super::wgpu_interop::{XrWgpuBridge, VIEW_COUNT};
use super::super::wgpu_overlays::{GpuController, XrOverlays};
use crate::dual_editor::{DualEditorRenderer, PoseSource};
use crate::gateway_scene::{GardenRenderOutcome, GatewaySceneRenderer};
use crate::scene::{SceneGpu, SharedState};
use crate::spatial_lens::{FrameViewPair, SpatialLensGpu};

const WORLD_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.12,
    b: 0.16,
    a: 1.0,
};

pub(super) fn update_controller_poses(
    xr_inst: &xr::Instance,
    stage: &xr::Space,
    predicted_display_time: xr::Time,
    render_models: &mut RenderModelCache,
    controller_gpu_len: usize,
    ctrl_roots: &mut Vec<(usize, Mat4)>,
) {
    ctrl_roots.clear();
    for (i, model) in render_models.models_mut().iter_mut().enumerate() {
        if i >= controller_gpu_len {
            break;
        }
        if let Err(err) = model.poll_state(xr_inst, predicted_display_time) {
            log::warn!("XR render model state: {err:#}");
        }
        let Ok(loc) = model.space.locate(stage, predicted_display_time) else {
            continue;
        };
        if !loc
            .location_flags
            .contains(xr::SpaceLocationFlags::POSITION_VALID)
            || !loc
                .location_flags
                .contains(xr::SpaceLocationFlags::ORIENTATION_VALID)
        {
            continue;
        }
        let (pos, ori) = openxr_pose_to_isometry(loc.pose);
        ctrl_roots.push((i, Mat4::from_rotation_translation(ori, pos)));
    }
    for &(gi, _) in ctrl_roots.iter() {
        if let Some(model) = render_models.models_mut().get_mut(gi) {
            let _ = model.compose_node_worlds();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_stereo_frame(
    bridge: &XrWgpuBridge,
    shared: &SharedState,
    mesh_epoch: &mut u64,
    scene: &mut SceneGpu,
    gateway_scene: &mut GatewaySceneRenderer,
    overlays: &mut XrOverlays,
    spatial_lens_gpu: &mut SpatialLensGpu,
    dual_editor: &mut DualEditorRenderer,
    frame_core: &mut XrFrameCore,
    draw: &XrFrameDraw,
    views: &[xr::View],
    eyes: &[wgpu::TextureView; VIEW_COUNT as usize],
    depths: [&wgpu::TextureView; VIEW_COUNT as usize],
    eye_width: u32,
    eye_height: u32,
    render_models: &RenderModelCache,
    controller_gpu: &[GpuController],
    ctrl_roots: &[(usize, Mat4)],
) {
    if let Some(next) = shared.pending_mesh_if_newer(mesh_epoch) {
        scene.apply_world_mesh_state(&next);
    }

    let scene_snap = shared.scene_store.load();
    let display_snap = shared.epoch.display_frame_snapshot();
    let frame_pair = FrameViewPair::new(display_snap.clone(), scene_snap.clone());

    {
        let mut encoder = bridge
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("xr-epoch-sync"),
            });
        scene.sync_frame_start(&mut encoder, &frame_pair);
        bridge.queue().submit(Some(encoder.finish()));
    }

    // s-1113: Always drain thumbnail GPU updates (including boundary clears while Dash is closed).
    let (thumb_clear, thumb_dirty) = frame_core.catalog_thumbnails.take_gpu_updates();
    if thumb_clear {
        spatial_lens_gpu.clear_thumbnail_atlas(bridge.queue());
    }
    if !thumb_dirty.is_empty() {
        let slices: Vec<(u32, u32, u32, u32, &[u8])> = thumb_dirty
            .iter()
            .map(|t| (t.x, t.y, t.w, t.h, t.rgba.as_slice()))
            .collect();
        spatial_lens_gpu.upload_thumbnail_dirty(bridge.queue(), &slices);
    }

    if draw.draw_ui_panels && !frame_core.ui_upload_headers.is_empty() {
        let dash_dirty = frame_core.dash_pack.tier2_dash.take_dirty();
        let boards_dirty = frame_core.dash_pack.tier2_boards.take_dirty();
        spatial_lens_gpu.upload_tier2_dirty(
            bridge.queue(),
            &dash_dirty,
            crate::spatial_lens::Tier2GpuSlot::Dash,
        );
        spatial_lens_gpu.upload_tier2_dirty(
            bridge.queue(),
            &boards_dirty,
            crate::spatial_lens::Tier2GpuSlot::Boards,
        );
        spatial_lens_gpu.upload(
            bridge.device(),
            bridge.queue(),
            &frame_core.ui_upload_headers,
            &frame_core.ui_upload_prims,
        );
    }

    let floor_model = draw.floor_model;
    let highlight = draw.highlight;
    {
        dual_editor.sync_and_upload_with_interaction(
            bridge.device(),
            bridge.queue(),
            &scene_snap,
            PoseSource::Shared {
                shared,
                display: display_snap.as_deref(),
            },
            Some(&frame_core.dual_editor),
        );
    }
    let has_gizmo = draw
        .gizmo_mesh
        .as_ref()
        .is_some_and(|m| overlays.prepare_gizmo(m));
    let prepared_lasers = overlays.prepare_lasers(&draw.laser_beams, LASER_RADIUS);

    let (release_garden, shutdown_garden) = frame_core.take_garden_gpu_ops();
    if shutdown_garden {
        gateway_scene.shutdown();
    } else if release_garden {
        gateway_scene.release_transient_resources();
    }
    let eye_aspect = (eye_width as f32) / (eye_height.max(1) as f32);
    let mut drew_garden_any = false;
    let scenery_commit = {
        let scenery_frame = frame_core.garden_scenery.tick_and_plan_frame(
            &mut frame_core.garden_handoff,
            draw.garden_quality_prefs,
            std::time::Instant::now(),
        );
        let commit_token = scenery_frame.commit_token;

        for eye in 0..VIEW_COUNT as usize {
            let view_stage = view_from_pose(views[eye].pose);
            let proj = projection_from_fov_default(views[eye].fov);
            let view_world = view_stage * floor_model;
            let view_proj_stage = proj * view_stage;

            let mut encoder =
                bridge
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("xr-wgpu-eye"),
                    });
            let drew_garden = matches!(
                gateway_scene.render_stereo_eye_if_visible(
                    bridge.queue(),
                    &mut encoder,
                    &eyes[eye],
                    depths[eye],
                    view_stage,
                    proj,
                    eye_aspect,
                    draw.garden_frame,
                    &scenery_frame,
                    eye == 0,
                ),
                GardenRenderOutcome::Drawn { .. }
            );
            drew_garden_any |= drew_garden;
            if !drew_garden {
                scene.set_render_target_size(eye_width, eye_height);
                scene.draw_world(
                    &mut encoder,
                    &eyes[eye],
                    depths[eye],
                    view_world,
                    proj,
                    wgpu::LoadOp::Clear(WORLD_CLEAR),
                    highlight,
                );
                dual_editor.draw(
                    &mut encoder,
                    bridge.queue(),
                    &eyes[eye],
                    depths[eye],
                    view_world,
                    proj,
                );
                if has_gizmo {
                    overlays.draw_gizmo(&mut encoder, &eyes[eye], depths[eye], proj * view_world);
                }
            }

            overlays.draw_controllers(
                &mut encoder,
                &eyes[eye],
                depths[eye],
                view_proj_stage,
                |draw_fn| {
                    for &(gi, root) in ctrl_roots {
                        let Some(gpu) = controller_gpu.get(gi) else {
                            continue;
                        };
                        let Some(model) = render_models.models().get(gi) else {
                            continue;
                        };
                        let (worlds, visible) = model.composed_node_worlds();
                        draw_fn(gpu, root, worlds, visible);
                    }
                },
            );
            if draw.draw_ui_panels && !frame_core.ui_upload_headers.is_empty() {
                spatial_lens_gpu.draw(
                    &mut encoder,
                    bridge.queue(),
                    &eyes[eye],
                    depths[eye],
                    view_stage,
                    proj,
                );
            }
            for prepared in prepared_lasers.iter().copied().flatten() {
                overlays.draw_prepared_laser(
                    &mut encoder,
                    &eyes[eye],
                    depths[eye],
                    view_proj_stage,
                    prepared,
                );
            }
            bridge.queue().submit(Some(encoder.finish()));
        }
        commit_token
    };
    if drew_garden_any {
        frame_core.garden_scenery.commit_gpu_applied(scenery_commit);
    }
}
