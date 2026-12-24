//! XR Formula / Shader two-phase Apply dispatch and Commit/diagnostic return channel (s-1113).
//!
//! Guarantees:
//! - `prepare_apply` runs against XR's own `SpatialLensController` buffer with identical fail-closed
//!   guards (`read_only`, `EDIT_SCENE`, hotswitch yield, and in-flight duplicate suppression).
//! - Fast local `EditCommit`s are held while a transport publish result is still pending so `op_id`
//!   registration cannot race ahead of commit consumption.
//!
//! Non-guarantees: Zenoh transport publishing (owned by Desktop App loop via `SpatialLensCommand`).

use super::super::XrFrameCore;
use crate::scene::SharedState;
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, XrTextApplyKind, XrTextApplyPayload,
};

impl XrFrameCore {
    /// Drain Zenoh publish outcomes and local-authored `EditCommit`s for XR Formula / Shader
    /// two-phase Apply (Phase A `EditSpawnPrefab` → ID remap → Phase B `apply_batch` · s-1113).
    pub(in crate::surface::xr::core) fn drain_xr_text_apply_results_and_commits(
        &mut self,
        shared: &SharedState,
    ) {
        let publish_results = shared
            .xr_text_apply_publish_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for outcome in publish_results {
            match outcome.kind {
                XrTextApplyKind::Formula => {
                    let Some(pos) = self
                        .pending_formula_publish
                        .iter()
                        .position(|(req_id, _, _)| *req_id == outcome.request_id)
                    else {
                        continue;
                    };
                    let (_, root_eid, mut plan) = self.pending_formula_publish.remove(pos);
                    let mut applied = false;
                    self.lens.for_each_formula_text_mut(|surface| {
                        if applied || surface.root_entity_id != Some(root_eid) {
                            return;
                        }
                        applied = true;
                        match &outcome.result {
                            Ok(op_id) => {
                                if let Some(p) = plan.take() {
                                    surface.mark_phase_a_in_flight(*op_id, p);
                                } else {
                                    surface.mark_phase_b_in_flight(*op_id);
                                }
                            }
                            Err(err) => surface.mark_publish_failed(err.clone(), outcome.phase_b),
                        }
                    });
                    if !applied {
                        log::debug!(
                            "XR Formula publish result req_id={} root={} dropped (slot changed)",
                            outcome.request_id,
                            root_eid
                        );
                    }
                }
                XrTextApplyKind::Shader => {
                    let Some(pos) = self
                        .pending_shader_publish
                        .iter()
                        .position(|(req_id, _, _)| *req_id == outcome.request_id)
                    else {
                        continue;
                    };
                    let (_, root_eid, mut plan) = self.pending_shader_publish.remove(pos);
                    let mut applied = false;
                    self.lens.for_each_shader_text_mut(|surface| {
                        if applied || surface.root_entity_id != Some(root_eid) {
                            return;
                        }
                        applied = true;
                        match &outcome.result {
                            Ok(op_id) => {
                                if let Some(p) = plan.take() {
                                    surface.mark_phase_a_in_flight(*op_id, p);
                                } else {
                                    surface.mark_phase_b_in_flight(*op_id);
                                }
                            }
                            Err(err) => surface.mark_publish_failed(err.clone(), outcome.phase_b),
                        }
                    });
                    if !applied {
                        log::debug!(
                            "XR Shader publish result req_id={} root={} dropped (slot changed)",
                            outcome.request_id,
                            root_eid
                        );
                    }
                }
            }
        }

        // Hold EditCommits while a publish result is still in flight so fast local commits
        // cannot be dropped before `mark_phase_{a,b}_in_flight(op_id)` registers the op_id.
        if !self.pending_formula_publish.is_empty() || !self.pending_shader_publish.is_empty() {
            return;
        }

        let commits = shared
            .xr_formula_apply_commits
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if commits.is_empty() {
            return;
        }

        let mut phase_b_cmds = Vec::new();
        for commit in commits {
            let mut formula_phase_b = Vec::new();
            self.lens.for_each_formula_text_mut(|formula_text| {
                if let Some(
                    crate::spatial_lens::formula_text::FormulaApplyDispatch::PhaseBBatch { ops },
                ) = formula_text.on_edit_commit(&commit)
                {
                    if let Some(root_eid) = formula_text.root_entity_id {
                        formula_phase_b.push((root_eid, ops));
                    }
                }
            });
            for (root_eid, ops) in formula_phase_b {
                self.xr_text_apply_seq = self.xr_text_apply_seq.wrapping_add(1);
                let req_id = self.xr_text_apply_seq;
                self.pending_formula_publish.push((req_id, root_eid, None));
                phase_b_cmds.push(SpatialLensCommand::PublishXrTextApply {
                    request_id: req_id,
                    kind: XrTextApplyKind::Formula,
                    phase_b: true,
                    payload: XrTextApplyPayload::PhaseBBatch(ops),
                });
            }

            let mut shader_phase_b = Vec::new();
            self.lens.for_each_shader_text_mut(|shader_text| {
                if let Some(crate::spatial_lens::shader_text::ShaderApplyDispatch::PhaseBBatch {
                    ops,
                }) = shader_text.on_edit_commit(&commit)
                {
                    if let Some(root_eid) = shader_text.root_entity_id {
                        shader_phase_b.push((root_eid, ops));
                    }
                }
            });
            for (root_eid, ops) in shader_phase_b {
                self.xr_text_apply_seq = self.xr_text_apply_seq.wrapping_add(1);
                let req_id = self.xr_text_apply_seq;
                self.pending_shader_publish.push((req_id, root_eid, None));
                phase_b_cmds.push(SpatialLensCommand::PublishXrTextApply {
                    request_id: req_id,
                    kind: XrTextApplyKind::Shader,
                    phase_b: true,
                    payload: XrTextApplyPayload::PhaseBBatch(ops),
                });
            }
        }

        if !phase_b_cmds.is_empty() {
            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                q.extend(phase_b_cmds);
            }
        }
    }

    /// Route XR `SpatialLensCommand`s, intercepting Formula / Shader text Apply so `prepare_apply`
    /// runs against XR's own `SpatialLensController` buffer with identical fail-closed guards (s-1113).
    pub(in crate::surface::xr::core) fn route_xr_lens_commands(
        &mut self,
        cmds: Vec<SpatialLensCommand>,
        frame: &FrameViewPair,
        shared: &SharedState,
    ) {
        let mut outgoing = Vec::with_capacity(cmds.len());
        for cmd in cmds {
            match cmd {
                SpatialLensCommand::Action(InspectorAction::ApplyFormulaText {
                    root_entity_id,
                }) => {
                    if let Some(publish_cmd) =
                        self.prepare_xr_formula_apply(root_entity_id, frame, shared)
                    {
                        outgoing.push(publish_cmd);
                    }
                }
                SpatialLensCommand::Action(InspectorAction::ApplyShaderText { root_entity_id }) => {
                    if let Some(publish_cmd) =
                        self.prepare_xr_shader_apply(root_entity_id, frame, shared)
                    {
                        outgoing.push(publish_cmd);
                    }
                }
                other => outgoing.push(other),
            }
        }
        if !outgoing.is_empty() {
            if let Ok(mut q) = shared.spatial_lens_commands.lock() {
                q.extend(outgoing);
            }
        }
    }

    fn prepare_xr_formula_apply(
        &mut self,
        root_entity_id: u32,
        frame: &FrameViewPair,
        shared: &SharedState,
    ) -> Option<SpatialLensCommand> {
        if self
            .pending_formula_publish
            .iter()
            .any(|(_, eid, _)| *eid == root_entity_id)
            || !shared.presentation.vr_active()
        {
            return None;
        }
        let can_edit = crate::spatial_lens::shared_slot::can_edit_scene_in_room(shared);
        if self.lens.state.formula_text.root_entity_id != Some(root_entity_id) {
            self.lens
                .state
                .formula_text
                .sync_from_scene(&frame.scene, Some(root_entity_id));
        }
        match self.lens.state.formula_text.prepare_apply(
            &frame.scene,
            self.lens.state.read_only,
            can_edit,
        )? {
            crate::spatial_lens::formula_text::FormulaApplyDispatch::PhaseASpawnPrefab {
                spawn_prefab,
                plan,
            } => {
                self.xr_text_apply_seq = self.xr_text_apply_seq.wrapping_add(1);
                let request_id = self.xr_text_apply_seq;
                self.pending_formula_publish
                    .push((request_id, root_entity_id, Some(plan)));
                Some(SpatialLensCommand::PublishXrTextApply {
                    request_id,
                    kind: XrTextApplyKind::Formula,
                    phase_b: false,
                    payload: XrTextApplyPayload::PhaseASpawnPrefab(spawn_prefab),
                })
            }
            crate::spatial_lens::formula_text::FormulaApplyDispatch::PhaseBBatch { ops } => {
                self.xr_text_apply_seq = self.xr_text_apply_seq.wrapping_add(1);
                let request_id = self.xr_text_apply_seq;
                self.pending_formula_publish
                    .push((request_id, root_entity_id, None));
                Some(SpatialLensCommand::PublishXrTextApply {
                    request_id,
                    kind: XrTextApplyKind::Formula,
                    phase_b: false,
                    payload: XrTextApplyPayload::PhaseBBatch(ops),
                })
            }
        }
    }

    fn prepare_xr_shader_apply(
        &mut self,
        root_entity_id: u32,
        frame: &FrameViewPair,
        shared: &SharedState,
    ) -> Option<SpatialLensCommand> {
        if self
            .pending_shader_publish
            .iter()
            .any(|(_, eid, _)| *eid == root_entity_id)
            || !shared.presentation.vr_active()
        {
            return None;
        }
        let can_edit = crate::spatial_lens::shared_slot::can_edit_scene_in_room(shared);
        if self.lens.state.shader_text.root_entity_id != Some(root_entity_id) {
            self.lens
                .state
                .shader_text
                .sync_from_scene(&frame.scene, Some(root_entity_id));
        }
        match self.lens.state.shader_text.prepare_apply(
            &frame.scene,
            self.lens.state.read_only,
            can_edit,
        )? {
            crate::spatial_lens::shader_text::ShaderApplyDispatch::PhaseASpawnPrefab {
                spawn_prefab,
                plan,
            } => {
                self.xr_text_apply_seq = self.xr_text_apply_seq.wrapping_add(1);
                let request_id = self.xr_text_apply_seq;
                self.pending_shader_publish
                    .push((request_id, root_entity_id, Some(plan)));
                Some(SpatialLensCommand::PublishXrTextApply {
                    request_id,
                    kind: XrTextApplyKind::Shader,
                    phase_b: false,
                    payload: XrTextApplyPayload::PhaseASpawnPrefab(spawn_prefab),
                })
            }
            crate::spatial_lens::shader_text::ShaderApplyDispatch::PhaseBBatch { ops } => {
                self.xr_text_apply_seq = self.xr_text_apply_seq.wrapping_add(1);
                let request_id = self.xr_text_apply_seq;
                self.pending_shader_publish
                    .push((request_id, root_entity_id, None));
                Some(SpatialLensCommand::PublishXrTextApply {
                    request_id,
                    kind: XrTextApplyKind::Shader,
                    phase_b: false,
                    payload: XrTextApplyPayload::PhaseBBatch(ops),
                })
            }
        }
    }
}
