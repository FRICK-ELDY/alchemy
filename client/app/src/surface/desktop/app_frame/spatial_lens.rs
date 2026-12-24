//! Desktop Personal Spatial Lens, 3D Gizmo tick, and Inspector edit dispatch.
//!
//! Guarantees: ticks the device-agnostic `SpatialLensController` + 3D Gizmo with Desktop look
//! input and routes resulting `SpatialLensCommand` / `InspectorAction` values to signed Zenoh
//! edit publishers or Drive subtree prefab save.
//! Non-guarantees: Spatial Lens layout/packing internals (see `crate::spatial_lens`).

use crate::spatial_lens::inspector_edit::{
    publish_inspector_pos_commit, publish_inspector_pos_volatile,
};
use crate::spatial_lens::{FrameViewPair, SpatialLensCommand, SpatialLensPointerInput};
use crate::world_hit::desktop_look_ray;

use crate::surface::desktop::App;

impl App {
    /// Toggle Personal Spatial Lens in front of the Desktop eye via shared [`SpatialLensController`] (S10).
    pub(in crate::surface::desktop) fn toggle_spatial_lens(&mut self) {
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        let (visible, cmd) = self.lens.toggle_shared(
            ray.origin,
            ray.dir,
            Some(ray),
            1.4,
            glam::Mat4::IDENTITY,
            &self.shared,
            &frame,
        );
        if let Some(cmd) = cmd {
            self.dispatch_spatial_lens_command(cmd);
        }
        log::info!("spatial_lens visible={visible}");
    }

    /// Pack Hierarchy/Inspector prims + Stickiness hover via device-agnostic controller (S10).
    pub(in crate::surface::desktop) fn tick_spatial_lens(&mut self, frame: &FrameViewPair) {
        self.drain_formula_apply_commits();
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let input = SpatialLensPointerInput {
            eye_pos: glam::Vec3::new(eye.x, eye.y, eye.z),
            ray: Some(ray),
            ray_already_smoothed: false,
            primary_down: self.primary_down && self.held_grab.is_none(),
            trigger_analog: if self.primary_down && self.held_grab.is_none() {
                0.5
            } else {
                0.0
            },
            active_grab_entity: self.held_grab.map(|g| g.entity_id),
        };
        let cmds = self
            .lens
            .tick(input, &self.shared, frame, &self.ui.state.laser);
        for cmd in cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
        // S14: 3D Gizmo hover / drag / scrub / commit in world space.
        let blocked_by_ui = self.ui.state.open
            || self.context_radial.open
            || self.held_grab.is_some()
            || self.lens.is_holding_ref();
        let (gizmo_cmds, gizmo_mesh) = self.lens.tick_gizmo(
            &self.shared,
            frame,
            glam::Vec3::new(eye.x, eye.y, eye.z),
            Some(ray),
            self.primary_down && self.look_captured,
            blocked_by_ui,
        );
        self.gizmo_mesh_visible = gizmo_mesh.is_some();
        for cmd in gizmo_cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
    }

    /// Dispatch a device-agnostic [`SpatialLensCommand`] (Desktop direct or XR queued · S10).
    pub(in crate::surface::desktop) fn dispatch_spatial_lens_command(
        &mut self,
        cmd: SpatialLensCommand,
    ) {
        match cmd {
            SpatialLensCommand::Action(action) => self.dispatch_inspector_action(action),
            SpatialLensCommand::WorldUiCommit(commit) => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        crate::world_ui::publish_world_ui_commit(&self.shared, zenoh, &commit)
                    {
                        log::warn!("world_ui xr commit edit failed: {err:#}");
                    }
                }
            }
            SpatialLensCommand::SpawnSharedInspector {
                pos,
                rot,
                width_m,
                height_m,
                res_x,
                res_y,
            } => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) = crate::spatial_lens::shared_slot::spawn_shared_scene_inspector(
                        &self.shared,
                        zenoh,
                        pos,
                        rot,
                        width_m,
                        height_m,
                        res_x,
                        res_y,
                    ) {
                        log::warn!("shared scene inspector spawn failed: {err:#}");
                        self.lens.clear_pending_shared_spawn();
                    }
                } else {
                    self.lens.clear_pending_shared_spawn();
                }
            }
            SpatialLensCommand::DespawnSharedInspector { entity_id } => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        crate::spatial_lens::inspector_edit::publish_despawn_node_no_undo(
                            &self.shared,
                            zenoh,
                            entity_id,
                        )
                    {
                        log::warn!("shared scene inspector despawn failed: {err:#}");
                    }
                }
            }
            SpatialLensCommand::VolatilePosScrub { scrub, preview_xyz } => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        publish_inspector_pos_volatile(&self.shared, zenoh, &scrub, preview_xyz)
                    {
                        log::debug!("inspector scrub volatile skipped: {err:#}");
                    }
                }
            }
            SpatialLensCommand::CommitPosScrub(scrub) => {
                let Some(zenoh) = self.zenoh.as_ref() else {
                    log::warn!("inspector scrub commit skipped: no zenoh");
                    return;
                };
                if let Err(err) = publish_inspector_pos_commit(&self.shared, zenoh, &scrub) {
                    log::warn!("inspector scrub commit failed: {err:#}");
                }
            }
            SpatialLensCommand::VolatileTransformScrub {
                entity_id,
                pos,
                rot,
                scale,
                dirty_mask,
            } => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    if let Err(err) =
                        crate::spatial_lens::inspector_edit::publish_inspector_transform_volatile(
                            &self.shared,
                            zenoh,
                            entity_id,
                            pos,
                            rot,
                            scale,
                            dirty_mask,
                        )
                    {
                        log::debug!("gizmo transform scrub volatile skipped: {err:#}");
                    }
                }
            }
            SpatialLensCommand::CommitGizmoEntries(entries) => {
                // Drop Grab Scale sticky whether put succeeds or not (XR s-697 / Gizmo S14).
                let clear_sticky = || {
                    if let Ok(mut owned) = self.shared.owned_prediction.lock() {
                        owned.clear_released_scale();
                    }
                };
                // Scale-only single-entity commit (XR Grab release · s-697): same pending bridge
                // as Desktop `commit_grab_release_scale` / `publish_set_node_scale` (s-696).
                let scale_only = entries.len() == 1
                    && entries[0].scale_dirty
                    && !entries[0].pos_dirty
                    && !entries[0].rot_dirty;
                if scale_only {
                    let entry = &entries[0];
                    let scale_entries = [
                        (
                            alchemy_protocol::edit_field_id::SCALE_X,
                            f64::from(entry.before.scale[0]),
                            f64::from(entry.after.scale[0]),
                        ),
                        (
                            alchemy_protocol::edit_field_id::SCALE_Y,
                            f64::from(entry.before.scale[1]),
                            f64::from(entry.after.scale[1]),
                        ),
                        (
                            alchemy_protocol::edit_field_id::SCALE_Z,
                            f64::from(entry.before.scale[2]),
                            f64::from(entry.after.scale[2]),
                        ),
                    ]
                    .into_iter()
                    .filter(|&(_, before, after)| {
                        before.is_finite()
                            && after.is_finite()
                            && before > 0.0
                            && after > 0.0
                            && (after - before).abs()
                                > f64::from(alchemy_client_core::gizmo::GIZMO_SCALE_COMMIT_EPS)
                    })
                    .collect::<Vec<_>>();
                    if scale_entries.is_empty() {
                        clear_sticky();
                        return;
                    }
                    let Some(zenoh) = self.zenoh.as_ref() else {
                        log::warn!("gizmo scale-only commit skipped: no zenoh");
                        clear_sticky();
                        return;
                    };
                    if let Err(err) = crate::spatial_lens::inspector_edit::publish_set_node_scale(
                        &self.shared,
                        zenoh,
                        entry.entity_id,
                        &scale_entries,
                    ) {
                        log::warn!("gizmo scale-only commit failed: {err:#}");
                    }
                    clear_sticky();
                    return;
                }
                let Some(zenoh) = self.zenoh.as_ref() else {
                    log::warn!("gizmo commit skipped: no zenoh");
                    clear_sticky();
                    return;
                };
                if let Err(err) = crate::spatial_lens::inspector_edit::publish_gizmo_commit(
                    &self.shared,
                    zenoh,
                    &entries,
                ) {
                    log::warn!("gizmo commit failed: {err:#}");
                }
                clear_sticky();
            }
            SpatialLensCommand::SpawnSharedNodeBrowser {
                pos,
                rot,
                domain,
                category_hash,
            } => self.dispatch_spawn_shared_node_browser(pos, rot, domain, category_hash),
            SpatialLensCommand::DespawnSharedNodeBrowser { entity_id } => {
                self.dispatch_despawn_shared_node_browser(entity_id);
            }
            SpatialLensCommand::SyncNodeBrowserFields {
                entity_id,
                component_id,
                domain,
                category_hash,
            } => self.dispatch_sync_node_browser_fields(
                entity_id,
                component_id,
                domain,
                category_hash,
            ),
            SpatialLensCommand::SpawnFormulaNodePrefab(prefab) => {
                self.dispatch_spawn_formula_node_prefab(prefab);
            }
            SpatialLensCommand::PublishXrTextApply {
                request_id,
                kind,
                phase_b,
                payload,
            } => self.dispatch_xr_text_apply(request_id, kind, phase_b, payload),
            SpatialLensCommand::DualEditor(cmd) => self.dispatch_dual_editor_command(cmd),
        }
    }

    /// Dispatch a spatial Formula node editor command (`s-914`).
    pub(in crate::surface::desktop) fn dispatch_dual_editor_command(
        &mut self,
        cmd: crate::dual_editor::DualEditorCommand,
    ) {
        use crate::dual_editor::{
            build_component_field_pair_batch_ops, build_node_move_pos_batch_ops, DualEditorCommand,
        };
        match cmd {
            DualEditorCommand::CommitNodeMove {
                entity_id,
                before_world_pos,
                after_world_pos,
            } => {
                let Some(zenoh) = self.zenoh.as_ref() else {
                    log::warn!("dual_editor node move commit skipped: no zenoh");
                    return;
                };
                let ops =
                    build_node_move_pos_batch_ops(entity_id, before_world_pos, after_world_pos);
                if ops.is_empty() {
                    return;
                }
                if let Err(err) = crate::spatial_lens::inspector_edit::publish_formula_batch(
                    &self.shared,
                    zenoh,
                    ops,
                ) {
                    log::warn!("dual_editor node move commit failed: {err:#}");
                    return;
                }
                let fields = [
                    alchemy_protocol::edit_field_id::POS_X,
                    alchemy_protocol::edit_field_id::POS_Y,
                    alchemy_protocol::edit_field_id::POS_Z,
                ];
                let mut pairs = Vec::with_capacity(3);
                for (axis, &field_id) in fields.iter().enumerate() {
                    let b = before_world_pos[axis];
                    let a = after_world_pos[axis];
                    if b.is_finite() && a.is_finite() && (a - b).abs() > 1e-4 {
                        pairs.push(alchemy_client_core::undo_stack::UndoTransformPair {
                            entity_id,
                            field_id,
                            before: alchemy_client_core::undo_stack::UndoStepValue::PosF64(b),
                            after: alchemy_client_core::undo_stack::UndoStepValue::PosF64(a),
                            before_hash: alchemy_protocol::hash_f64(b),
                            after_hash: alchemy_protocol::hash_f64(a),
                        });
                    }
                }
                if !pairs.is_empty() {
                    if let Ok(mut stack) = self.shared.undo_stack.lock() {
                        stack.record_transform_batch(pairs);
                    }
                }
            }
            DualEditorCommand::SetComponentField {
                entity_id,
                component_id,
                field_id,
                value,
            } => {
                self.dispatch_inspector_action(
                    crate::spatial_lens::InspectorAction::SetComponentField {
                        entity_id,
                        component_id,
                        field_id,
                        value,
                    },
                );
            }
            DualEditorCommand::SetComponentFieldPair {
                entity_id,
                component_id,
                first: (f1, v1),
                second: (f2, v2),
            } => {
                let Some(zenoh) = self.zenoh.as_ref() else {
                    log::warn!("dual_editor component field pair commit skipped: no zenoh");
                    return;
                };
                let Some(ops) = build_component_field_pair_batch_ops(
                    entity_id,
                    component_id,
                    (f1, &v1),
                    (f2, &v2),
                ) else {
                    log::warn!(
                        "dual_editor component field pair encode failed (entity={entity_id}, comp={component_id})"
                    );
                    return;
                };
                if let Err(err) = crate::spatial_lens::inspector_edit::publish_formula_batch(
                    &self.shared,
                    zenoh,
                    ops,
                ) {
                    log::warn!("dual_editor component field pair commit failed: {err:#}");
                }
            }
            DualEditorCommand::SpawnFormulaNode {
                prefab,
                pending_wire,
            } => {
                let can_edit = self.ui.state.room_save_live()
                    && !self.lens.state.read_only
                    && crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
                if !can_edit {
                    return;
                }
                let Some(zenoh) = self.zenoh.as_ref() else {
                    log::warn!("dual_editor pull/ref spawn skipped: no zenoh");
                    return;
                };
                match crate::node_browser::publish_spawn_shared_node_browser(
                    &self.shared,
                    zenoh,
                    prefab,
                ) {
                    Ok(op_id) => {
                        if let Some(pending) = pending_wire {
                            self.dual_editor.register_pending_pull_wire(op_id, pending);
                        }
                    }
                    Err(err) => {
                        log::warn!("dual_editor pull/ref spawn failed: {err:#}");
                    }
                }
            }
        }
    }

    /// `F` while lens visible: select hierarchy row under sticky binding.
    pub(in crate::surface::desktop) fn activate_spatial_lens_binding(&mut self) {
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        if let Some((eid, sync_act)) = self.lens.select_hovered_binding(&self.shared, &frame) {
            log::info!("spatial_lens select entity={eid}");
            if let Some(act) = sync_act {
                self.dispatch_inspector_action(act);
            }
        }
    }

    /// Drain local-authored `EditCommit` notifications to advance in-flight Formula two-phase
    /// Apply state machines (Phase A `EditSpawnPrefab` -> Phase B `apply_batch` · s-912).
    fn drain_formula_apply_commits(&mut self) {
        let commits: Vec<alchemy_protocol::EditCommit> = self
            .shared
            .formula_apply_commits
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if commits.is_empty() {
            return;
        }
        let shared = &self.shared;
        let zenoh = self.zenoh.as_ref();
        let mut pending_cmds = Vec::new();
        for commit in commits {
            if let Some(cmd) = self.dual_editor.resolve_pending_pull_wire_commit(&commit) {
                pending_cmds.push(cmd);
            }
            self.lens.for_each_formula_text_mut(|formula_text| {
                let next = formula_text.on_edit_commit(&commit);
                if let Some(
                    crate::spatial_lens::formula_text::FormulaApplyDispatch::PhaseBBatch { ops },
                ) = next
                {
                    let Some(zenoh) = zenoh else {
                        formula_text.mark_publish_failed("Zenoh disconnected before Phase B", true);
                        return;
                    };
                    match crate::spatial_lens::inspector_edit::publish_formula_batch(
                        shared, zenoh, ops,
                    ) {
                        Ok(op_id) => formula_text.mark_phase_b_in_flight(op_id),
                        Err(err) => formula_text.mark_publish_failed(err.to_string(), true),
                    }
                }
            });
            self.lens.for_each_shader_text_mut(|shader_text| {
                let next = shader_text.on_edit_commit(&commit);
                if let Some(crate::spatial_lens::shader_text::ShaderApplyDispatch::PhaseBBatch {
                    ops,
                }) = next
                {
                    let Some(zenoh) = zenoh else {
                        shader_text.mark_publish_failed("Zenoh disconnected before Phase B", true);
                        return;
                    };
                    match crate::spatial_lens::inspector_edit::publish_formula_batch(
                        shared, zenoh, ops,
                    ) {
                        Ok(op_id) => shader_text.mark_phase_b_in_flight(op_id),
                        Err(err) => shader_text.mark_publish_failed(err.to_string(), true),
                    }
                }
            });
        }
        for cmd in pending_cmds {
            self.dispatch_dual_editor_command(cmd);
        }
    }
}
