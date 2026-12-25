//! Headless `wgpu` rendering regression tests for `gateway_scene` (Alchemy Garden: dawn sky,
//! bundled simple shapes, bridge completion visual delta, and hidden-phase 0-draw gate; s-1095).

#![forbid(unsafe_code)]

use crate::gateway_scene::{
    GardenCameraSpec, GardenFrameInput, GardenGeneration, GardenLifecyclePhase,
    GardenRenderOutcome, GardenSceneryFrame, GardenTouchPhase, GardenVisibilityInput,
    GardenVisualState, GatewaySceneRenderer,
};

use super::harness::{HeadlessGpu, DEFAULT_HEIGHT, DEFAULT_WIDTH, OFFSCREEN_FORMAT};

fn sample_garden_input(
    phase: GardenLifecyclePhase,
    in_room: bool,
    touch_phase: GardenTouchPhase,
) -> GardenFrameInput {
    GardenFrameInput {
        phase,
        generation: GardenGeneration(1),
        visibility: GardenVisibilityInput {
            session_enter_active: false,
            in_room,
            pending_room_bind: false,
        },
        camera: GardenCameraSpec::Overview {
            focus_ndc_offset: [0.0, 0.0],
        },
        visual: GardenVisualState {
            phase: touch_phase,
            ..GardenVisualState::default()
        },
    }
}

#[test]
fn gateway_scene_renders_non_black_multi_tone_garden_and_bridge_delta() -> Result<(), String> {
    let gpu = HeadlessGpu::new()?;
    let mut renderer = pollster::block_on(GatewaySceneRenderer::new(&gpu.device, OFFSCREEN_FORMAT));
    assert!(
        renderer.is_ready(),
        "GatewaySceneRenderer must initialize cleanly on headless wgpu adapter"
    );

    let scenery = GardenSceneryFrame::minimal_static(GardenGeneration(1), false);
    let aspect = (DEFAULT_WIDTH as f32) / (DEFAULT_HEIGHT as f32);

    // 1. Initial untouched garden state.
    let target_idle = gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    let mut encoder_idle = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("headless-garden-idle"),
        });
    let outcome_idle = renderer.render_if_visible(
        &gpu.queue,
        &mut encoder_idle,
        &target_idle.color_view,
        &target_idle.depth_view,
        aspect,
        sample_garden_input(GardenLifecyclePhase::Active, false, GardenTouchPhase::Idle),
        &scenery,
    );
    match outcome_idle {
        GardenRenderOutcome::Drawn { draw_calls } => {
            assert!(
                draw_calls >= 2,
                "expected sky + simple-shape draw calls, got {draw_calls}"
            );
        }
        other => {
            return Err(format!(
                "expected Drawn outcome for active garden, got {other:?}"
            ));
        }
    }
    let img_idle = gpu.submit_and_readback_rgba8(encoder_idle, &target_idle)?;
    assert!(
        img_idle.non_black_count() > (DEFAULT_WIDTH * DEFAULT_HEIGHT / 2) as usize,
        "expected full-frame dawn sky + garden meshes, non_black={}",
        img_idle.non_black_count()
    );

    // Verify the frame is not a flat single-color fill (sky gradient + islands/crystal).
    let first_px = img_idle.pixel(0, 0);
    let varying = img_idle.pixels_differing_from([first_px[0], first_px[1], first_px[2]], 8);
    assert!(
        varying > 500,
        "expected multi-tone garden scene (sky + meshes), got only {varying} varying pixels"
    );

    // 2. Completed bridge state must produce a measurable visual delta.
    let target_done = gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    let mut encoder_done = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("headless-garden-bridge-complete"),
        });
    let outcome_done = renderer.render_if_visible(
        &gpu.queue,
        &mut encoder_done,
        &target_done.color_view,
        &target_done.depth_view,
        aspect,
        sample_garden_input(
            GardenLifecyclePhase::Active,
            false,
            GardenTouchPhase::BridgeComplete,
        ),
        &scenery,
    );
    assert!(
        matches!(outcome_done, GardenRenderOutcome::Drawn { draw_calls } if draw_calls >= 2),
        "expected Drawn outcome for bridge-complete garden, got {outcome_done:?}"
    );
    let img_done = gpu.submit_and_readback_rgba8(encoder_done, &target_done)?;
    let delta = img_idle.diff_pixels(&img_done, 6);
    assert!(
        delta > 20,
        "expected visible pixel delta between Idle and BridgeComplete garden states, got {delta}"
    );

    // 3. Hidden / InRoom phase must emit 0 draw calls.
    let target_hidden = gpu.create_target(DEFAULT_WIDTH, DEFAULT_HEIGHT);
    let mut encoder_hidden = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("headless-garden-hidden"),
        });
    let outcome_hidden = renderer.render_if_visible(
        &gpu.queue,
        &mut encoder_hidden,
        &target_hidden.color_view,
        &target_hidden.depth_view,
        aspect,
        sample_garden_input(GardenLifecyclePhase::InRoom, true, GardenTouchPhase::Idle),
        &scenery,
    );
    assert_eq!(
        outcome_hidden,
        GardenRenderOutcome::SkippedHidden,
        "InRoom garden must skip rendering (0 draw calls)"
    );
    Ok(())
}
