//! Source-contract tests for shared frame-start GPU sync (s-1215).
//!
//! GPU-backed material / light / Dual-AST application is covered by
//! `headless_gpu_tests::frame_sync_tests`.

#[test]
fn desktop_xr_and_emulator_call_shared_sync_frame_start() {
    let desktop = include_str!("../../../surface/desktop/gpu/renderer.rs");
    let xr = include_str!("../../../surface/xr/wgpu_session/render.rs");
    let emu = include_str!("../../../surface/xr_emu/mod.rs");
    assert!(
        desktop.contains("sync_frame_start"),
        "Desktop renderer must call SceneGpu::sync_frame_start"
    );
    assert!(
        xr.contains("sync_frame_start"),
        "OpenXR stereo path must call SceneGpu::sync_frame_start"
    );
    assert!(
        emu.contains("sync_frame_start"),
        "XR emulator must call SceneGpu::sync_frame_start"
    );
}

#[test]
fn xr_swapchain_release_does_not_wait_for_gpu_idle() {
    let src = include_str!("../../../surface/xr/wgpu_session/loop_run.rs");
    assert!(
        !src.contains("Maintain::Wait"),
        "OpenXR swapchain release must not CPU-wait for GPU idle (s-1215)"
    );
    let Some(stereo) = src.find("render_stereo_frame(") else {
        panic!("render_stereo_frame call");
    };
    let Some(release) = src.find("release.release()?") else {
        panic!("swapchain release");
    };
    assert!(
        stereo < release,
        "swapchain release must follow stereo submits on the same queue"
    );
}
