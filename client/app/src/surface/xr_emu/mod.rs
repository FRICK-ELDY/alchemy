//! XR emulator session: OpenXR-free XR path for Linux testers (x0121).
//!
//! Guarantees: no OpenXR loader; Desktop device shared (plan A); same
//! `XrFrameCore` logic as the real headset path; F8 uses PresentationGate.
//! Non-guarantees: HMD performance; conformance; script capture (→ x0122).

mod backend;
mod blit;
mod frame_slot;
mod handoff;
mod input;

pub use blit::EmuBlitPipeline;
pub use frame_slot::EmuFrameSlot;
pub use handoff::{EmuGpuHandoff, EmuGpuOffer};
pub use input::EmuInputState;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use glam::Mat4;

use crate::mesh::CpuMesh;
use crate::scene::{SceneGpu, SharedState};
use crate::spatial_lens::SpatialLensGpu;
use crate::surface::xr::backend::XrBackend;
use crate::surface::xr::core::XrFrameCore;
use crate::surface::xr::math::{projection_from_fov_angles_default, view_from_isometry};
use crate::surface::xr::sample::XrInputSample;
use crate::surface::xr::wgpu_overlays::XrOverlays;

use backend::EmuBackend;
use frame_slot::EmuFrameSlot as FrameSlot;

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
}

impl EmuShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            handoff: EmuGpuHandoff::new(),
            input: Arc::new(Mutex::new(EmuInputState::default())),
            frames: Mutex::new(None),
        })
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
    let mut mesh_epoch = 0u64;
    let overlays = XrOverlays::new(&offer.device, &offer.queue, offer.format)?;
    let mut spatial_lens_gpu = SpatialLensGpu::new(&offer.device, &offer.queue, offer.format)?;
    let mut frame_core = XrFrameCore::new(&shared);
    let mut backend = EmuBackend::new(Arc::clone(&emu.input));
    let mut sample = XrInputSample::default();

    shared.presentation.mark_xr_started();
    log::info!(
        "XR emulator READY — SceneGpu dual-eye + overlays ({eye_w}x{eye_h}); F8 toggles Desktop"
    );

    while running.load(Ordering::Relaxed) && !shared.presentation.exit_requested() {
        if frame_core.exit_requested {
            shared.presentation.request_exit();
            backend.request_exit();
            break;
        }

        frame_core.pre_frame(&shared);
        let vr_active = shared.presentation.vr_active();
        frame_core.apply_vr_active_edge(&shared, vr_active);
        backend.vr_active = vr_active;
        let dt = backend.dt_and_pace();

        if !backend.begin_frame(&mut sample) {
            break;
        }

        if !vr_active || !sample.should_render {
            frame_core.on_empty_compositor_frame(&shared, sample.should_render);
            backend.end_frame(false);
            continue;
        }

        let draw = frame_core.step(&sample, dt, &shared, None);

        if let Some(next) = shared.pending_mesh_if_newer(&mut mesh_epoch) {
            scene.replace_world_mesh(&next);
        }

        {
            let mut encoder =
                offer
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("emu-epoch-sync"),
                    });
            scene.sync_epoch_gpu(&mut encoder);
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
        let laser_draw = draw.laser_model;

        for (color, depth, eye) in eye_passes {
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
            scene.draw_world(
                &mut encoder,
                color,
                depth,
                view_world,
                proj,
                wgpu::LoadOp::Clear(WORLD_CLEAR),
                highlight,
            );

            for (hand, color_rgba) in [(0usize, PROXY_COLOR_LEFT), (1usize, PROXY_COLOR_RIGHT)] {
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
                spatial_lens_gpu.draw(&mut encoder, &offer.queue, color, depth, view_stage, proj);
            }
            if let Some(model) = laser_draw {
                overlays.draw_laser(&mut encoder, color, depth, view_proj_stage, model);
            }
            offer.queue.submit(Some(encoder.finish()));
            overlays.recycle_solid_scratch();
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
    }

    backend.request_exit();
    crate::laser_prefs::flush_blocking();
    Ok(())
}

fn install_ctrlc(running: Arc<AtomicBool>) -> Result<()> {
    // Match OpenXR session: ctrlc is owned elsewhere / non-guaranteed here.
    let _ = running;
    Ok(())
}
