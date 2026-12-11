//! OpenXR session via wgpu: SceneGpu dual-eye + overlays（x0051/x0052 既定経路）.
//!
//! Guarantees: acquire → SceneGpu×2 + overlays → release → project;
//! drop 順: `render_models.clear` → aim/view/stage Spaces → overlays →
//! **spatial_lens_gpu** → scene/depth → swapchain/textures → frame_stream/wait →
//! session → bridge（wgpu 利用者が bridge/VkDevice より先; EXT/Space は session より先）;
//! `frame_stream.begin` 後は成功／失敗／panic とも `end` 必須;
//! frame logic via [`super::core::XrFrameCore`] (x0120); OpenXR I/O stays here;
//! x0053: `!vr_active` → wait/begin/end_empty（session 維持・Intent 全ゼロ化して移譲）;
//! Zenoh は受け取らない（Desktop 正本。leave / host shutdown は PresentationGate 経由）.
//! Non-guarantees: multiview; Bevy; CompositionLayerQuad; VD presence.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{bail, ensure, Context, Result};
use glam::Mat4;
use openxr as xr;

use super::super::hotswitch::{HotswitchConfig, HotswitchController};
use super::core::XrFrameCore;
use super::input::{openxr_pose_to_isometry, LASER_RADIUS};
use super::math::{projection_from_fov_default, view_from_pose};
use super::render_model::{enable_if_available, RenderModelCache};
use super::sample::{XrEyeView, XrInputSample};
use super::wgpu_interop::{self, FrameEndGuard, SwapchainReleaseGuard, XrWgpuBridge, VIEW_COUNT};
use super::wgpu_overlays::{GpuController, XrOverlays};
use crate::mesh::CpuMesh;
use crate::scene::{create_depth_view, SceneGpu, SharedState};
use crate::spatial_lens::SpatialLensGpu;

const VIEW_TYPE: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;
const WORLD_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.12,
    b: 0.16,
    a: 1.0,
};

pub fn run_session(mesh: CpuMesh, shared: Arc<SharedState>) -> Result<()> {
    let running = Arc::new(AtomicBool::new(true));
    let _ = ctrlc_set(Arc::clone(&running));

    // Safety: process-global OpenXR loader (SteamVR discovery in loader.rs).
    let entry = unsafe { super::loader::load_entry() }.context("OpenXR Entry::load")?;
    let available = entry.enumerate_extensions()?;
    if !available.khr_vulkan_enable2 {
        bail!("XR_KHR_vulkan_enable2 required (SteamVR OpenXR)");
    }
    let mut enabled = xr::ExtensionSet::default();
    enabled.khr_vulkan_enable2 = true;
    let presence_ext = available.ext_user_presence;
    if presence_ext {
        enabled.ext_user_presence = true;
        log::info!("OpenXR: enabling XR_EXT_user_presence (x0053 hotswitch)");
    } else {
        log::info!("OpenXR: XR_EXT_user_presence unavailable — F8 / Settings only");
    }
    let rm_support = enable_if_available(&available, &mut enabled);
    let mut hotswitch = HotswitchController::new(presence_ext, HotswitchConfig::default());
    let xr_instance = entry.create_instance(
        &xr::ApplicationInfo {
            application_name: "Alchemy",
            application_version: 1,
            engine_name: "alchemy",
            engine_version: 1,
            api_version: xr::Version::new(1, 0, 0),
        },
        &enabled,
        &[],
        &(),
    )?;
    let props = xr_instance.properties()?;
    log::info!(
        "OpenXR runtime (wgpu session): {} {}",
        props.runtime_name,
        props.runtime_version
    );

    let system = xr_instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY)?;
    let blend_modes = xr_instance.enumerate_environment_blend_modes(system, VIEW_TYPE)?;
    let environment_blend_mode = *blend_modes
        .first()
        .context("enumerate_environment_blend_modes returned empty")?;
    let reqs = xr_instance.graphics_requirements::<xr::Vulkan>(system)?;
    let vk_target_xr = xr::Version::new(1, 1, 0);
    if vk_target_xr < reqs.min_api_version_supported
        || vk_target_xr.major() > reqs.max_api_version_supported.major()
    {
        bail!(
            "Vulkan version mismatch for OpenXR (min {})",
            reqs.min_api_version_supported
        );
    }

    // Declared first → dropped last.
    // Safety: see XrWgpuBridge::create — Drop destroys ash after wgpu.
    let bridge = unsafe { XrWgpuBridge::create(&xr_instance, system) }?;
    // Safety: SessionCreateInfo handles match the live Vulkan objects in `bridge`.
    let (session, mut frame_wait, mut frame_stream) =
        unsafe { xr_instance.create_session::<xr::Vulkan>(system, &bridge.session_create_info())? };

    let action_set = xr_instance.create_action_set("alchemy_input", "Alchemy input", 0)?;
    let hands = [
        xr_instance.string_to_path("/user/hand/left")?,
        xr_instance.string_to_path("/user/hand/right")?,
    ];
    let menu_action = action_set.create_action::<bool>("menu", "Dash toggle", &[])?;
    let context_action =
        action_set.create_action::<bool>("context", "Context radial toggle", &hands)?;
    let select_action = action_set.create_action::<bool>("select", "Select / click", &[])?;
    // Analog trigger (Oculus Primary / Save click); Index also bound.
    let trigger_action = action_set.create_action::<f32>("trigger", "Primary trigger", &hands)?;
    let grab_action = action_set.create_action::<f32>("grab", "Grab / squeeze", &hands)?;
    let aim_action = action_set.create_action::<xr::Posef>("aim", "Aim pose", &hands)?;
    let thumbstick_action =
        action_set.create_action::<xr::Vector2f>("thumbstick", "Locomotion stick", &hands)?;

    suggest_bindings(
        &xr_instance,
        &menu_action,
        &context_action,
        &select_action,
        &trigger_action,
        &grab_action,
        &aim_action,
        &thumbstick_action,
    )?;
    session.attach_action_sets(&[&action_set])?;

    let aim_left = aim_action.create_space(&session, hands[0], xr::Posef::IDENTITY)?;
    let aim_right = aim_action.create_space(&session, hands[1], xr::Posef::IDENTITY)?;
    let stage =
        session.create_reference_space(xr::ReferenceSpaceType::LOCAL, xr::Posef::IDENTITY)?;
    let view_ref =
        session.create_reference_space(xr::ReferenceSpaceType::VIEW, xr::Posef::IDENTITY)?;

    let mut render_models = RenderModelCache::new(rm_support);

    let cfg = xr_instance.enumerate_view_configuration_views(system, VIEW_TYPE)?;
    ensure!(
        cfg.len() == VIEW_COUNT as usize,
        "expected {VIEW_COUNT} stereo views, got {}",
        cfg.len()
    );
    let width = cfg[0].recommended_image_rect_width;
    let height = cfg[0].recommended_image_rect_height;

    let formats = session.enumerate_swapchain_formats()?;
    let (vk_format, wgpu_format) = wgpu_interop::pick_swapchain_format(&formats)?;

    let mut swapchain = session.create_swapchain(&xr::SwapchainCreateInfo {
        create_flags: xr::SwapchainCreateFlags::EMPTY,
        usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED,
        format: vk_format,
        sample_count: 1,
        width,
        height,
        face_count: 1,
        array_size: VIEW_COUNT,
        mip_count: 1,
    })?;

    let raw_images = swapchain.enumerate_images()?;
    // Safety: images from this swapchain; textures/views dropped before swapchain.
    let textures =
        unsafe { bridge.wrap_swapchain_images(&raw_images, width, height, wgpu_format) }?;
    let eye_views = XrWgpuBridge::make_eye_views(&textures, wgpu_format);

    let depth_left = create_depth_view(bridge.device(), width, height);
    let depth_right = create_depth_view(bridge.device(), width, height);
    let depths = [&depth_left, &depth_right];

    let mut scene = SceneGpu::from_device(
        bridge.device().clone(),
        bridge.queue().clone(),
        wgpu_format,
        &mesh,
        Arc::clone(&shared),
    )?;
    // Start at 0 so a delayed XR session remounts any pending mesh Desktop already queued
    // (boot empty shell or Join remount), matching Desktop's mesh_epoch: 0 init (x007d).
    let mut mesh_epoch = 0u64;
    let mut overlays = XrOverlays::new(bridge.device(), bridge.queue(), wgpu_format)?;
    let mut spatial_lens_gpu = SpatialLensGpu::new(bridge.device(), bridge.queue(), wgpu_format)?;

    let mut frame_core = XrFrameCore::new(&shared);

    let mut controller_gpu: Vec<GpuController> = Vec::new();
    let mut controller_gpu_gen: u64 = 0;
    // Reused each frame: (gpu index, stage root). Worlds/visible stay in ControllerModel scratch.
    let mut ctrl_roots: Vec<(usize, Mat4)> = Vec::new();

    log::info!(
        "XR wgpu session — SceneGpu dual-eye + overlays ({width}x{height}×{VIEW_COUNT}); Menu/Select/Grab (x0120 FrameCore)"
    );

    let mut event_storage = xr::EventDataBuffer::new();
    let mut session_running = false;
    let mut sample = XrInputSample::default();
    'main_loop: loop {
        if shared.presentation.exit_requested() || frame_core.exit_requested {
            frame_core.exit_requested = true;
        }
        if !running.load(Ordering::Relaxed) || frame_core.exit_requested {
            shared.presentation.request_exit();
            match session.request_exit() {
                Ok(()) => {}
                Err(xr::sys::Result::ERROR_SESSION_NOT_RUNNING) => break,
                Err(e) => log::warn!("request_exit: {e}"),
            }
        }

        while let Some(event) = xr_instance.poll_event(&mut event_storage)? {
            use xr::Event::*;
            match event {
                SessionStateChanged(e) => match e.state() {
                    xr::SessionState::READY => {
                        session.begin(VIEW_TYPE)?;
                        session_running = true;
                        shared.presentation.mark_xr_started();
                        log::info!("OpenXR session READY (wgpu)");
                    }
                    xr::SessionState::FOCUSED => {
                        render_models.mark_dirty();
                    }
                    xr::SessionState::STOPPING => {
                        session.end()?;
                        session_running = false;
                    }
                    xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => {
                        break 'main_loop;
                    }
                    _ => {}
                },
                UserPresenceChangedEXT(e) => {
                    let present = e.is_user_present();
                    log::debug!("XR user presence → {present}");
                    hotswitch.on_presence(present, std::time::Instant::now());
                }
                InteractionRenderModelsChangedEXT => {
                    log::info!("XR InteractionRenderModelsChanged");
                    render_models.mark_dirty();
                }
                InstanceLossPending(_) => break 'main_loop,
                _ => {}
            }
        }

        hotswitch.tick(&shared.presentation, std::time::Instant::now());
        frame_core.pre_frame(&shared);

        if !session_running {
            frame_core.push_dash_logic(&shared);
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }

        // Yield Intent / Grab **before** wait (same timing as pre-x0120).
        let vr_active = shared.presentation.vr_active();
        frame_core.apply_vr_active_edge(&shared, vr_active);

        let xr_frame_state = frame_wait.wait()?;
        frame_stream.begin()?;
        let frame_end = FrameEndGuard::new(
            &mut frame_stream,
            xr_frame_state.predicted_display_time,
            environment_blend_mode,
        );

        let dt = {
            let ns = xr_frame_state.predicted_display_period.as_nanos();
            ((ns as f64) / 1_000_000_000.0).clamp(0.001, 0.1) as f32
        };

        let should_render = xr_frame_state.should_render;
        if !vr_active || !should_render {
            frame_core.on_empty_compositor_frame(&shared, should_render);
            frame_end.end_empty()?;
            continue;
        }

        session.sync_actions(&[(&action_set).into()])?;
        if let Err(err) = render_models.refresh_if_dirty(&session) {
            log::warn!("XR render model refresh: {err:#}");
        }
        if controller_gpu_gen != render_models.generation {
            controller_gpu.clear();
            for m in render_models.models() {
                match overlays.upload_controller(&m.mesh) {
                    Ok(g) => controller_gpu.push(g),
                    Err(err) => log::warn!("controller GPU upload: {err:#}"),
                }
            }
            controller_gpu_gen = render_models.generation;
        }

        sample.vr_active = true;
        sample.should_render = true;
        let left_stick = thumbstick_action.state(&session, hands[0])?.current_state;
        let right_stick = thumbstick_action.state(&session, hands[1])?.current_state;
        sample.stick[0] = glam::Vec2::new(left_stick.x, left_stick.y);
        sample.stick[1] = glam::Vec2::new(right_stick.x, right_stick.y);

        let head_located = view_ref.locate(&stage, xr_frame_state.predicted_display_time)?;
        sample.head = openxr_pose_to_isometry(head_located.pose);
        sample.aim[0] = locate_aim(&aim_left, &stage, xr_frame_state.predicted_display_time);
        sample.aim[1] = locate_aim(&aim_right, &stage, xr_frame_state.predicted_display_time);
        sample.menu = menu_action.state(&session, xr::Path::NULL)?.current_state;
        sample.context[0] = context_action.state(&session, hands[0])?.current_state;
        sample.context[1] = context_action.state(&session, hands[1])?.current_state;
        sample.select = select_action.state(&session, xr::Path::NULL)?.current_state;
        sample.trigger[0] = trigger_action.state(&session, hands[0])?.current_state;
        sample.trigger[1] = trigger_action.state(&session, hands[1])?.current_state;
        sample.grab[0] = grab_action.state(&session, hands[0])?.current_state;
        sample.grab[1] = grab_action.state(&session, hands[1])?.current_state;

        let (_, views) =
            session.locate_views(VIEW_TYPE, xr_frame_state.predicted_display_time, &stage)?;
        ensure!(
            views.len() >= VIEW_COUNT as usize,
            "locate_views returned {} views, need {VIEW_COUNT}",
            views.len()
        );
        for (i, v) in views.iter().take(2).enumerate() {
            let (pos, ori) = openxr_pose_to_isometry(v.pose);
            sample.eyes[i] = XrEyeView {
                pose: (pos, ori),
                fov: [
                    v.fov.angle_left,
                    v.fov.angle_right,
                    v.fov.angle_up,
                    v.fov.angle_down,
                ],
            };
        }

        let draw = frame_core.step(&sample, dt, &shared, None);

        let image_index = swapchain.acquire_image()? as usize;
        let mut release = SwapchainReleaseGuard::arm(&mut swapchain);
        release.wait_image(xr::Duration::INFINITE)?;

        let eyes = eye_views.get(image_index).with_context(|| {
            format!(
                "swapchain image index {image_index} out of range ({})",
                eye_views.len()
            )
        })?;

        let xr_inst = session.instance();
        ctrl_roots.clear();
        for (i, model) in render_models.models_mut().iter_mut().enumerate() {
            if i >= controller_gpu.len() {
                break;
            }
            if let Err(err) = model.poll_state(xr_inst, xr_frame_state.predicted_display_time) {
                log::warn!("XR render model state: {err:#}");
            }
            let Ok(loc) = model
                .space
                .locate(&stage, xr_frame_state.predicted_display_time)
            else {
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
        for &(gi, _) in &ctrl_roots {
            if let Some(model) = render_models.models_mut().get_mut(gi) {
                let _ = model.compose_node_worlds();
            }
        }

        if let Some(next) = shared.pending_mesh_if_newer(&mut mesh_epoch) {
            scene.apply_world_mesh_state(&next);
        }

        {
            let mut encoder =
                bridge
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("xr-epoch-sync"),
                    });
            scene.sync_epoch_gpu(&mut encoder);
            bridge.queue().submit(Some(encoder.finish()));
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
        let prepared_laser = draw
            .laser_beam
            .and_then(|beam| overlays.prepare_laser(beam, LASER_RADIUS));
        let has_gizmo = draw
            .gizmo_mesh
            .as_ref()
            .is_some_and(|m| overlays.prepare_gizmo(m));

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
            scene.draw_world(
                &mut encoder,
                &eyes[eye],
                depths[eye],
                view_world,
                proj,
                wgpu::LoadOp::Clear(WORLD_CLEAR),
                highlight,
            );
            if has_gizmo {
                overlays.draw_gizmo(&mut encoder, &eyes[eye], depths[eye], proj * view_world);
            }

            overlays.draw_controllers(
                &mut encoder,
                &eyes[eye],
                depths[eye],
                view_proj_stage,
                |draw_fn| {
                    for &(gi, root) in &ctrl_roots {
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
            if let Some(prepared) = prepared_laser {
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

        let _ = bridge.device().poll(wgpu::Maintain::Wait);
        release.release()?;

        let rect = xr::Rect2Di {
            offset: xr::Offset2Di { x: 0, y: 0 },
            extent: xr::Extent2Di {
                width: width as i32,
                height: height as i32,
            },
        };
        let proj_views = [
            xr::CompositionLayerProjectionView::new()
                .pose(views[0].pose)
                .fov(views[0].fov)
                .sub_image(
                    xr::SwapchainSubImage::new()
                        .swapchain(&swapchain)
                        .image_array_index(0)
                        .image_rect(rect),
                ),
            xr::CompositionLayerProjectionView::new()
                .pose(views[1].pose)
                .fov(views[1].fov)
                .sub_image(
                    xr::SwapchainSubImage::new()
                        .swapchain(&swapchain)
                        .image_array_index(1)
                        .image_rect(rect),
                ),
        ];
        let proj = xr::CompositionLayerProjection::new()
            .space(&stage)
            .views(&proj_views);
        frame_end.end_projection(&proj)?;
    }

    // OpenXR lifetime: all wgpu users before `bridge` (VkDevice). Dropping
    // `bridge` while `spatial_lens_gpu` still held Device Arcs caused
    // STATUS_ACCESS_VIOLATION on Windows after Desktop companion exit.
    controller_gpu.clear();
    render_models.clear(&xr_instance);
    drop(aim_left);
    drop(aim_right);
    drop(view_ref);
    drop(stage);
    drop(overlays);
    drop(spatial_lens_gpu);
    drop(scene);
    drop(depth_right);
    drop(depth_left);
    drop(eye_views);
    drop(textures);
    drop(swapchain);
    drop(frame_stream);
    drop(frame_wait);
    drop(session);
    drop(bridge);
    let _ = entry;
    crate::laser_prefs::flush_blocking();
    Ok(())
}

fn locate_aim(
    aim: &xr::Space,
    stage: &xr::Space,
    time: xr::Time,
) -> Option<(glam::Vec3, glam::Quat)> {
    let Ok(l) = aim.locate(stage, time) else {
        return None;
    };
    if l.location_flags
        .contains(xr::SpaceLocationFlags::POSITION_VALID)
        && l.location_flags
            .contains(xr::SpaceLocationFlags::ORIENTATION_VALID)
    {
        Some(openxr_pose_to_isometry(l.pose))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)] // OpenXR profile bindings need each Action handle.
fn suggest_bindings(
    xr_instance: &xr::Instance,
    menu_action: &xr::Action<bool>,
    context_action: &xr::Action<bool>,
    select_action: &xr::Action<bool>,
    trigger_action: &xr::Action<f32>,
    grab_action: &xr::Action<f32>,
    aim_action: &xr::Action<xr::Posef>,
    thumbstick_action: &xr::Action<xr::Vector2f>,
) -> Result<()> {
    // simple_controller: Context and Grip Grab non-guaranteed (no second face button or /input/squeeze; #560).
    xr_instance.suggest_interaction_profile_bindings(
        xr_instance.string_to_path("/interaction_profiles/khr/simple_controller")?,
        &[
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/left/input/menu/click")?,
            ),
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/right/input/menu/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/left/input/select/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/right/input/select/click")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/left/input/aim/pose")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/right/input/aim/pose")?,
            ),
        ],
    )?;
    // Resonite-aligned: A = Dash, B/Y = Context, trigger = Primary (x00ce).
    let _ = xr_instance.suggest_interaction_profile_bindings(
        xr_instance.string_to_path("/interaction_profiles/oculus/touch_controller")?,
        &[
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/left/input/menu/click")?,
            ),
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/right/input/a/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/right/input/b/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/left/input/y/click")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/left/input/trigger/value")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/right/input/trigger/value")?,
            ),
            // Oculus Touch: physical analog grip button (0.0 at rest, 1.0 pressed).
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/left/input/squeeze/value")?,
            ),
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/right/input/squeeze/value")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/left/input/aim/pose")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/right/input/aim/pose")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/left/input/thumbstick")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/right/input/thumbstick")?,
            ),
        ],
    );
    let _ = xr_instance.suggest_interaction_profile_bindings(
        xr_instance.string_to_path("/interaction_profiles/valve/index_controller")?,
        &[
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/left/input/a/click")?,
            ),
            xr::Binding::new(
                menu_action,
                xr_instance.string_to_path("/user/hand/right/input/a/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/left/input/b/click")?,
            ),
            xr::Binding::new(
                context_action,
                xr_instance.string_to_path("/user/hand/right/input/b/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/left/input/trigger/click")?,
            ),
            xr::Binding::new(
                select_action,
                xr_instance.string_to_path("/user/hand/right/input/trigger/click")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/left/input/trigger/value")?,
            ),
            xr::Binding::new(
                trigger_action,
                xr_instance.string_to_path("/user/hand/right/input/trigger/value")?,
            ),
            // Valve Index: /squeeze/value is capacitive finger-touch (often >=0.7 simply
            // while holding the controller); use /squeeze/force for intentional grip (#560).
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/left/input/squeeze/force")?,
            ),
            xr::Binding::new(
                grab_action,
                xr_instance.string_to_path("/user/hand/right/input/squeeze/force")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/left/input/aim/pose")?,
            ),
            xr::Binding::new(
                aim_action,
                xr_instance.string_to_path("/user/hand/right/input/aim/pose")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/left/input/thumbstick")?,
            ),
            xr::Binding::new(
                thumbstick_action,
                xr_instance.string_to_path("/user/hand/right/input/thumbstick")?,
            ),
        ],
    );
    Ok(())
}

fn ctrlc_set(running: Arc<AtomicBool>) -> Result<()> {
    let _ = running;
    Ok(())
}
