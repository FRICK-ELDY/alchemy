//! XR emulator session: OpenXR-free XR path for Linux testers (x0121 / x0122).
//!
//! Guarantees: no OpenXR loader; Desktop device shared (plan A); same
//! `XrFrameCore` logic as the real headset path; F8 uses PresentationGate;
//! JSONL script + fixed dt → deterministic input series; capture PNG; synthetic
//! presence can drive x0053 auto when the script includes `presence` events.
//! Non-guarantees: HMD performance; conformance; E2E network determinism.

mod backend;
mod blit;
mod capture;
mod frame_slot;
mod handoff;
mod input;
mod script;

pub use blit::EmuBlitPipeline;
pub use frame_slot::EmuFrameSlot;
pub use handoff::{EmuGpuHandoff, EmuGpuOffer};
pub use input::EmuInputState;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use glam::Mat4;

use crate::dual_editor::{DualEditorRenderer, PoseSource};
use crate::mesh::CpuMesh;
use crate::scene::{SceneGpu, SharedState};
use crate::spatial_lens::{FrameViewPair, SpatialLensGpu};
use crate::surface::hotswitch::{HotswitchConfig, HotswitchController};
use crate::surface::xr::backend::XrBackend;
use crate::surface::xr::core::XrFrameCore;
use crate::surface::xr::math::{projection_from_fov_angles_default, view_from_isometry};
use crate::surface::xr::sample::XrInputSample;
use crate::surface::xr::wgpu_overlays::XrOverlays;

use backend::EmuBackend;
use frame_slot::EmuFrameSlot as FrameSlot;
use script::ScriptPlayer;

const WORLD_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.12,
    b: 0.16,
    a: 1.0,
};
const PROXY_COLOR_LEFT: [f32; 4] = [0.2, 0.85, 0.35, 1.0];
const PROXY_COLOR_RIGHT: [f32; 4] = [0.95, 0.45, 0.2, 1.0];

/// Shared Desktop ↔ XR-emulator state.
pub struct EmuShared {
    pub handoff: EmuGpuHandoff,
    pub input: Arc<Mutex<EmuInputState>>,
    pub frames: Mutex<Option<Arc<EmuFrameSlot>>>,
    /// When true, Desktop must not forward keyboard/mouse into `input` (script owns it).
    pub script_active: AtomicBool,
    /// Capture tags queued by F9 / script (`dash_open`, `f9`, …).
    pub capture_requests: Mutex<Vec<String>>,
}

impl EmuShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            handoff: EmuGpuHandoff::new(),
            input: Arc::new(Mutex::new(EmuInputState::default())),
            frames: Mutex::new(None),
            script_active: AtomicBool::new(false),
            capture_requests: Mutex::new(Vec::new()),
        })
    }

    pub fn request_capture(&self, tag: impl Into<String>) {
        if let Ok(mut q) = self.capture_requests.lock() {
            q.push(tag.into());
        }
    }

    fn take_capture_requests(&self) -> Vec<String> {
        self.capture_requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }
}

fn parse_eye_size() -> (u32, u32) {
    const DEFAULT: (u32, u32) = (960, 1080);
    let Ok(raw) = std::env::var("ALCHEMY_XR_EMU_EYE") else {
        return DEFAULT;
    };
    let Some((w, h)) = raw.split_once('x').or_else(|| raw.split_once('X')) else {
        log::warn!(
            "ALCHEMY_XR_EMU_EYE={raw:?} invalid; using {}x{}",
            DEFAULT.0,
            DEFAULT.1
        );
        return DEFAULT;
    };
    match (w.trim().parse::<u32>(), h.trim().parse::<u32>()) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => (w, h),
        _ => {
            log::warn!(
                "ALCHEMY_XR_EMU_EYE={raw:?} invalid; using {}x{}",
                DEFAULT.0,
                DEFAULT.1
            );
            DEFAULT
        }
    }
}

/// XR-emulator session loop (runs on `xr-session` thread).
pub fn run(mesh: CpuMesh, shared: Arc<SharedState>, emu: Arc<EmuShared>) -> Result<()> {
    let running = Arc::new(AtomicBool::new(true));
    let _ = install_ctrlc(Arc::clone(&running));

    let mut script = ScriptPlayer::from_env().context("load ALCHEMY_XR_EMU_SCRIPT")?;
    if script.is_some() {
        emu.script_active.store(true, Ordering::SeqCst);
    }
    let capture_dir = capture::capture_dir_from_env();
    if script.is_some() && capture_dir.is_none() {
        log::warn!(
            "xr-emu: script loaded but ALCHEMY_XR_EMU_CAPTURE_DIR unset — capture lines will be skipped"
        );
    }

    let clock_origin = Instant::now();
    let mut hotswitch = if script.as_ref().is_some_and(|s| s.has_presence_events()) {
        // Enable x0053 auto path for synthetic presence (seed "HMD on" so grace won't suppress).
        shared.presentation.set_hotswitch_auto(true);
        let mut ctrl = HotswitchController::new(true, HotswitchConfig::default());
        ctrl.on_presence(true, clock_origin);
        Some(ctrl)
    } else {
        None
    };

    let offer = emu
        .handoff
        .wait_or_exit(&shared)
        .context("wait Desktop GPU handoff")?;
    let (eye_w, eye_h) = parse_eye_size();
    let frames = Arc::new(FrameSlot::new(
        &offer.device,
        offer.format,
        eye_w,
        eye_h,
        3,
    )?);
    if let Ok(mut slot) = emu.frames.lock() {
        *slot = Some(Arc::clone(&frames));
    }

    let mut scene = SceneGpu::from_device(
        offer.device.clone(),
        offer.queue.clone(),
        offer.format,
        &mesh,
        Arc::clone(&shared),
    )?;
    let mut gateway_scene = pollster::block_on(crate::gateway_scene::GatewaySceneRenderer::new(
        &offer.device,
        offer.format,
    ));
    let mut mesh_epoch = 0u64;
    let mut overlays = XrOverlays::new(&offer.device, &offer.queue, offer.format)?;
    let mut spatial_lens_gpu = SpatialLensGpu::new(&offer.device, &offer.queue, offer.format)?;
    let (msdf_view, msdf_samp) = spatial_lens_gpu.msdf_atlas();
    let mut dual_editor =
        DualEditorRenderer::new(&offer.device, offer.format, msdf_view, msdf_samp);
    let mut frame_core = XrFrameCore::new(&shared);
    let mut backend = EmuBackend::new(Arc::clone(&emu.input));
    backend.set_script_clock(script.is_some());
    let mut sample = XrInputSample::default();

    shared.presentation.mark_xr_started();
    log::info!(
        "XR emulator READY — SceneGpu dual-eye + overlays ({eye_w}x{eye_h}); F8 toggles Desktop; F9 captures"
    );

    while running.load(Ordering::Relaxed) && !shared.presentation.exit_requested() {
        if frame_core.exit_requested {
            shared.presentation.request_exit();
            backend.request_exit();
            break;
        }

        frame_core.pre_frame(&shared);
        let dt = backend.dt_and_pace();

        let mut frame_captures = Vec::new();
        if let Some(player) = script.as_mut() {
            if let Ok(mut state) = emu.input.lock() {
                let effects = player.tick(&mut state, dt);
                frame_captures.extend(effects.captures);
                if let (Some(ctrl), Some(present)) = (hotswitch.as_mut(), effects.presence) {
                    let at = Duration::from_secs_f64(effects.at_ms.max(0.0) / 1000.0);
                    ctrl.on_presence(present, clock_origin + at);
                }
            }
            if player.finished() && emu.script_active.load(Ordering::SeqCst) {
                emu.script_active.store(false, Ordering::SeqCst);
                log::info!("xr-emu: script finished — interactive emu input re-enabled");
            }
        }
        if let Some(ctrl) = hotswitch.as_mut() {
            let now = if let Some(player) = script.as_ref() {
                clock_origin + Duration::from_secs_f64(player.virtual_ms() / 1000.0)
            } else {
                Instant::now()
            };
            ctrl.tick(&shared.presentation, now);
        }

        let vr_active = shared.presentation.vr_active();
        frame_core.apply_vr_active_edge(&shared, vr_active);
        backend.vr_active = vr_active;

        if !backend.begin_frame(&mut sample) {
            break;
        }

        if !vr_active || !sample.should_render {
            frame_core.on_empty_compositor_frame(&shared, sample.should_render);
            backend.end_frame(false);
            frame_captures.extend(emu.take_capture_requests());
            flush_captures(
                &offer.device,
                &offer.queue,
                &frames,
                offer.format,
                capture_dir.as_deref(),
                &frame_captures,
            );
            continue;
        }

        let draw = frame_core.step(&sample, dt, &shared, None);

        if let Some(next) = shared.pending_mesh_if_newer(&mut mesh_epoch) {
            scene.apply_world_mesh_state(&next);
        }

        let scene_snap = shared.scene_store.load();
        let display_snap = shared.epoch.display_frame_snapshot();
        let frame_pair = FrameViewPair::new(display_snap.clone(), scene_snap.clone());

        {
            let mut encoder =
                offer
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("emu-epoch-sync"),
                    });
            scene.sync_frame_start(&mut encoder, &frame_pair);
            offer.queue.submit(Some(encoder.finish()));
        }

        if draw.draw_ui_panels && !frame_core.ui_upload_headers.is_empty() {
            let dash_dirty = frame_core.dash_pack.tier2_dash.take_dirty();
            let boards_dirty = frame_core.dash_pack.tier2_boards.take_dirty();
            spatial_lens_gpu.upload_tier2_dirty(
                &offer.queue,
                &dash_dirty,
                crate::spatial_lens::Tier2GpuSlot::Dash,
            );
            spatial_lens_gpu.upload_tier2_dirty(
                &offer.queue,
                &boards_dirty,
                crate::spatial_lens::Tier2GpuSlot::Boards,
            );
            spatial_lens_gpu.upload(
                &offer.device,
                &offer.queue,
                &frame_core.ui_upload_headers,
                &frame_core.ui_upload_prims,
            );
        }

        let write = frames.begin_write();
        let eye_passes = [
            (write.left_color, write.left_depth, &sample.eyes[0]),
            (write.right_color, write.right_depth, &sample.eyes[1]),
        ];

        let floor_model = draw.floor_model;
        let highlight = draw.highlight;
        {
            dual_editor.sync_and_upload_with_interaction(
                &offer.device,
                &offer.queue,
                &scene_snap,
                PoseSource::Shared {
                    shared: &shared,
                    display: display_snap.as_deref(),
                },
                Some(&frame_core.dual_editor),
            );
        }
        let has_gizmo = draw
            .gizmo_mesh
            .as_ref()
            .is_some_and(|m| overlays.prepare_gizmo(m));
        let prepared_lasers =
            overlays.prepare_lasers(&draw.laser_beams, crate::surface::xr::input::LASER_RADIUS);

        let (release_garden, shutdown_garden) = frame_core.take_garden_gpu_ops();
        if shutdown_garden {
            gateway_scene.shutdown();
        } else if release_garden {
            gateway_scene.release_transient_resources();
        }
        let eye_aspect = (eye_w as f32) / (eye_h.max(1) as f32);
        let mut drew_garden_any = false;
        let scenery_commit = {
            let scenery_frame = frame_core.garden_scenery.tick_and_plan_frame(
                &mut frame_core.garden_handoff,
                draw.garden_quality_prefs,
                std::time::Instant::now(),
            );
            let commit_token = scenery_frame.commit_token;

            for (eye_idx, (color, depth, eye)) in eye_passes.into_iter().enumerate() {
                let (pos, ori) = eye.pose;
                let view_stage = view_from_isometry(pos, ori);
                let proj = projection_from_fov_angles_default(eye.fov);
                let view_world = view_stage * floor_model;
                let view_proj_stage = proj * view_stage;

                let mut encoder =
                    offer
                        .device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("emu-wgpu-eye"),
                        });
                let drew_garden = matches!(
                    gateway_scene.render_stereo_eye_if_visible(
                        &offer.queue,
                        &mut encoder,
                        color,
                        depth,
                        view_stage,
                        proj,
                        eye_aspect,
                        draw.garden_frame,
                        &scenery_frame,
                        eye_idx == 0,
                    ),
                    crate::gateway_scene::GardenRenderOutcome::Drawn { .. }
                );
                drew_garden_any |= drew_garden;
                if !drew_garden {
                    scene.set_render_target_size(eye_w, eye_h);
                    scene.draw_world(
                        &mut encoder,
                        color,
                        depth,
                        view_world,
                        proj,
                        wgpu::LoadOp::Clear(WORLD_CLEAR),
                        highlight,
                    );
                    dual_editor.draw(&mut encoder, &offer.queue, color, depth, view_world, proj);
                    if has_gizmo {
                        overlays.draw_gizmo(&mut encoder, color, depth, proj * view_world);
                    }
                }

                for (hand, color_rgba) in [(0usize, PROXY_COLOR_LEFT), (1usize, PROXY_COLOR_RIGHT)]
                {
                    if let Some((apos, aori)) = sample.aim[hand] {
                        let model = Mat4::from_scale_rotation_translation(
                            glam::Vec3::new(0.04, 0.04, 0.08),
                            aori,
                            apos,
                        );
                        overlays.draw_solid(
                            &mut encoder,
                            color,
                            depth,
                            view_proj_stage,
                            model,
                            color_rgba,
                        );
                    }
                }

                if draw.draw_ui_panels && !frame_core.ui_upload_headers.is_empty() {
                    spatial_lens_gpu.draw(
                        &mut encoder,
                        &offer.queue,
                        color,
                        depth,
                        view_stage,
                        proj,
                    );
                }
                for prepared in prepared_lasers.iter().copied().flatten() {
                    overlays.draw_prepared_laser(
                        &mut encoder,
                        color,
                        depth,
                        view_proj_stage,
                        prepared,
                    );
                }
                offer.queue.submit(Some(encoder.finish()));
                overlays.recycle_solid_scratch();
            }
            commit_token
        };
        if drew_garden_any {
            frame_core.garden_scenery.commit_gpu_applied(scenery_commit);
        }

        {
            let mut encoder =
                offer
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("emu-sbs-pack"),
                    });
            frames.copy_eyes_to_sbs(&mut encoder, write.idx);
            offer.queue.submit(Some(encoder.finish()));
        }
        // Publish only after SBS submit so Desktop never samples an in-flight copy.
        frames.publish(write.idx);
        backend.end_frame(true);

        frame_captures.extend(emu.take_capture_requests());
        flush_captures(
            &offer.device,
            &offer.queue,
            &frames,
            offer.format,
            capture_dir.as_deref(),
            &frame_captures,
        );
    }

    backend.request_exit();
    crate::prefs::laser::flush_blocking();
    Ok(())
}

fn flush_captures(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    frames: &FrameSlot,
    format: wgpu::TextureFormat,
    capture_dir: Option<&std::path::Path>,
    tags: &[String],
) {
    if tags.is_empty() {
        return;
    }
    let Some(dir) = capture_dir else {
        log::warn!("xr-emu: capture {tags:?} skipped (set ALCHEMY_XR_EMU_CAPTURE_DIR)");
        return;
    };
    let Some((left, right)) = frames.latest_eye_textures() else {
        log::warn!("xr-emu: capture requested but no published frame yet");
        return;
    };
    let (ew, eh) = frames.eye_size();
    for tag in tags {
        let eyes = capture::EyeCapture {
            device,
            queue,
            left,
            right,
            eye_w: ew,
            eye_h: eh,
            format,
        };
        if let Err(err) = capture::capture_eyes_to_dir(eyes, dir, tag) {
            log::warn!("xr-emu: capture {tag:?} failed: {err:#}");
        }
    }
}

fn install_ctrlc(running: Arc<AtomicBool>) -> Result<()> {
    // Match OpenXR session: ctrlc is owned elsewhere / non-guaranteed here.
    let _ = running;
    Ok(())
}
