//! Zero-copy per-frame scenery slice, commit token, and chunked GPU upload plan (`gateway_scene/scenery/`, s-985).
//!
//! Guarantees:
//! - Borrows staged distant objects and particles directly from pre-allocated staging buffers
//!   with zero per-frame heap allocations.
//! - Separates upload planning from upload commitment via [`SceneryCommitToken`], so skipped or
//!   failed render frames (`viewport.suspended`, `get_current_texture` error, `gpu.is_none()`)
//!   never advance staged counters or lose `reset_gpu_scenery`.

#![forbid(unsafe_code)]

use super::super::handoff::GardenGeneration;
use super::super::scene::GardenObject;
use super::assets::{ParticleInstanceGpu, SkyGradientParams};
use super::quality::GardenSceneryMode;

/// Commit token produced by `GardenSceneryController::tick_and_plan_frame` and passed back to
/// `GardenSceneryController::commit_gpu_applied` only after `GatewaySceneGpu::draw` executes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneryCommitToken {
    pub(super) generation: GardenGeneration,
    pub(super) mode: GardenSceneryMode,
    pub(super) clear_gpu_reset: bool,
    pub(super) commit_sky: bool,
    pub(super) new_distant_uploaded_count: usize,
    pub(super) new_particles_uploaded_count: usize,
    pub(super) upload_bytes_this_frame: usize,
}

/// Zero-copy per-frame scenery slice and chunked upload plan passed into `GatewaySceneRenderer`.
#[derive(Clone, Copy, Debug)]
pub struct GardenSceneryFrame<'a> {
    pub generation: GardenGeneration,
    pub mode: GardenSceneryMode,
    pub sky: SkyGradientParams,
    pub time_sec: f32,
    pub reset_gpu_scenery: bool,
    pub distant_upload_start: usize,
    pub distant_upload: &'a [GardenObject],
    pub distant_draw_count: usize,
    pub particles_upload_start: usize,
    pub particles_upload: &'a [ParticleInstanceGpu],
    pub particle_draw_count: usize,
    // テスト専用 (s-985): 毎フレーム転送上限の検証ハーネスから参照
    #[cfg_attr(not(test), allow(dead_code))]
    pub upload_bytes_this_frame: usize,
    pub commit_token: SceneryCommitToken,
}

impl GardenSceneryFrame<'static> {
    /// Minimal static frame with zero optional scenery and zero GPU uploads.
    pub const fn minimal_static(generation: GardenGeneration, reset_gpu_scenery: bool) -> Self {
        Self {
            generation,
            mode: GardenSceneryMode::MinimalStatic,
            sky: SkyGradientParams::MINIMAL_STATIC,
            time_sec: 0.0,
            reset_gpu_scenery,
            distant_upload_start: 0,
            distant_upload: &[],
            distant_draw_count: 0,
            particles_upload_start: 0,
            particles_upload: &[],
            particle_draw_count: 0,
            upload_bytes_this_frame: 0,
            commit_token: SceneryCommitToken {
                generation,
                mode: GardenSceneryMode::MinimalStatic,
                clear_gpu_reset: reset_gpu_scenery,
                commit_sky: false,
                new_distant_uploaded_count: 0,
                new_particles_uploaded_count: 0,
                upload_bytes_this_frame: 0,
            },
        }
    }
}
