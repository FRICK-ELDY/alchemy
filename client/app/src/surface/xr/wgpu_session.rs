//! OpenXR session via wgpu: SceneGpu dual-eye + overlays（x0051/x0052 既定経路）.
//!
//! Guarantees: acquire → SceneGpu×2 + overlays → release → project;
//! drop 順: `render_models.clear` → aim/view/stage Spaces → overlays →
//! **spatial_lens_gpu** → scene/depth → swapchain/textures → frame_stream/wait →
//! session → bridge（wgpu 利用者が bridge/VkDevice より先; EXT/Space は session より先）;
//! `frame_stream.begin` 後は成功／失敗／panic とも `end` 必須;
//! actions / Intent / Grab / Menu / UiAction;
//! x0053: `!vr_active` → wait/begin/end_empty（session 維持・Intent 全ゼロ化して移譲）;
//! Zenoh は受け取らない（Desktop 正本。leave / host shutdown は PresentationGate 経由）.
//! Non-guarantees: multiview; Bevy; CompositionLayerQuad; VD presence.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use glam::{Mat4, Quat, Vec3};
use openxr as xr;

use alchemy_protocol::{input_buttons, DEFAULT_MOVE_SPEED};

use super::super::hotswitch::{HotswitchConfig, HotswitchController};
use super::input::{
    aim_orient_from_smoothed_dir, classify_context_board_ray, freeze_context_board,
    laser_length_context_board, laser_length_dash_keyboard_candidates, laser_length_world,
    laser_model, openxr_pose_to_isometry, pick_open_dash_ui_board, pose_to_ray, ContextBoardRayHit,
    Ray, UiBoardHitKind,
};
use super::loco::{combine_turn_axes, intent_from_sticks, stage_move_to_world, STICK_DEADZONE};
use super::math::{projection_from_fov_default, view_from_pose};
use super::render_model::{enable_if_available, RenderModelCache};
use super::wgpu_interop::{self, FrameEndGuard, SwapchainReleaseGuard, XrWgpuBridge, VIEW_COUNT};
use super::wgpu_overlays::{GpuController, XrOverlays};
use crate::context_radial::{self, ContextEvent, ContextItemId, ContextRadialState, HandSide};
use crate::mesh::CpuMesh;
use crate::scene::{create_depth_view, MoveIntent, SceneGpu, SharedState, BOX_HALF_EXTENT};
use crate::spatial_lens::{HandLaserState, InteractionLaserConfig, SpatialLensGpu};
use crate::system_ui::dash_panel::{
    context_board_world_matrix, DashPanelPack, QUAD_HEIGHT, QUAD_WIDTH,
};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::{InventoryPeerRequest, SystemUi, UiAction};
use crate::turn::{update_turn_yaw, TURN_DEADZONE};
use crate::world_hit::ray_hit_grabbable_boxes_with_extents;

const VIEW_TYPE: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;
const UI_CANVAS_W: u32 = 960;
/// Context Save peer wait: Desktop stalled / unresponsive → fail-closed (x00ce).
const CONTEXT_SAVE_TIMEOUT: Duration = Duration::from_secs(15);
const UI_CANVAS_H: u32 = 540;
const GRAB_SQUEEZE_THRESHOLD: f32 = 0.7;
/// Consecutive `!should_render` empties before clearing laser had-tracking (x00f5).
/// Short compositor blanks keep smooth; longer gaps snap on resume (~3 frames @90Hz).
const LASER_EMPTY_SNAP_FRAMES: u32 = 3;
const WORLD_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.12,
    b: 0.16,
    a: 1.0,
};

/// Per-session XR laser smooth state (both hands · x00f5).
#[derive(Default)]
struct XrLaserHands {
    left: HandLaserState,
    right: HandLaserState,
    had_left: bool,
    had_right: bool,
    empty_streak: u32,
}

impl XrLaserHands {
    fn clear_had(&mut self) {
        self.had_left = false;
        self.had_right = false;
    }

    fn note_empty_frame(&mut self) {
        self.empty_streak = self.empty_streak.saturating_add(1);
        if self.empty_streak >= LASER_EMPTY_SNAP_FRAMES {
            self.clear_had();
        }
    }

    fn note_rendered_frame(&mut self) {
        self.empty_streak = 0;
    }

    fn snap_hand(&mut self, hand: HandSide, raw: (Vec3, Quat)) -> (Vec3, Quat) {
        match hand {
            HandSide::Left => {
                let s = snap_hand_aim(raw, &mut self.left);
                self.had_left = true;
                s
            }
            HandSide::Right => {
                let s = snap_hand_aim(raw, &mut self.right);
                self.had_right = true;
                s
            }
        }
    }

    fn smooth_hand(
        &mut self,
        hand: HandSide,
        pose: Option<(Vec3, Quat)>,
        cfg: &InteractionLaserConfig,
        dt: f32,
    ) -> Option<(Vec3, Quat)> {
        let (state, had) = match hand {
            HandSide::Left => (&mut self.left, &mut self.had_left),
            HandSide::Right => (&mut self.right, &mut self.had_right),
        };
        match pose {
            Some(raw) => {
                if !*had {
                    *had = true;
                    Some(snap_hand_aim(raw, state))
                } else {
                    let (pos, orient) = raw;
                    let dir = pose_to_ray(pos, orient).dir;
                    let smoothed = state.update_smoothed_direction([dir.x, dir.y, dir.z], cfg, dt);
                    let sm_orient = aim_orient_from_smoothed_dir(
                        orient,
                        Vec3::new(smoothed[0], smoothed[1], smoothed[2]),
                    );
                    Some((pos, sm_orient))
                }
            }
            None => {
                *had = false;
                None
            }
        }
    }
}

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
    let overlays = XrOverlays::new(bridge.device(), bridge.queue(), wgpu_format)?;
    let mut spatial_lens_gpu = SpatialLensGpu::new(bridge.device(), bridge.queue(), wgpu_format)?;
    let mut dash_pack = DashPanelPack::default();
    let mut ui_upload_headers: Vec<crate::spatial_lens::GpuPanelHeader> = Vec::new();
    let mut ui_upload_prims: Vec<crate::spatial_lens::GpuUiPrim> = Vec::new();

    let mut ui = SystemUi::new();
    // Companion XR: Step1 / Login emit UiActions; Desktop owns HTTP/Zenoh via PresentationGate.
    ui.state.home_session_actions_enabled = true;
    // Official KB is an XR-only separate board (Desktop uses OS/IME).
    ui.vr_keyboard_enabled = true;
    ui.state.home_room_id = shared.get_room_id().to_string();
    // Match Desktop: hotswitch row only after READY (`xr_session_started`).
    ui.state.hotswitch_available = false;
    ui.state.hotswitch_auto = shared
        .presentation
        .hotswitch_auto
        .load(std::sync::atomic::Ordering::SeqCst);
    ui.state.hotswitch_suppressed = shared
        .presentation
        .auto_suppressed
        .load(std::sync::atomic::Ordering::SeqCst);
    ui.state.refresh_hotswitch_label();
    // Server Operator is prefs-backed; XR has no catalog HTTP but must mirror the gate.
    {
        let prefs = crate::operator_prefs::load();
        ui.state.server_operator = prefs.server_operator;
    }
    // Laser prefs (x00ee); chrome pull may overwrite from Desktop later.
    ui.state.laser = crate::laser_prefs::load();
    if shared.overlay_asset_home_status(&mut ui.state.home_status) {
        ui.state.open = true;
        ui.state.tab = crate::system_ui::DashTab::Home;
        ui.mark_dash_logic_dirty();
    }
    // Prefer Desktop-seeded logic when companion already pushed
    // (`home_session_actions_enabled` / `hotswitch_available` stay local).
    ui.pull_dash_logic(&shared);
    ui.set_canvas_size(UI_CANVAS_W, UI_CANVAS_H);
    ui.rebuild();

    let mut controller_gpu: Vec<GpuController> = Vec::new();
    let mut controller_gpu_gen: u64 = 0;
    // Reused each frame: (gpu index, stage root). Worlds/visible stay in ControllerModel scratch.
    let mut ctrl_roots: Vec<(usize, Mat4)> = Vec::new();

    log::info!(
        "XR wgpu session — SceneGpu dual-eye + overlays ({width}x{height}×{VIEW_COUNT}); Menu/Select/Grab"
    );

    let mut event_storage = xr::EventDataBuffer::new();
    let mut session_running = false;
    let mut menu_was_down = false;
    let mut select_was_down = false;
    let mut context_was_down_l = false;
    let mut context_was_down_r = false;
    let mut context_radial = ContextRadialState::default();
    context_radial.canvas_w = UI_CANVAS_W as f32;
    context_radial.canvas_h = UI_CANVAS_H as f32;
    let mut context_view = AdaptedLayout::default();
    // World-anchored board pose frozen at open / hand re-anchor (x00ce).
    let mut context_board: Option<(Vec3, Quat)> = None;
    let mut context_leave_miss: u32 = 0;
    // Open/re-anchor edge while aim locate missed — retry a few frames (~133ms @90Hz).
    let mut context_pending_anchor: Option<(HandSide, u32)> = None;
    const CONTEXT_AIM_PENDING_FRAMES: u32 = 12;
    // After Context Save peer enqueue: wait for matching InventoryMirror correlation.
    let mut context_save_pending = false;
    let mut context_save_correlation: Option<u64> = None;
    let mut context_save_corr_seq: u64 = 0;
    let mut context_save_owner: Option<HandSide> = None;
    let mut context_save_started_at: Option<Instant> = None;
    let mut held_grab: Option<u32> = None;
    let mut exit_requested = false;
    let mut logged_box_count: Option<usize> = None;
    let mut view_yaw = 0.0_f32;
    let mut snap_armed = true;
    let mut was_vr_active = true;
    // x00f5 L2: per-hand angle-modulated smooth (draw + same-ray UI/grab hits).
    let mut laser = XrLaserHands::default();
    'main_loop: loop {
        if shared.presentation.exit_requested() {
            exit_requested = true;
        }
        if !running.load(Ordering::Relaxed) || exit_requested {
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
                    hotswitch.on_presence(present, Instant::now());
                }
                InteractionRenderModelsChangedEXT => {
                    log::info!("XR InteractionRenderModelsChanged");
                    render_models.mark_dirty();
                }
                InstanceLossPending(_) => break 'main_loop,
                _ => {}
            }
        }

        hotswitch.tick(&shared.presentation, Instant::now());
        ui.pull_dash_logic(&shared);
        // Peer Tab/click → Password queues CancelComposition without a KB hit (P0-1).
        ui.flush_ime_injects_to_bridge(&shared);
        let _ = ui.pull_ime_snapshot(&shared);
        // x00d5: KeyStale overlay — Desktop publishes via shared; XR reads atomic.
        let _ = shared.poll_pending_room_aead_grace();
        let stale = shared.key_stale();
        if ui.state.worlds_key_stale != stale {
            ui.state.worlds_key_stale = stale;
            if stale {
                ui.state.worlds_status = "Room updated — reconnect required".into();
                ui.state.open = true;
                ui.state.tab = crate::system_ui::DashTab::Home;
                ui.state.shell = crate::system_ui::OnboardingShell::Dash;
            }
            ui.mark_dash_chrome_dirty();
            ui.rebuild();
        }
        let hier = ui.pull_hierarchy(&shared);
        let xray = ui.pull_epoch_xray(&shared, false);
        let (mirror_dirty, put_back) = ui.pull_inventory_mirror(&shared);
        let mut inventory_ui_dirty = mirror_dirty || hier || xray;
        if ui.state.tab == crate::system_ui::DashTab::Inventory {
            inventory_ui_dirty |= ui.sync_inventory_scene_meshes(&shared);
        }
        if inventory_ui_dirty {
            ui.rebuild();
        }
        // Context Save: match peer correlation (ignore unrelated Dash put_back).
        if context_save_pending {
            let mut settled = false;
            if let Some((ok, corr)) = put_back {
                if corr == context_save_correlation {
                    settled = true;
                    context_save_pending = false;
                    context_save_correlation = None;
                    context_save_started_at = None;
                    if ok {
                        context_radial.close();
                        context_board = None;
                        context_leave_miss = 0;
                    } else {
                        if !context_radial.open {
                            let hand = context_save_owner.unwrap_or(HandSide::Right);
                            let _ = context_radial.toggle_or_reanchor(hand);
                            context_board = None;
                            context_leave_miss = 0;
                        }
                        let st = ui.state.inventory_status.clone();
                        context_radial.set_status(if st.is_empty() {
                            "put_back failed".into()
                        } else {
                            st
                        });
                    }
                    context_save_owner = None;
                }
            }
            if !settled
                && context_save_started_at.is_some_and(|t| t.elapsed() >= CONTEXT_SAVE_TIMEOUT)
            {
                context_save_pending = false;
                context_save_correlation = None;
                context_save_started_at = None;
                if !context_radial.open {
                    let hand = context_save_owner.unwrap_or(HandSide::Right);
                    let _ = context_radial.toggle_or_reanchor(hand);
                    context_board = None;
                    context_leave_miss = 0;
                }
                context_radial.set_status("Save timed out (Desktop busy?)");
                context_save_owner = None;
            }
        }
        sync_xr_hotswitch_ui(&mut ui, &shared);

        if !session_running {
            ui.push_dash_logic(&shared);
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }

        let vr_active = shared.presentation.vr_active();
        let resuming_vr = !was_vr_active && vr_active;
        if was_vr_active && !vr_active {
            held_grab = None;
            shared.clear_move_intent();
            // Next VR present will snap laser dirs (stale smooth from yield gap).
            laser.clear_had();
            laser.empty_streak = 0;
            log::info!("hotswitch: XR cleared Intent / yielded to Desktop");
        }
        was_vr_active = vr_active;

        let xr_frame_state = frame_wait.wait()?;
        frame_stream.begin()?;
        let frame_end = FrameEndGuard::new(
            &mut frame_stream,
            xr_frame_state.predicted_display_time,
            environment_blend_mode,
        );

        // Desktop companion owns present: keep session timed but submit no layers.
        // Still publish/pull dash logic so hotswitch keeps shell/settings in sync.
        if !vr_active || !xr_frame_state.should_render {
            // Long empty streak → snap on resume; short compositor blanks keep smooth.
            if !xr_frame_state.should_render {
                laser.note_empty_frame();
            }
            ui.push_dash_logic(&shared);
            frame_end.end_empty()?;
            continue;
        }
        laser.note_rendered_frame();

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

        // Comfort turn + Intent before projection.
        let dt = {
            let ns = xr_frame_state.predicted_display_period.as_nanos();
            ((ns as f64) / 1_000_000_000.0).clamp(0.001, 0.1) as f32
        };
        {
            let left_stick = thumbstick_action.state(&session, hands[0])?.current_state;
            let right_stick = thumbstick_action.state(&session, hands[1])?.current_state;
            let left_ori = aim_left
                .locate(&stage, xr_frame_state.predicted_display_time)
                .ok()
                .filter(|l| {
                    l.location_flags
                        .contains(xr::SpaceLocationFlags::ORIENTATION_VALID)
                })
                .map(|l| openxr_pose_to_isometry(l.pose).1)
                .unwrap_or(Quat::IDENTITY);
            let right_ori = aim_right
                .locate(&stage, xr_frame_state.predicted_display_time)
                .ok()
                .filter(|l| {
                    l.location_flags
                        .contains(xr::SpaceLocationFlags::ORIENTATION_VALID)
                })
                .map(|l| openxr_pose_to_isometry(l.pose).1)
                .unwrap_or(Quat::IDENTITY);
            let dash_open = ui.state.open;
            let max_speed = ui.state.max_speed;
            let turn_settings = ui.state.turn;
            let mut intent = MoveIntent {
                suppress: dash_open,
                ..Default::default()
            };
            if !dash_open {
                let turn_axis = combine_turn_axes(left_stick.x, right_stick.x);
                view_yaw = update_turn_yaw(
                    view_yaw,
                    turn_axis,
                    turn_settings,
                    dt,
                    &mut snap_armed,
                    TURN_DEADZONE,
                );
                let stage_move = intent_from_sticks(
                    left_ori,
                    (left_stick.x, left_stick.y),
                    right_ori,
                    (right_stick.x, right_stick.y),
                    max_speed,
                    DEFAULT_MOVE_SPEED,
                    STICK_DEADZONE,
                );
                let v = stage_move_to_world(stage_move, view_yaw);
                intent.move_x = v.x;
                intent.move_y = v.y;
                intent.move_z = v.z;
            }
            if let Ok(mut slot) = shared.intent.lock() {
                *slot = intent;
            }
        }

        let box_defs = shared.box_defs_snapshot();
        // x0092 contract: begin_display_frame BEFORE user_root_pose / Grab.
        // (Pre-x0092: floor used Curr while Grab used display — split surfaces.)
        shared.begin_display_frame();
        let user_root = shared.user_root_pose();
        let yaw_q = Quat::from_rotation_y(view_yaw);
        let floor_model = Mat4::from_rotation_translation(
            yaw_q,
            yaw_q * Vec3::new(-user_root.x, -user_root.y, -user_root.z),
        );
        let (grabbable_boxes, _) = shared.grabbable_display_poses();
        let draw_box_count = shared
            .world
            .lock()
            .ok()
            .map(|w| {
                w.entities
                    .keys()
                    .filter(|id| box_defs.half_extents.contains_key(id))
                    .count()
            })
            .unwrap_or(0);
        if logged_box_count != Some(draw_box_count) {
            if draw_box_count == 0 {
                log::warn!("XR: no Manifest boxes in entity map yet (waiting for host frame)");
            } else if let Some((_, p0)) = grabbable_boxes.first() {
                log::info!(
                    "XR boxes ready: draw={} grab={} first=({:.2},{:.2},{:.2})",
                    draw_box_count,
                    grabbable_boxes.len(),
                    p0.x,
                    p0.y,
                    p0.z
                );
            } else {
                log::info!(
                    "XR boxes ready: draw={} grab=0 (non-grabbable cuboids only)",
                    draw_box_count
                );
            }
            logged_box_count = Some(draw_box_count);
        }

        let head_located = view_ref.locate(&stage, xr_frame_state.predicted_display_time)?;
        let (head_pos, head_orient) = openxr_pose_to_isometry(head_located.pose);
        let aim_left_pose = locate_aim(&aim_left, &stage, xr_frame_state.predicted_display_time);
        let aim_right_pose = locate_aim(&aim_right, &stage, xr_frame_state.predicted_display_time);
        // x00f5: smooth both tracked hands (draw + same-ray hits). Owner pick is later.
        // UI aim preference remains right-then-left via `smooth_right.or(smooth_left)`.
        // Reacquire / hotswitch resume → snap (Desktop Lens open snap 相当).
        if resuming_vr {
            laser.clear_had();
        }
        let laser_cfg = ui.state.laser;
        let mut smooth_left = laser.smooth_hand(HandSide::Left, aim_left_pose, &laser_cfg, dt);
        let mut smooth_right = laser.smooth_hand(HandSide::Right, aim_right_pose, &laser_cfg, dt);

        let menu_down = menu_action.state(&session, xr::Path::NULL)?.current_state;
        if menu_down && !menu_was_down {
            ui.toggle();
            if ui.state.open {
                context_radial.close();
                context_board = None;
                context_leave_miss = 0;
                context_pending_anchor = None;
            }
            log::info!("XR menu → system_ui open={}", ui.state.open);
        }
        menu_was_down = menu_down;

        let ctx_l = context_action.state(&session, hands[0])?.current_state;
        let ctx_r = context_action.state(&session, hands[1])?.current_state;
        if !ui.state.open {
            // Same-hand Context closes without aim. Open / opposite-hand re-anchor
            // need aim; if locate misses on the edge frame, buffer for a few frames.
            if ctx_l && !context_was_down_l {
                let same_hand_close =
                    context_radial.open && context_radial.owner == Some(HandSide::Left);
                if same_hand_close {
                    context_pending_anchor = None;
                    let _ = context_radial.toggle_or_reanchor(HandSide::Left);
                    context_board = None;
                    context_leave_miss = 0;
                } else if let Some(raw) = aim_left_pose {
                    context_pending_anchor = None;
                    let _ = context_radial.toggle_or_reanchor(HandSide::Left);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut laser, HandSide::Left, raw, head_orient);
                    smooth_left = Some(snapped);
                    context_board = Some(board);
                    context_leave_miss = 0;
                } else {
                    context_pending_anchor = Some((HandSide::Left, CONTEXT_AIM_PENDING_FRAMES));
                }
            }
            if ctx_r && !context_was_down_r {
                let same_hand_close =
                    context_radial.open && context_radial.owner == Some(HandSide::Right);
                if same_hand_close {
                    context_pending_anchor = None;
                    let _ = context_radial.toggle_or_reanchor(HandSide::Right);
                    context_board = None;
                    context_leave_miss = 0;
                } else if let Some(raw) = aim_right_pose {
                    context_pending_anchor = None;
                    let _ = context_radial.toggle_or_reanchor(HandSide::Right);
                    let (board, snapped) =
                        snap_and_freeze_context(&mut laser, HandSide::Right, raw, head_orient);
                    smooth_right = Some(snapped);
                    context_board = Some(board);
                    context_leave_miss = 0;
                } else {
                    context_pending_anchor = Some((HandSide::Right, CONTEXT_AIM_PENDING_FRAMES));
                }
            }

            if let Some((hand, frames_left)) = context_pending_anchor {
                let aim = match hand {
                    HandSide::Left => aim_left_pose,
                    HandSide::Right => aim_right_pose,
                };
                if let Some(raw) = aim {
                    // Same-hand close while buffered: drop pending (close already handled on edge).
                    let same_hand_close = context_radial.open && context_radial.owner == Some(hand);
                    if !same_hand_close {
                        let _ = context_radial.toggle_or_reanchor(hand);
                        let (board, snapped) =
                            snap_and_freeze_context(&mut laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => smooth_left = Some(snapped),
                            HandSide::Right => smooth_right = Some(snapped),
                        }
                        context_board = Some(board);
                        context_leave_miss = 0;
                    }
                    context_pending_anchor = None;
                } else if frames_left == 0 {
                    context_pending_anchor = None;
                } else {
                    context_pending_anchor = Some((hand, frames_left - 1));
                }
            }
        } else {
            context_pending_anchor = None;
        }
        context_was_down_l = ctx_l;
        context_was_down_r = ctx_r;

        // Refresh after Context open/re-anchor snaps so leave/draw share the freeze pose.
        let mut smooth_aim_pose = smooth_right.or(smooth_left);
        let mut smooth_owner_aim = match context_radial.owner {
            Some(HandSide::Left) => smooth_left,
            Some(HandSide::Right) => smooth_right,
            None => smooth_aim_pose,
        };
        let world_hit_id = if !ui.state.open && !context_radial.open {
            smooth_aim_pose.and_then(|(aim_pos, aim_orient)| {
                let stage_ray = pose_to_ray(aim_pos, aim_orient);
                let world_ray = ray_to_world(stage_ray, floor_model);
                ray_hit_grabbable_boxes_with_extents(world_ray, &grabbable_boxes, |id| {
                    box_defs
                        .half_extents
                        .get(&id)
                        .copied()
                        .unwrap_or(BOX_HALF_EXTENT)
                })
                .map(|h| h.entity_id)
            })
        } else {
            None
        };

        let select_bool = select_action.state(&session, xr::Path::NULL)?.current_state;
        let trigger_l = trigger_action.state(&session, hands[0])?.current_state;
        let trigger_r = trigger_action.state(&session, hands[1])?.current_state;
        let trigger_down =
            trigger_l >= GRAB_SQUEEZE_THRESHOLD || trigger_r >= GRAB_SQUEEZE_THRESHOLD;
        let select_down_for_ui = select_bool || trigger_down;
        let squeeze_l = grab_action.state(&session, hands[0])?.current_state;
        let squeeze_r = grab_action.state(&session, hands[1])?.current_state;
        let grip_down = squeeze_l >= GRAB_SQUEEZE_THRESHOLD || squeeze_r >= GRAB_SQUEEZE_THRESHOLD;
        if shared.overlay_asset_home_status(&mut ui.state.home_status) {
            ui.state.open = true;
            ui.state.tab = crate::system_ui::DashTab::Home;
            ui.mark_dash_logic_dirty();
            ui.rebuild();
        }
        if ui.state.open {
            held_grab = None;
            context_radial.close();
            context_board = None;
            context_leave_miss = 0;
            context_pending_anchor = None;
        } else if !context_radial.open {
            let grab_down = grip_down || select_down_for_ui;
            if grab_down {
                if held_grab.is_none() {
                    held_grab = world_hit_id;
                    if let Some(id) = held_grab {
                        log::info!("XR Grab hold begin entity={id}");
                    }
                }
            } else if held_grab.take().is_some() {
                log::info!("XR Grab hold release");
            }
        }
        if let Ok(mut slot) = shared.intent.lock() {
            if let (Some(id), Some((aim_pos, aim_orient))) = (held_grab, smooth_aim_pose) {
                let world_origin =
                    ray_to_world(pose_to_ray(aim_pos, aim_orient), floor_model).origin;
                slot.buttons |= input_buttons::GRAB;
                slot.grab_entity_id = id;
                slot.aim_x = world_origin.x;
                slot.aim_y = world_origin.y;
                slot.aim_z = world_origin.z;
            } else {
                slot.buttons &= !input_buttons::GRAB;
                slot.grab_entity_id = 0;
                slot.aim_x = 0.0;
                slot.aim_y = 0.0;
                slot.aim_z = 0.0;
            }
        }

        // Context radial: world-anchored board; sustained hard miss → close (x00ce).
        let mut context_save_eid: Option<u32> = None;
        if context_radial.open && !ui.state.open {
            // Open without a pose (aim missing at toggle) — freeze on smooth beam if possible.
            if context_board.is_none() {
                let late_hand = match context_radial.owner {
                    Some(h) => Some(h),
                    // Prefer right then left (locate_ui_aim).
                    None if aim_right_pose.is_some() => Some(HandSide::Right),
                    None if aim_left_pose.is_some() => Some(HandSide::Left),
                    None => None,
                };
                if let Some(hand) = late_hand {
                    let raw = match hand {
                        HandSide::Left => aim_left_pose,
                        HandSide::Right => aim_right_pose,
                    };
                    if let Some(raw) = raw {
                        let (board, snapped) =
                            snap_and_freeze_context(&mut laser, hand, raw, head_orient);
                        match hand {
                            HandSide::Left => smooth_left = Some(snapped),
                            HandSide::Right => smooth_right = Some(snapped),
                        }
                        context_board = Some(board);
                        context_leave_miss = 0;
                        smooth_aim_pose = smooth_right.or(smooth_left);
                        smooth_owner_aim = match context_radial.owner {
                            Some(HandSide::Left) => smooth_left,
                            Some(HandSide::Right) => smooth_right,
                            None => smooth_aim_pose,
                        };
                    }
                }
            }
            let save_ok = held_grab.is_some_and(|eid| {
                !ui.state.inventory_blocked()
                    && shared
                        .scene_meshes()
                        .iter()
                        .any(|(id, b)| *id == eid && b.len() == 64)
            });
            context_radial.set_items(context_radial::build_items(save_ok));
            context_radial.primary_down = match context_radial.owner {
                Some(HandSide::Left) => trigger_l >= GRAB_SQUEEZE_THRESHOLD,
                Some(HandSide::Right) => trigger_r >= GRAB_SQUEEZE_THRESHOLD,
                None => select_down_for_ui,
            };
            let mut leave_close = false;
            if let (Some((board_center, board_orient)), Some((aim_pos, aim_orient))) =
                (context_board, smooth_owner_aim)
            {
                let ray = pose_to_ray(aim_pos, aim_orient);
                match classify_context_board_ray(
                    board_center,
                    board_orient,
                    ray,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                ) {
                    ContextBoardRayHit::Inside { px, py } | ContextBoardRayHit::Edge { px, py } => {
                        context_radial.set_pointer(px, py);
                        context_leave_miss = 0;
                    }
                    ContextBoardRayHit::Miss => {
                        // No UV → release cannot fire last Arc (aligned with Desktop).
                        context_radial.clear_pointer();
                        // In-flight Save keeps the ring visible (progress status).
                        if !context_save_pending {
                            context_leave_miss = context_leave_miss.saturating_add(1);
                            if context_leave_miss >= context_radial::LEAVE_MISS_FRAMES {
                                leave_close = true;
                            }
                        }
                    }
                }
            }
            // smooth_owner_aim None: tracking gap — keep last pointer, do not count as leave.
            if leave_close {
                context_radial.close();
                context_board = None;
                context_leave_miss = 0;
                context_pending_anchor = None;
            } else if let ContextEvent::Fired(ContextItemId::Save) =
                context_radial.tick_interaction()
            {
                context_save_eid = held_grab;
            }
            if context_radial.dirty {
                context_radial::build_context_view(&mut context_view, &context_radial);
                context_radial.dirty = false;
            }
        } else {
            context_leave_miss = 0;
        }
        if let Some(eid) = context_save_eid {
            if ui.state.inventory_blocked() {
                context_radial.set_status("Save needs Live session");
            } else if context_save_pending {
                context_radial.set_status("Save already in flight");
            } else {
                match shared.inventory_peer_actions.lock() {
                    Ok(mut q) => {
                        context_save_corr_seq = context_save_corr_seq.wrapping_add(1);
                        let corr = context_save_corr_seq;
                        q.push(InventoryPeerRequest::PutBack {
                            entity_ids: vec![eid],
                            correlation: Some(corr),
                        });
                        context_save_owner = context_radial.owner;
                        context_save_correlation = Some(corr);
                        context_save_pending = true;
                        context_save_started_at = Some(Instant::now());
                        // Stay open until mirror echoes this correlation (x00ce).
                        context_radial.set_status("Saving…");
                    }
                    Err(_) => {
                        context_radial.set_status("Save queue unavailable");
                        log::warn!("inventory_peer_actions lock poisoned — XR Save dropped");
                    }
                }
            }
            if context_radial.open && context_radial.dirty {
                context_radial::build_context_view(&mut context_view, &context_radial);
                context_radial.dirty = false;
            }
        }

        // x00ea L0 + x00ee + x00f5: gate draw on Primary; aim uses smoothed orient.
        let laser_draw = {
            let spatial_laser_cfg = ui.state.laser;
            let laser_aim = if context_radial.open {
                smooth_owner_aim
            } else {
                smooth_aim_pose
            };
            let laser_primary = match (context_radial.open, context_radial.owner) {
                (true, Some(HandSide::Left)) => trigger_l,
                (true, Some(HandSide::Right)) => trigger_r,
                // Closed / owner None: same hand preference as locate_ui_aim (right then left).
                _ => {
                    if aim_right_pose.is_some() {
                        trigger_r
                    } else {
                        trigger_l
                    }
                }
            };
            if spatial_laser_cfg.beam_visible(laser_primary) {
                laser_aim.map(|(aim_pos, aim_orient)| {
                    let stage_ray = pose_to_ray(aim_pos, aim_orient);
                    let len = if ui.state.open {
                        laser_length_dash_keyboard_candidates(
                            head_pos,
                            head_orient,
                            stage_ray,
                            UI_CANVAS_W as f32,
                            UI_CANVAS_H as f32,
                            ui.keyboard.visible,
                            ui.candidates.visible,
                        )
                    } else if let (true, Some((c, o))) = (context_radial.open, context_board) {
                        laser_length_context_board(c, o, stage_ray)
                    } else {
                        let world_ray = ray_to_world(stage_ray, floor_model);
                        laser_length_world(world_ray, &grabbable_boxes)
                    };
                    laser_model(aim_pos, aim_orient, len)
                })
            } else {
                None
            }
        };

        // Clock / empty-chrome recovery before hit so pointer and paint share one layout.
        if ui.state.open {
            ui.prepare_dash_frame();
        }

        if ui.state.open {
            if let Some((aim_pos, aim_orient)) = smooth_aim_pose {
                let ray = pose_to_ray(aim_pos, aim_orient);
                match pick_open_dash_ui_board(
                    head_pos,
                    head_orient,
                    ray,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    ui.keyboard.visible,
                    ui.candidates.visible,
                ) {
                    Some(n) if n.kind == UiBoardHitKind::Candidates => {
                        ui.clear_keyboard_pointer();
                        ui.on_candidates_pointer(n.hit.px, n.hit.py);
                    }
                    Some(n) if n.kind == UiBoardHitKind::Keyboard => {
                        ui.clear_candidates_pointer();
                        ui.on_keyboard_pointer(n.hit.px, n.hit.py);
                    }
                    Some(n) if n.kind == UiBoardHitKind::Dash => {
                        ui.clear_keyboard_pointer();
                        ui.clear_candidates_pointer();
                        ui.on_pointer(n.hit.px, n.hit.py, select_down_for_ui);
                    }
                    _ => {
                        ui.clear_pointer();
                        ui.clear_candidates_pointer();
                    }
                }
            } else {
                ui.clear_pointer();
                ui.clear_candidates_pointer();
            }
        } else {
            ui.clear_pointer();
            ui.clear_candidates_pointer();
        }

        // Pack Dash / Context / official KB into SpatialLensGpu (stage space).
        ui_upload_headers.clear();
        ui_upload_prims.clear();
        let ui_cw = UI_CANVAS_W as f32;
        let ui_ch = UI_CANVAS_H as f32;
        let dash_key = ui.dash_pack_key(ui_cw, ui_ch, QUAD_WIDTH, QUAD_HEIGHT);
        // Dash vs boards Tier2 atlases are separate — KB/Context begin_frame cannot
        // unpin Dash CJK, so clean Dash frames keep pack skip (issue #316).
        let boards_tier2 = ui.keyboard_overlay().is_some()
            || ui.candidates_overlay().is_some()
            || context_radial.open;
        let reuse_dash = ui.state.open && dash_pack.can_reuse_dash(dash_key);
        if ui.state.open && !reuse_dash {
            dash_pack.begin_dash_tier2_frame();
        }
        if boards_tier2 {
            dash_pack.begin_boards_tier2_frame();
        }
        let draw_ui_panels = if ui.state.open {
            // prepare_dash_frame already ran above (hit + pack share chrome).
            // Pack even if chrome is still empty — XR uses shared refs (no Desktop pixel snap).
            let (chrome, page) = ui.dash_pack_ref();
            dash_pack.pack_dash(
                chrome,
                ui_cw,
                ui_ch,
                head_pos,
                head_orient,
                page,
                0,
                0,
                dash_key,
            );
            if let Some(h) = dash_pack.header.take() {
                ui_upload_headers.push(h);
            }
            ui_upload_prims.extend_from_slice(&dash_pack.prims);
            if let Some(kb) = ui.keyboard_overlay() {
                use crate::virtual_keyboard::{
                    keyboard_board_size, keyboard_board_world_matrix, KB_CANVAS_H, KB_CANVAS_W,
                };
                let (bw, bh) = keyboard_board_size();
                let prim_start = ui_upload_prims.len() as u32;
                dash_pack.pack_board(
                    kb,
                    KB_CANVAS_W,
                    KB_CANVAS_H,
                    bw,
                    bh,
                    keyboard_board_world_matrix(head_pos, head_orient),
                    1,
                    prim_start,
                );
                if let Some(h) = dash_pack.header.take() {
                    ui_upload_headers.push(h);
                }
                ui_upload_prims.extend_from_slice(&dash_pack.prims);
            }
            if let Some(cand) = ui.candidates_overlay() {
                use crate::ime_candidates::{
                    candidates_board_size, candidates_board_world_matrix, CAND_CANVAS_H,
                    CAND_CANVAS_W,
                };
                let (bw, bh) = candidates_board_size();
                let prim_start = ui_upload_prims.len() as u32;
                let panel_index = ui_upload_headers.len() as u16;
                dash_pack.pack_board(
                    cand,
                    CAND_CANVAS_W,
                    CAND_CANVAS_H,
                    bw,
                    bh,
                    candidates_board_world_matrix(head_pos, head_orient),
                    panel_index,
                    prim_start,
                );
                if let Some(h) = dash_pack.header.take() {
                    ui_upload_headers.push(h);
                }
                ui_upload_prims.extend_from_slice(&dash_pack.prims);
            }
            true
        } else if context_radial.open {
            if context_view.paint.prims.is_empty() {
                context_radial::build_context_view(&mut context_view, &context_radial);
            }
            if let Some((center, orient)) = context_board {
                let (bw, bh) =
                    context_radial::context_board_size(UI_CANVAS_W as f32, UI_CANVAS_H as f32);
                dash_pack.pack_board(
                    &context_view,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    bw,
                    bh,
                    context_board_world_matrix(center, orient),
                    0,
                    0,
                );
                if let Some(h) = dash_pack.header.take() {
                    ui_upload_headers.push(h);
                }
                ui_upload_prims.extend_from_slice(&dash_pack.prims);
                true
            } else {
                false
            }
        } else {
            false
        };
        if draw_ui_panels && !ui_upload_headers.is_empty() {
            let dash_dirty = dash_pack.tier2_dash.take_dirty();
            let boards_dirty = dash_pack.tier2_boards.take_dirty();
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
                &ui_upload_headers,
                &ui_upload_prims,
            );
        }

        let highlight = held_grab.or(world_hit_id);

        let (_, views) =
            session.locate_views(VIEW_TYPE, xr_frame_state.predicted_display_time, &stage)?;
        ensure!(
            views.len() >= VIEW_COUNT as usize,
            "locate_views returned {} views, need {VIEW_COUNT}",
            views.len()
        );

        let image_index = swapchain.acquire_image()? as usize;
        let mut release = SwapchainReleaseGuard::arm(&mut swapchain);
        release.wait_image(xr::Duration::INFINITE)?;

        let eyes = eye_views.get(image_index).with_context(|| {
            format!(
                "swapchain image index {image_index} out of range ({})",
                eye_views.len()
            )
        })?;

        // Poll + locate roots once; compose stays in ControllerModel scratch (no per-frame Vec).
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
        // Compose once; both eyes read immutable scratch via `composed_node_worlds`.
        for &(gi, _) in &ctrl_roots {
            if let Some(model) = render_models.models_mut().get_mut(gi) {
                let _ = model.compose_node_worlds();
            }
        }

        // Manifest remount / Leave empty shell (Desktop + XR both poll epoch; x007d).
        if let Some(next) = shared.pending_mesh_if_newer(&mut mesh_epoch) {
            scene.replace_world_mesh(&next);
        }

        // Epoch interpolate once per XR frame (before per-eye draws; x0090).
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

        // Per-eye submit so SceneGpu / overlay UBOs are not overwritten mid-encoder.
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

            overlays.draw_controllers(
                &mut encoder,
                &eyes[eye],
                depths[eye],
                view_proj_stage,
                |draw| {
                    for &(gi, root) in &ctrl_roots {
                        let Some(gpu) = controller_gpu.get(gi) else {
                            continue;
                        };
                        let Some(model) = render_models.models().get(gi) else {
                            continue;
                        };
                        let (worlds, visible) = model.composed_node_worlds();
                        draw(gpu, root, worlds, visible);
                    }
                },
            );
            if draw_ui_panels && !ui_upload_headers.is_empty() {
                // Dash/Context are stage-space (same as former textured quad).
                spatial_lens_gpu.draw(
                    &mut encoder,
                    bridge.queue(),
                    &eyes[eye],
                    depths[eye],
                    view_stage,
                    proj,
                );
            }
            if let Some(model) = laser_draw {
                overlays.draw_laser(
                    &mut encoder,
                    &eyes[eye],
                    depths[eye],
                    view_proj_stage,
                    model,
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

        // Select click after present path (CPU UI).
        if select_down_for_ui && !select_was_down {
            if let Some((aim_pos, aim_orient)) = smooth_aim_pose {
                let ray = pose_to_ray(aim_pos, aim_orient);
                let action = match pick_open_dash_ui_board(
                    head_pos,
                    head_orient,
                    ray,
                    UI_CANVAS_W as f32,
                    UI_CANVAS_H as f32,
                    ui.keyboard.visible,
                    ui.candidates.visible,
                ) {
                    Some(n) if n.kind == UiBoardHitKind::Candidates => {
                        if let Some(idx) = ui.on_candidates_click(n.hit.px, n.hit.py) {
                            shared.ime_bridge.request_candidate_select(idx);
                        }
                        UiAction::None
                    }
                    Some(n) if n.kind == UiBoardHitKind::Keyboard => {
                        let action = ui.on_keyboard_click(n.hit.px, n.hit.py);
                        ui.flush_ime_injects_to_bridge(&shared);
                        ui.push_dash_logic(&shared);
                        action
                    }
                    Some(n) if n.kind == UiBoardHitKind::Dash => {
                        // Password click queues CancelComposition — flush now, not on next KB.
                        let action = ui.on_click(n.hit.px, n.hit.py);
                        ui.flush_ime_injects_to_bridge(&shared);
                        action
                    }
                    _ => UiAction::None,
                };
                match action {
                    UiAction::ExitClientOnly | UiAction::ExitClientAndHost => {
                        // Exit Client only abolished — Desktop performs handover + host stop.
                        log::info!("XR UI: exit (handover + stop local host via Desktop)");
                        shared.presentation.request_host_shutdown();
                        exit_requested = true;
                    }
                    UiAction::ApplyOperatorEndpoints => {
                        // Push operator/custom_host before Desktop applies endpoints.
                        ui.push_dash_logic(&shared);
                        shared.presentation.request_apply_operator_endpoints();
                        // Local-only pending text — do not dirty form or Desktop miss/ok
                        // status cannot pull through SharedDash.
                        ui.state.home_status = "Applying server… (Desktop owns endpoints)".into();
                        ui.rebuild();
                    }
                    UiAction::AuthLogin => {
                        ui.push_dash_logic(&shared);
                        if let Ok(mut slot) = shared.xr_auth_handoff.lock() {
                            *slot = Some(crate::surface::XrAuthHandoff::Login {
                                identifier: ui.state.home_identifier.clone(),
                                password: ui.state.home_password.clone(),
                                remember: ui.state.home_remember_me,
                            });
                        }
                        shared.presentation.request_auth_login();
                        // Local pending only (see ApplyOperatorEndpoints).
                        ui.state.home_status = "Signing in… (Desktop owns auth HTTP)".into();
                        ui.rebuild();
                    }
                    UiAction::AuthRegister => {
                        ui.push_dash_logic(&shared);
                        if let Ok(mut slot) = shared.xr_auth_handoff.lock() {
                            *slot = Some(crate::surface::XrAuthHandoff::Register {
                                username: ui.state.home_username.clone(),
                                email: ui.state.home_email.clone(),
                                birthday: ui.state.home_birthday.clone(),
                                password: ui.state.home_password.clone(),
                                remember: ui.state.home_remember_me,
                                tos_agreed: ui.state.home_tos_agreed,
                            });
                        }
                        shared.presentation.request_auth_register();
                        ui.state.home_status = "Registering… (Desktop owns auth HTTP)".into();
                        ui.rebuild();
                    }
                    UiAction::AuthLogout => {
                        // Desktop owns Zenoh + auth clear (needs room_token for Leave put).
                        // Clear local session/catalog immediately so Session shell cannot stick.
                        shared.presentation.request_leave();
                        ui.state.worlds_waiting_host = false;
                        ui.state.worlds_host_disconnect = false;
                        ui.state.worlds_can_host_rescue = false;
                        ui.state.worlds_seen_frame_tick = None;
                        ui.state.worlds_last_frame_at = None;
                        ui.state.worlds_in_room = false;
                        ui.state.worlds_key_stale = false;
                        ui.state.worlds_rooms.clear();
                        ui.state.worlds_selected = None;
                        ui.state.worlds_catalog_scroll = 0;
                        ui.state.worlds_catalog_scroll_accum = 0.0;
                        ui.state.worlds_status.clear();
                        ui.state.in_session_peer = false;
                        ui.state.inventory_live_peer = false;
                        // Match Desktop clear_worlds_session_shell (x00b6).
                        if ui.state.tab == crate::system_ui::DashTab::Room {
                            ui.state.tab = crate::system_ui::DashTab::Home;
                        }
                        ui.state.room_sub_tab = crate::system_ui::RoomSubTab::Settings;
                        ui.state.home_logged_in_as = None;
                        ui.state.home_create_open = false;
                        ui.state.shell = crate::system_ui::OnboardingShell::Step1Operator;
                        ui.state.home_status =
                            "Signing out… (Desktop owns Zenoh leave) — operator select".into();
                        ui.mark_dash_chrome_dirty();
                        ui.mark_dash_logic_dirty();
                        ui.rebuild();
                    }
                    UiAction::WorldsLeave => {
                        // Desktop owns Zenoh Leave (stay signed in · x00d5).
                        // Keep worlds_key_stale until Desktop clears shared.key_stale().
                        shared.presentation.request_session_leave();
                        ui.state.worlds_waiting_host = false;
                        ui.state.worlds_host_disconnect = false;
                        ui.state.worlds_in_room = false;
                        ui.state.worlds_status = "Leaving… (Desktop owns Zenoh leave)".into();
                        ui.state.in_session_peer = false;
                        ui.state.inventory_live_peer = false;
                        if ui.state.tab == crate::system_ui::DashTab::Room {
                            ui.state.tab = crate::system_ui::DashTab::Home;
                        }
                        ui.mark_dash_chrome_dirty();
                        ui.mark_dash_logic_dirty();
                        ui.rebuild();
                    }
                    UiAction::WorldsRejoin => {
                        // Desktop owns Leave+Join HTTP/Zenoh (x00d5 KeyStale fallback).
                        // Do not clear worlds_key_stale here — Desktop completion +
                        // shared.key_stale() sync owns the overlay (avoids flicker on fail).
                        shared.presentation.request_rejoin();
                        ui.state.worlds_status = "Rejoining… (Desktop owns HTTP/Zenoh)".into();
                        ui.mark_dash_chrome_dirty();
                        ui.mark_dash_form_dirty();
                        ui.rebuild();
                    }
                    UiAction::StartSession
                    | UiAction::JoinRoom
                    | UiAction::WorldsRefresh
                    | UiAction::WorldsJoinGuest
                    | UiAction::WorldsHostRoom
                    | UiAction::WorldsHostRescue
                    | UiAction::WorldsTakeover
                    | UiAction::RoomKick => {
                        ui.state.home_status =
                                "Worlds / Start/Join / Kick HTTP is Desktop-only this Slice (use silent login or Desktop)".into();
                        ui.state.worlds_status = ui.state.home_status.clone();
                        ui.state.room_kick_status = "Kick HTTP is Desktop-only this Slice".into();
                        ui.mark_dash_form_dirty();
                        ui.rebuild();
                    }
                    action @ (UiAction::InventoryOpen
                    | UiAction::InventoryRefresh
                    | UiAction::InventoryTakeOut
                    | UiAction::InventoryPutBack
                    | UiAction::InventoryDespawn
                    | UiAction::RoomSaveChanges) => {
                        enqueue_inventory_peer(&mut ui, &shared, action);
                    }
                    UiAction::HotswitchAutoChanged => {
                        shared
                            .presentation
                            .set_hotswitch_auto(ui.state.hotswitch_auto);
                        if ui.state.hotswitch_auto {
                            shared
                                .presentation
                                .auto_suppressed
                                .store(false, std::sync::atomic::Ordering::SeqCst);
                            ui.state.hotswitch_suppressed = false;
                            ui.state.refresh_hotswitch_label();
                        }
                        ui.rebuild();
                    }
                    UiAction::ServerOperatorChanged => {
                        let server_operator = ui.state.server_operator;
                        crate::operator_prefs::update_prefs(|prefs| {
                            prefs.server_operator = server_operator;
                        });
                    }
                    UiAction::LaserConfigChanged => {
                        crate::laser_prefs::save(&ui.state.laser);
                    }
                    UiAction::HierarchyCollapseToggle(row) => {
                        ui.apply_hierarchy_collapse_toggle(&shared, row);
                    }
                    UiAction::HierarchyRelayout => {
                        ui.apply_hierarchy_relayout(&shared);
                    }
                    UiAction::GrabRadialSave(_) => {
                        // Context radial Save is handled via InventoryPeerRequest::PutBack.
                    }
                    UiAction::None => {}
                }
            }
        }
        select_was_down = select_down_for_ui;
        ui.push_dash_logic(&shared);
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

/// Keep XR Settings hotswitch row gated on READY (same as Desktop / F8).
/// Build XR→Desktop Inventory request with XR selection payloads (x007f).
fn enqueue_inventory_peer(ui: &mut SystemUi, shared: &SharedState, action: UiAction) {
    let reqs: Vec<InventoryPeerRequest> = match action {
        // Open syncs scene; Refresh fills Drive mirror so XR list is usable.
        UiAction::InventoryOpen => {
            vec![InventoryPeerRequest::Open, InventoryPeerRequest::Refresh]
        }
        UiAction::InventoryRefresh => vec![InventoryPeerRequest::Refresh],
        UiAction::InventoryTakeOut => {
            let Some(i) = ui.state.inventory_selected else {
                ui.state.inventory_status = "select a blob or prefab node first".into();
                ui.rebuild();
                return;
            };
            let Some((node_id, kind, _)) = ui.state.inventory_nodes.get(i) else {
                ui.state.inventory_status = "select a blob or prefab node first".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::TakeOut {
                node_id: node_id.clone(),
                kind: kind.clone(),
            }]
        }
        UiAction::InventoryPutBack => {
            let entity_ids: Vec<u32> = ui
                .state
                .scene_selected
                .iter()
                .filter_map(|&i| ui.state.scene_meshes.get(i).map(|(eid, _)| *eid))
                .collect();
            if entity_ids.is_empty() {
                ui.state.inventory_status =
                    "select one or more scene meshes first (Refresh if empty)".into();
                ui.rebuild();
                return;
            }
            vec![InventoryPeerRequest::PutBack {
                entity_ids,
                correlation: None,
            }]
        }
        UiAction::InventoryDespawn => {
            let Some(&i) = ui.state.scene_selected.first() else {
                ui.state.inventory_status = "select a scene mesh first (Refresh if empty)".into();
                ui.rebuild();
                return;
            };
            let Some(&(entity_id, _)) = ui.state.scene_meshes.get(i) else {
                ui.state.inventory_status = "select a scene mesh first (Refresh if empty)".into();
                ui.rebuild();
                return;
            };
            vec![InventoryPeerRequest::Despawn { entity_id }]
        }
        UiAction::RoomSaveChanges => vec![InventoryPeerRequest::RoomSaveChanges],
        _ => return,
    };
    match shared.inventory_peer_actions.lock() {
        Ok(mut q) => q.extend(reqs),
        Err(_) => {
            ui.state.inventory_status = "inventory peer queue unavailable".into();
            ui.rebuild();
            log::warn!("inventory_peer_actions lock poisoned — XR Inventory op dropped");
        }
    }
}

fn sync_xr_hotswitch_ui(ui: &mut SystemUi, shared: &SharedState) {
    let started = shared.presentation.xr_session_started();
    let auto = shared
        .presentation
        .hotswitch_auto
        .load(std::sync::atomic::Ordering::SeqCst);
    let suppressed = shared
        .presentation
        .auto_suppressed
        .load(std::sync::atomic::Ordering::SeqCst);
    let prev_label = ui.state.hotswitch_label.clone();
    let prev_auto = ui.state.hotswitch_auto;
    let prev_suppressed = ui.state.hotswitch_suppressed;
    let prev_available = ui.state.hotswitch_available;
    // `hotswitch_available` + label are per-surface; auto/suppressed SoT is PresentationGate.
    ui.state.hotswitch_available = started;
    ui.state.hotswitch_auto = auto;
    ui.state.hotswitch_suppressed = suppressed;
    ui.state.refresh_hotswitch_label();
    let view_changed = prev_auto != auto
        || prev_suppressed != suppressed
        || prev_available != ui.state.hotswitch_available
        || ui.state.hotswitch_label != prev_label;
    if view_changed && ui.state.open {
        ui.rebuild();
    }
}

fn ray_to_world(stage_ray: Ray, floor_model: Mat4) -> Ray {
    let inv = floor_model.inverse();
    let origin = inv.transform_point3(stage_ray.origin);
    let dir = inv.transform_vector3(stage_ray.dir).normalize_or_zero();
    Ray { origin, dir }
}

fn locate_aim(aim: &xr::Space, stage: &xr::Space, time: xr::Time) -> Option<(Vec3, Quat)> {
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

/// Instantly align smoothed aim with raw controller forward (Context open / reacquire).
fn snap_hand_aim(raw: (Vec3, Quat), state: &mut HandLaserState) -> (Vec3, Quat) {
    let (pos, orient) = raw;
    let dir = pose_to_ray(pos, orient).dir;
    state.snap_direction([dir.x, dir.y, dir.z]);
    let sm = Vec3::new(
        state.smoothed_dir[0],
        state.smoothed_dir[1],
        state.smoothed_dir[2],
    );
    (pos, aim_orient_from_smoothed_dir(orient, sm))
}

/// Snap aiming hand → freeze Context board on visible beam.
/// Returns `(board_center_orient, snapped_aim_pose)` for caller to store in `smooth_*`.
fn snap_and_freeze_context(
    laser: &mut XrLaserHands,
    hand: HandSide,
    raw: (Vec3, Quat),
    head_orient: Quat,
) -> ((Vec3, Quat), (Vec3, Quat)) {
    let snapped = laser.snap_hand(hand, raw);
    let (c, o) = freeze_context_board(snapped.0, snapped.1, head_orient);
    ((c, o), snapped)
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
    // simple_controller: Context non-guaranteed (no second face button).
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
    Ok(())
}

fn ctrlc_set(running: Arc<AtomicBool>) -> Result<()> {
    let _ = running;
    Ok(())
}
