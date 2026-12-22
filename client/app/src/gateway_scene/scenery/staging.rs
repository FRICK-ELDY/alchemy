//! Asynchronous CPU scenery preparation, generation-gated staging, and bounded chunked GPU upload
//! planning (`gateway_scene/scenery/`, s-985).
//!
//! Guarantees:
//! - Separates CPU preparation (background worker thread) from GPU application (main thread).
//! - Rejects late-arriving chunks from any prior [`GardenGeneration`] or non-`Active` lifecycle
//!   phase fail-closed via [`GardenHandoffController::active_generation`] and
//!   [`GardenHandoffController::try_commit_staged_resource`].
//! - Applies stages strictly in `SkyGradient -> DistantScenery -> Particles` order and caps
//!   per-frame GPU upload bytes at [`MAX_SCENERY_UPLOAD_BYTES_PER_FRAME`] and resident memory at
//!   [`MAX_SCENERY_RESIDENT_BYTES`].
//! - Drops all optional scenery immediately when `lightweight_display`, `reduced_motion`, room
//!   entry, logout, shutdown, or budget downgrade activates, keeping the minimal garden intact.
//!
//! Non-guarantees:
//! - Disk/network asset streaming or real-time backdrop blur.

#![forbid(unsafe_code)]

use std::sync::{mpsc, Arc};
use std::time::Instant;

use super::super::handoff::{GardenGeneration, GardenHandoffController};
use super::super::scene::GardenObject;
use super::assets::{
    BundledScenerySource, ParticleInstanceGpu, SceneryAssetSource, SkyGradientParams,
};
use super::frame::{GardenSceneryFrame, SceneryCommitToken};
use super::metrics::{evaluate_scenery_budget, BudgetVerdict, GardenPerfBudget, GardenPerfSample};
use super::quality::{
    GardenQualityPrefs, GardenSceneryMode, MAX_DISTANT_OBJECTS, MAX_PARTICLES,
    MAX_SCENERY_UPLOAD_BYTES_PER_FRAME,
};
use super::worker::PreparedSceneryChunk;

/// Conservative per-object GPU upload byte cost for distant scenery uniform slots (256B alignment).
pub const DISTANT_OBJECT_GPU_STRIDE_BYTES: usize = 256;

/// Per-particle GPU upload byte cost (`ParticleInstanceGpu` = 48 bytes).
pub const PARTICLE_GPU_STRIDE_BYTES: usize = std::mem::size_of::<ParticleInstanceGpu>();

/// Per-frame sky uniform upload size (`SkyGradientParams` = 48 bytes).
pub const SKY_UNIFORM_GPU_BYTES: usize = std::mem::size_of::<SkyGradientParams>();

/// Per-frame particle pass uniform upload size (`ParticlePassUniform` = 80 bytes).
pub const PARTICLE_PASS_UNIFORM_GPU_BYTES: usize =
    std::mem::size_of::<super::gpu::ParticlePassUniform>();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StageSlotState {
    NotStarted,
    Pending,
    Ready,
    Unavailable,
}

/// Single-owner controller for asynchronous optional garden scenery staging and quality switching.
pub struct GardenSceneryController {
    pub(super) source: Arc<dyn SceneryAssetSource>,
    started_at: Instant,
    pub(super) active_generation: Option<GardenGeneration>,
    mode: GardenSceneryMode,
    budget_downgraded: bool,
    pub(super) pending_rx: Option<mpsc::Receiver<PreparedSceneryChunk>>,
    gpu_needs_reset: bool,

    pub(super) sky_state: StageSlotState,
    pub(super) sky_params: SkyGradientParams,
    pub(super) sky_uploaded: bool,

    pub(super) distant_state: StageSlotState,
    pub(super) distant_objects: Vec<GardenObject>,
    pub(super) distant_uploaded_count: usize,

    pub(super) particles_state: StageSlotState,
    pub(super) particles: Vec<ParticleInstanceGpu>,
    pub(super) particles_uploaded_count: usize,

    peak_upload_bytes_per_frame: usize,
    pub(super) rejected_stale_chunks: usize,
}

impl Default for GardenSceneryController {
    fn default() -> Self {
        Self::new()
    }
}

impl GardenSceneryController {
    /// Create a controller backed by client-bundled optional scenery assets.
    pub fn new() -> Self {
        Self::with_source(Arc::new(BundledScenerySource))
    }

    /// Create a controller with a custom asset source (used by unit tests for missing/corrupt/delayed cases).
    pub fn with_source(source: Arc<dyn SceneryAssetSource>) -> Self {
        Self {
            source,
            started_at: Instant::now(),
            active_generation: None,
            mode: GardenSceneryMode::MinimalStatic,
            budget_downgraded: false,
            pending_rx: None,
            gpu_needs_reset: true,
            sky_state: StageSlotState::NotStarted,
            sky_params: SkyGradientParams::MINIMAL_STATIC,
            sky_uploaded: false,
            distant_state: StageSlotState::NotStarted,
            distant_objects: Vec::with_capacity(MAX_DISTANT_OBJECTS),
            distant_uploaded_count: 0,
            particles_state: StageSlotState::NotStarted,
            particles: Vec::with_capacity(MAX_PARTICLES),
            particles_uploaded_count: 0,
            peak_upload_bytes_per_frame: 0,
            rejected_stale_chunks: 0,
        }
    }

    /// Current resolved scenery mode.
    // テスト専用 (s-985): モード遷移・予算降格の検証テストで使用
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn mode(&self) -> GardenSceneryMode {
        self.mode
    }

    /// True if performance budget enforcement has downgraded scenery to minimal static mode.
    // テスト専用 (s-985): 予算超過フォールバックの検証テストで使用
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn is_budget_downgraded(&self) -> bool {
        self.budget_downgraded
    }

    /// Number of stale/non-active chunks rejected fail-closed so far.
    // テスト専用 (s-985): 世代不一致チャンク拒否の検証テストで使用
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn rejected_stale_chunks(&self) -> usize {
        self.rejected_stale_chunks
    }

    /// Highest per-frame GPU upload byte count scheduled so far.
    // テスト専用 (s-985): 1 フレーム転送上限の検証テストで使用
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub const fn peak_upload_bytes_per_frame(&self) -> usize {
        self.peak_upload_bytes_per_frame
    }

    /// Current resident scenery bytes across CPU-staged + GPU-committed buffers (unclamped).
    // テスト専用 (s-985): 常駐メモリ上限の検証テストで使用
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn resident_bytes(&self) -> usize {
        let sky = if self.sky_uploaded {
            SKY_UNIFORM_GPU_BYTES
        } else {
            0
        };
        let distant_cpu = self.distant_objects.len() * std::mem::size_of::<GardenObject>();
        let distant_gpu = self.distant_uploaded_count * DISTANT_OBJECT_GPU_STRIDE_BYTES;
        let part_cpu = self.particles.len() * PARTICLE_GPU_STRIDE_BYTES;
        let part_gpu = self.particles_uploaded_count * PARTICLE_GPU_STRIDE_BYTES;
        sky + distant_cpu + distant_gpu + part_cpu + part_gpu
    }

    /// Projected total resident bytes once all currently accepted stages finish GPU upload.
    pub(super) fn projected_resident_bytes(&self) -> usize {
        let sky = if matches!(self.sky_state, StageSlotState::Ready) {
            SKY_UNIFORM_GPU_BYTES
        } else {
            0
        };
        let distant = self.distant_objects.len()
            * (std::mem::size_of::<GardenObject>() + DISTANT_OBJECT_GPU_STRIDE_BYTES);
        let particles = self.particles.len() * (PARTICLE_GPU_STRIDE_BYTES * 2);
        sky + distant + particles
    }

    /// True when all available stages have finished both CPU preparation and GPU chunked upload.
    // テスト専用 (s-985): 段階適用完了の検証テストで使用
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_fully_staged(&self) -> bool {
        let sky_done = match self.sky_state {
            StageSlotState::Ready => self.sky_uploaded,
            StageSlotState::Unavailable => true,
            StageSlotState::NotStarted | StageSlotState::Pending => false,
        };
        let distant_done = match self.distant_state {
            StageSlotState::Ready => self.distant_uploaded_count >= self.distant_objects.len(),
            StageSlotState::Unavailable => true,
            StageSlotState::NotStarted | StageSlotState::Pending => false,
        };
        let particles_done = match self.particles_state {
            StageSlotState::Ready => self.particles_uploaded_count >= self.particles.len(),
            StageSlotState::Unavailable => true,
            StageSlotState::NotStarted | StageSlotState::Pending => false,
        };
        sky_done && distant_done && particles_done
    }

    /// Evaluate a measured performance sample against `budget`. If exceeded, drops optional scenery
    /// immediately and marks `budget_downgraded = true` so minimal static mode is maintained.
    // テスト専用 (s-985): 予算超過時の最小版降格・再評価テストで使用
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn enforce_budget(
        &mut self,
        sample: GardenPerfSample,
        budget: GardenPerfBudget,
    ) -> BudgetVerdict {
        let verdict = evaluate_scenery_budget(sample, budget);
        if verdict == BudgetVerdict::ExceededFallbackToMinimal {
            self.budget_downgraded = true;
            self.clear_staged_scenery();
            self.mode = GardenSceneryMode::MinimalStatic;
        }
        verdict
    }

    /// Clear any staged optional scenery immediately on handoff boundaries (Enter / Leave / Logout / Shutdown).
    pub fn on_handoff_clear(&mut self) {
        self.active_generation = None;
        self.pending_rx = None;
        self.clear_staged_scenery();
    }

    /// Advance async CPU staging reception, enforce generation & quality gates, and produce the
    /// bounded zero-copy [`GardenSceneryFrame`] for this render frame.
    pub fn tick_and_plan_frame(
        &mut self,
        handoff: &mut GardenHandoffController,
        prefs: GardenQualityPrefs,
        now: Instant,
    ) -> GardenSceneryFrame<'_> {
        let resolved_mode = prefs.resolve_mode(self.budget_downgraded);
        let active_gen = handoff.active_generation();
        let current_gen = handoff.generation();

        // Drain any pending chunks first so stale-generation or non-Active chunks are counted and dropped.
        self.drain_worker_chunks(handoff, resolved_mode);

        let Some(active_gen) = active_gen else {
            // Entering, InRoom, or ShuttingDown: drop staged optional scenery immediately.
            if self.active_generation.is_some() || self.has_any_staged_data() {
                self.on_handoff_clear();
            }
            self.mode = GardenSceneryMode::MinimalStatic;
            return GardenSceneryFrame::minimal_static(current_gen, self.gpu_needs_reset);
        };

        // If quality preferences collapse to MinimalStatic, clear optional scenery immediately.
        if resolved_mode == GardenSceneryMode::MinimalStatic {
            if self.mode != GardenSceneryMode::MinimalStatic || self.has_any_staged_data() {
                self.active_generation = None;
                self.pending_rx = None;
                self.clear_staged_scenery();
                self.mode = GardenSceneryMode::MinimalStatic;
            }
            return GardenSceneryFrame::minimal_static(active_gen, self.gpu_needs_reset);
        }

        // Enhanced mode on an Active generation: start background CPU preparation if generation changed.
        self.mode = GardenSceneryMode::Enhanced;
        if self.active_generation != Some(active_gen) {
            self.start_async_preparation(active_gen);
            // Poll once immediately in case a synchronous/fast worker already delivered chunks.
            self.drain_worker_chunks(handoff, resolved_mode);
        }

        let time_sec = now.saturating_duration_since(self.started_at).as_secs_f32();
        let reset_gpu = self.gpu_needs_reset;

        let mut remaining_budget = MAX_SCENERY_UPLOAD_BYTES_PER_FRAME;
        let mut upload_bytes_this_frame = 0usize;

        // Stage 1: SkyGradient (always applied before DistantScenery and Particles).
        // `sky.time_sec` advances every frame while sky is active, so `sync_frame` writes
        // `SKY_UNIFORM_GPU_BYTES` on every subsequent frame as well (and on GPU reset).
        let mut commit_sky = false;
        let mut sky_active_this_frame = self.sky_uploaded;
        if self.sky_state == StageSlotState::Ready
            && !self.sky_uploaded
            && remaining_budget >= SKY_UNIFORM_GPU_BYTES
        {
            commit_sky = true;
            sky_active_this_frame = true;
        }
        if (sky_active_this_frame || reset_gpu) && remaining_budget >= SKY_UNIFORM_GPU_BYTES {
            remaining_budget -= SKY_UNIFORM_GPU_BYTES;
            upload_bytes_this_frame += SKY_UNIFORM_GPU_BYTES;
        }
        let sky_stage_cleared =
            sky_active_this_frame || self.sky_state == StageSlotState::Unavailable;

        // If particles are already active on GPU, `sync_frame` writes `ParticlePassUniform`
        // every frame (`view_proj`, `time_sec`, `inv_aspect`); reserve its bytes up front.
        let mut particle_uniform_reserved = false;
        if self.particles_uploaded_count > 0 && remaining_budget >= PARTICLE_PASS_UNIFORM_GPU_BYTES
        {
            remaining_budget -= PARTICLE_PASS_UNIFORM_GPU_BYTES;
            upload_bytes_this_frame += PARTICLE_PASS_UNIFORM_GPU_BYTES;
            particle_uniform_reserved = true;
        }

        // Stage 2: DistantScenery (chunked strictly within remaining per-frame byte budget).
        let mut distant_upload_start = self.distant_uploaded_count;
        let mut distant_upload_end = self.distant_uploaded_count;
        if sky_stage_cleared
            && self.distant_state == StageSlotState::Ready
            && self.distant_uploaded_count < self.distant_objects.len()
        {
            let max_items = remaining_budget / DISTANT_OBJECT_GPU_STRIDE_BYTES;
            if max_items > 0 {
                let remaining_items = self.distant_objects.len() - self.distant_uploaded_count;
                let batch = remaining_items.min(max_items);
                distant_upload_start = self.distant_uploaded_count;
                distant_upload_end = distant_upload_start + batch;
                let bytes = batch * DISTANT_OBJECT_GPU_STRIDE_BYTES;
                remaining_budget -= bytes;
                upload_bytes_this_frame += bytes;
            }
        }
        let distant_stage_cleared = sky_stage_cleared
            && (self.distant_state == StageSlotState::Unavailable
                || (self.distant_state == StageSlotState::Ready
                    && distant_upload_end >= self.distant_objects.len()));

        // Stage 3: Particles (chunked strictly within remaining per-frame byte budget,
        // including `ParticlePassUniform` on the first particle chunk).
        let mut particles_upload_start = self.particles_uploaded_count;
        let mut particles_upload_end = self.particles_uploaded_count;
        if distant_stage_cleared
            && self.particles_state == StageSlotState::Ready
            && self.particles_uploaded_count < self.particles.len()
        {
            let instance_budget = if particle_uniform_reserved {
                remaining_budget
            } else {
                remaining_budget.saturating_sub(PARTICLE_PASS_UNIFORM_GPU_BYTES)
            };
            let max_items = instance_budget / PARTICLE_GPU_STRIDE_BYTES;
            if max_items > 0 {
                let remaining_items = self.particles.len() - self.particles_uploaded_count;
                let batch = remaining_items.min(max_items);
                particles_upload_start = self.particles_uploaded_count;
                particles_upload_end = particles_upload_start + batch;
                let uniform_bytes = if particle_uniform_reserved {
                    0
                } else {
                    PARTICLE_PASS_UNIFORM_GPU_BYTES
                };
                let bytes = batch * PARTICLE_GPU_STRIDE_BYTES + uniform_bytes;
                upload_bytes_this_frame += bytes;
            }
        }

        let mut sky = if sky_active_this_frame {
            self.sky_params
        } else {
            SkyGradientParams::MINIMAL_STATIC
        };
        if sky_active_this_frame {
            sky.time_sec = time_sec;
        }

        let commit_token = SceneryCommitToken {
            generation: active_gen,
            mode: GardenSceneryMode::Enhanced,
            clear_gpu_reset: reset_gpu,
            commit_sky,
            new_distant_uploaded_count: distant_upload_end,
            new_particles_uploaded_count: particles_upload_end,
            upload_bytes_this_frame,
        };

        GardenSceneryFrame {
            generation: active_gen,
            mode: GardenSceneryMode::Enhanced,
            sky,
            time_sec,
            reset_gpu_scenery: reset_gpu,
            distant_upload_start,
            distant_upload: &self.distant_objects[distant_upload_start..distant_upload_end],
            distant_draw_count: distant_upload_end,
            particles_upload_start,
            particles_upload: &self.particles[particles_upload_start..particles_upload_end],
            particle_draw_count: particles_upload_end,
            upload_bytes_this_frame,
            commit_token,
        }
    }

    /// Commit staged GPU upload progress ONLY after `GatewaySceneGpu::draw` actually executed.
    ///
    /// If a frame was skipped (suspended viewport, `get_current_texture` error, `gpu.is_none()`,
    /// or non-garden path), the caller must NOT invoke this method so pending chunks and
    /// `reset_gpu_scenery` are retried intact on the next rendered garden frame.
    pub fn commit_gpu_applied(&mut self, token: SceneryCommitToken) {
        if token.clear_gpu_reset {
            self.gpu_needs_reset = false;
        }
        if token.mode != GardenSceneryMode::Enhanced
            || self.mode != GardenSceneryMode::Enhanced
            || self.active_generation != Some(token.generation)
        {
            return;
        }
        if token.commit_sky && self.sky_state == StageSlotState::Ready {
            self.sky_uploaded = true;
        }
        if self.distant_state == StageSlotState::Ready {
            self.distant_uploaded_count = token
                .new_distant_uploaded_count
                .min(self.distant_objects.len())
                .max(self.distant_uploaded_count);
        }
        if self.particles_state == StageSlotState::Ready {
            self.particles_uploaded_count = token
                .new_particles_uploaded_count
                .min(self.particles.len())
                .max(self.particles_uploaded_count);
        }
        if token.upload_bytes_this_frame > self.peak_upload_bytes_per_frame {
            self.peak_upload_bytes_per_frame = token.upload_bytes_this_frame;
        }
    }

    pub(super) fn clear_staged_scenery(&mut self) {
        self.sky_state = StageSlotState::NotStarted;
        self.sky_params = SkyGradientParams::MINIMAL_STATIC;
        self.sky_uploaded = false;
        self.distant_state = StageSlotState::NotStarted;
        self.distant_objects.clear();
        self.distant_uploaded_count = 0;
        self.particles_state = StageSlotState::NotStarted;
        self.particles.clear();
        self.particles_uploaded_count = 0;
        self.gpu_needs_reset = true;
    }

    fn has_any_staged_data(&self) -> bool {
        self.sky_uploaded
            || !self.distant_objects.is_empty()
            || !self.particles.is_empty()
            || self.pending_rx.is_some()
    }
}
