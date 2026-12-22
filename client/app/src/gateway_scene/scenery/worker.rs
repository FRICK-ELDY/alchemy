//! Background CPU preparation worker and chunk drain/commit logic for optional garden scenery
//! (`gateway_scene/scenery/`, s-985).
//!
//! Guarantees:
//! - Runs CPU preparation strictly off the render thread in `SkyGradient -> DistantScenery -> Particles` order.
//! - Tags every emitted chunk with the originating [`GardenGeneration`] so late arrivals are
//!   rejected fail-closed on the main thread.
//! - Enforces [`MAX_SCENERY_RESIDENT_BYTES`] before committing any slot in [`GardenHandoffController`].
//!
//! Non-guarantees:
//! - GPU resource creation or render-pass encoding (see `scenery/gpu.rs`).

#![forbid(unsafe_code)]

use std::sync::{mpsc, Arc};

use super::super::handoff::{GardenGeneration, GardenHandoffController};
use super::assets::{validate_stage_data, SceneryAssetSource, SceneryStageData};
use super::quality::{
    GardenSceneryMode, SceneryStage, MAX_DISTANT_OBJECTS, MAX_PARTICLES, MAX_SCENERY_RESIDENT_BYTES,
};
use super::staging::{
    GardenSceneryController, StageSlotState, DISTANT_OBJECT_GPU_STRIDE_BYTES,
    PARTICLE_GPU_STRIDE_BYTES,
};

/// Result sent from the background CPU preparation worker to the main thread.
pub(super) struct PreparedSceneryChunk {
    pub(super) generation: GardenGeneration,
    pub(super) stage: SceneryStage,
    pub(super) payload: Option<SceneryStageData>,
}

/// Spawn a detached background thread that prepares optional scenery stages in strict order.
fn spawn_scenery_prep_worker(
    source: Arc<dyn SceneryAssetSource>,
    generation: GardenGeneration,
) -> std::io::Result<mpsc::Receiver<PreparedSceneryChunk>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("garden-scenery-prep".into())
        .spawn(move || {
            for stage in SceneryStage::ORDERED {
                let payload = source
                    .load_stage(stage)
                    .and_then(|raw| validate_stage_data(stage, raw));
                if tx
                    .send(PreparedSceneryChunk {
                        generation,
                        stage,
                        payload,
                    })
                    .is_err()
                {
                    break;
                }
            }
        })?;
    Ok(rx)
}

impl GardenSceneryController {
    pub(super) fn start_async_preparation(&mut self, generation: GardenGeneration) {
        self.clear_staged_scenery();
        self.active_generation = Some(generation);
        self.sky_state = StageSlotState::Pending;
        self.distant_state = StageSlotState::Pending;
        self.particles_state = StageSlotState::Pending;

        match spawn_scenery_prep_worker(Arc::clone(&self.source), generation) {
            Ok(rx) => {
                self.pending_rx = Some(rx);
            }
            Err(err) => {
                log::warn!(
                    "gateway_scene scenery worker spawn failed; staying on minimal garden: {err}"
                );
                self.sky_state = StageSlotState::Unavailable;
                self.distant_state = StageSlotState::Unavailable;
                self.particles_state = StageSlotState::Unavailable;
                self.pending_rx = None;
            }
        }
    }

    pub(super) fn drain_worker_chunks(
        &mut self,
        handoff: &mut GardenHandoffController,
        resolved_mode: GardenSceneryMode,
    ) {
        let Some(rx) = self.pending_rx.take() else {
            return;
        };
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(chunk) => {
                    self.apply_worker_chunk(handoff, resolved_mode, chunk);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if !disconnected {
            self.pending_rx = Some(rx);
        } else {
            // Any stage still Pending after worker disconnect degrades cleanly to Unavailable.
            if self.sky_state == StageSlotState::Pending {
                self.sky_state = StageSlotState::Unavailable;
            }
            if self.distant_state == StageSlotState::Pending {
                self.distant_state = StageSlotState::Unavailable;
            }
            if self.particles_state == StageSlotState::Pending {
                self.particles_state = StageSlotState::Unavailable;
            }
        }
    }

    fn apply_worker_chunk(
        &mut self,
        handoff: &mut GardenHandoffController,
        resolved_mode: GardenSceneryMode,
        chunk: PreparedSceneryChunk,
    ) {
        if resolved_mode != GardenSceneryMode::Enhanced
            || self.active_generation != Some(chunk.generation)
            || handoff.active_generation() != Some(chunk.generation)
        {
            self.rejected_stale_chunks = self.rejected_stale_chunks.saturating_add(1);
            return;
        }

        let Some(valid_payload) = chunk.payload else {
            self.mark_stage_unavailable(chunk.stage);
            return;
        };

        // Enforce resident byte ceiling (CPU staging + GPU committed total) BEFORE committing handoff slot.
        let stage_total = valid_payload
            .total_resident_bytes(DISTANT_OBJECT_GPU_STRIDE_BYTES, PARTICLE_GPU_STRIDE_BYTES);
        if self.projected_resident_bytes().saturating_add(stage_total) > MAX_SCENERY_RESIDENT_BYTES
        {
            self.mark_stage_unavailable(chunk.stage);
            return;
        }

        // Commit bounded resource slot in GardenHandoffController (rejects stale generation / cap overflow).
        if !handoff.try_commit_staged_resource(chunk.generation, chunk.stage.resource_id()) {
            self.rejected_stale_chunks = self.rejected_stale_chunks.saturating_add(1);
            return;
        }

        match valid_payload {
            SceneryStageData::SkyGradient(params) => {
                self.sky_params = params;
                self.sky_state = StageSlotState::Ready;
                self.sky_uploaded = false;
            }
            SceneryStageData::DistantScenery(objs) => {
                self.distant_objects.clear();
                self.distant_objects
                    .extend(objs.into_iter().take(MAX_DISTANT_OBJECTS));
                self.distant_uploaded_count = 0;
                self.distant_state = StageSlotState::Ready;
            }
            SceneryStageData::Particles(parts) => {
                self.particles.clear();
                self.particles.extend(parts.into_iter().take(MAX_PARTICLES));
                self.particles_uploaded_count = 0;
                self.particles_state = StageSlotState::Ready;
            }
        }
    }

    fn mark_stage_unavailable(&mut self, stage: SceneryStage) {
        match stage {
            SceneryStage::SkyGradient => self.sky_state = StageSlotState::Unavailable,
            SceneryStage::DistantScenery => self.distant_state = StageSlotState::Unavailable,
            SceneryStage::Particles => self.particles_state = StageSlotState::Unavailable,
        }
    }
}
