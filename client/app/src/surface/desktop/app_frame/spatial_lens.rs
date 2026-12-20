//! Desktop Personal Spatial Lens, 3D Gizmo tick, and Inspector edit dispatch.
//!
//! Guarantees: ticks the device-agnostic `SpatialLensController` + 3D Gizmo with Desktop look
//! input and routes resulting `SpatialLensCommand` / `InspectorAction` values to signed Zenoh
//! edit publishers or Drive subtree prefab save.
//! Non-guarantees: Spatial Lens layout/packing internals (see `crate::spatial_lens`).

use crate::spatial_lens::inspector_edit::{
    publish_inspector_pos_commit, publish_inspector_pos_volatile,
};
use crate::spatial_lens::{
    FrameViewPair, InspectorAction, SpatialLensCommand, SpatialLensPointerInput,
};
use crate::world_hit::desktop_look_ray;

use crate::surface::desktop::{inventory_flow, App};

impl App {
    /// Toggle Personal Spatial Lens in front of the Desktop eye via shared [`SpatialLensController`] (S10).
    pub(in crate::surface::desktop) fn toggle_spatial_lens(&mut self) {
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        let visible = self
            .lens
            .toggle(ray.origin, ray.dir, Some(ray), 1.4, &self.shared, &frame);
        log::info!("spatial_lens visible={visible}");
    }

    /// Pack Hierarchy/Inspector prims + Stickiness hover via device-agnostic controller (S10).
    pub(in crate::surface::desktop) fn tick_spatial_lens(&mut self, frame: &FrameViewPair) {
        let (eye, look) = self.eye_and_look();
        let ray = desktop_look_ray(eye, look);
        let input = SpatialLensPointerInput {
            eye_pos: glam::Vec3::new(eye.x, eye.y, eye.z),
            ray: Some(ray),
            ray_already_smoothed: false,
            primary_down: self.primary_down,
            trigger_analog: if self.primary_down { 0.5 } else { 0.0 },
            active_grab_entity: self.held_grab.map(|g| g.entity_id),
        };
        let cmds = self
            .lens
            .tick(input, &self.shared, frame, &self.ui.state.laser);
        for cmd in cmds {
            self.dispatch_spatial_lens_command(cmd);
        }
        // S14: 3D Gizmo hover / drag / scrub / commit in world space.
        let blocked_by_ui =
            self.ui.state.open || self.context_radial.open || self.held_grab.is_some();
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
            SpatialLensCommand::WorldUiButtonPulse(hit) => {
                if let Some(zenoh) = self.zenoh.as_ref() {
                    let scene = self.shared.scene_store.load();
                    if let Err(err) = crate::world_ui::publish_world_ui_button_click(
                        &self.shared,
                        zenoh,
                        &scene,
                        hit,
                    ) {
                        log::warn!("world_ui xr button click edit failed: {err:#}");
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
        }
    }

    /// Dispatch a pure [`InspectorAction`] to the S6 / S13 signed edit publisher or Drive Prefab save.
    pub(in crate::surface::desktop) fn dispatch_inspector_action(
        &mut self,
        action: InspectorAction,
    ) {
        if let InspectorAction::SaveSubtreePrefab { root_entity_id } = action {
            let _ = inventory_flow::run_put_back_subtree_prefab_result(
                &mut self.ui,
                &self.shared,
                root_entity_id,
            );
            return;
        }
        let Some(ref zenoh) = self.zenoh else {
            return;
        };
        let res = match action {
            InspectorAction::AttachComponent {
                entity_id,
                component_id,
                kind,
            } => crate::spatial_lens::inspector_edit::publish_attach_component(
                &self.shared,
                zenoh,
                entity_id,
                component_id,
                kind,
            ),
            InspectorAction::DetachComponent { component_id } => {
                crate::spatial_lens::inspector_edit::publish_detach_component(
                    &self.shared,
                    zenoh,
                    component_id,
                )
            }
            InspectorAction::SetComponentEnabled {
                component_id,
                enabled,
            } => crate::spatial_lens::inspector_edit::publish_set_component_enabled(
                &self.shared,
                zenoh,
                component_id,
                enabled,
            ),
            InspectorAction::SetComponentField {
                entity_id,
                component_id,
                field_id,
                value,
            } => {
                let before = self
                    .shared
                    .scene_store
                    .load()
                    .component_property(component_id, field_id)
                    .cloned();
                let res = crate::spatial_lens::inspector_edit::publish_set_component_field(
                    &self.shared,
                    zenoh,
                    entity_id,
                    component_id,
                    field_id,
                    value.clone(),
                    vec![],
                );
                if res.is_ok() {
                    if let Ok(mut stack) = self.shared.undo_stack.lock() {
                        stack.record(entity_id, component_id, field_id, before, value);
                    }
                }
                res
            }
            InspectorAction::SetNodeField {
                entity_id,
                field_id,
                value,
            } => {
                let before = self
                    .shared
                    .scene_store
                    .load()
                    .property(entity_id, field_id)
                    .cloned();
                let res = crate::spatial_lens::inspector_edit::publish_set_node_field(
                    &self.shared,
                    zenoh,
                    entity_id,
                    field_id,
                    value.clone(),
                    vec![],
                );
                if res.is_ok() {
                    if let Ok(mut stack) = self.shared.undo_stack.lock() {
                        stack.record(entity_id, 0, field_id, before, value);
                    }
                }
                res
            }
            InspectorAction::CreateNode {
                parent_entity_id,
                name,
                primitive_kind,
                attach_light,
                attach_procedural_box,
                reparent_child_after_create,
            } => {
                // s-736 procedural Box: always Empty `box` seed (size/grab from hierarchy).
                // Legacy solid primitives delegate defaults to `legacy_compat` (s-773).
                let (half_extent, flags, primitive_kind) = if attach_procedural_box {
                    (0.0_f32, 0u32, alchemy_protocol::primitive_kind::EMPTY)
                } else {
                    alchemy_shared_sim::legacy_compat::legacy_primitive_create_defaults(
                        primitive_kind,
                    )
                };
                let eye_spawn = self
                    .shared
                    .eye_pose_cache
                    .lock()
                    .ok()
                    .and_then(|g| {
                        g.as_ref()
                            .map(|(_, p)| [p.x as f64, (p.y as f64).max(0.8), (p.z as f64) - 1.5])
                    })
                    .unwrap_or([0.0, 1.2, -1.5]);
                // Parent-create: spawn Empty at the selected child's world pose so the new
                // parent sits where the selection is (Reparent preserves world of the child).
                let spawn_pos = reparent_child_after_create
                    .and_then(|child| {
                        crate::spatial_lens::extract::world_pos_xyz_for_entity(
                            &self.shared.epoch,
                            child,
                        )
                    })
                    .unwrap_or(eye_spawn);
                // Host assigns `new_entity_id` (fail-closed if non-zero). Peer-band
                // `make_peer_entity_id` stays out of scope until wire/host accept client IDs (P2-2).
                let op = alchemy_protocol::EditCreateNode {
                    parent_entity_id,
                    name,
                    flags,
                    x: spawn_pos[0],
                    y: spawn_pos[1],
                    z: spawn_pos[2],
                    qx: 0.0,
                    qy: 0.0,
                    qz: 0.0,
                    qw: 1.0,
                    sx: 1.0,
                    sy: 1.0,
                    sz: 1.0,
                    half_extent,
                    primitive_kind,
                    new_entity_id: 0,
                };
                // Register Commit hooks before Zenoh put (parent-reparent / +L / s-736 Box).
                match (
                    reparent_child_after_create,
                    attach_light,
                    attach_procedural_box,
                ) {
                    (Some(_), _, true) => {
                        log::warn!(
                            "CreateNode reparent_child_after_create+attach_procedural_box; rejecting"
                        );
                        Err(anyhow::anyhow!(
                            "reparent_child_after_create and attach_procedural_box are mutually exclusive"
                        ))
                    }
                    (Some(child), light, false) => {
                        crate::spatial_lens::inspector_edit::publish_create_node_then_reparent(
                            &self.shared,
                            zenoh,
                            op,
                            child,
                            light,
                        )
                    }
                    (None, true, false) => {
                        crate::spatial_lens::inspector_edit::publish_create_node_with_light(
                            &self.shared,
                            zenoh,
                            op,
                        )
                    }
                    (None, false, true) => {
                        crate::spatial_lens::inspector_edit::publish_create_node_with_procedural_box(
                            &self.shared,
                            zenoh,
                            op,
                        )
                    }
                    (None, false, false) => {
                        crate::spatial_lens::inspector_edit::publish_create_node(
                            &self.shared,
                            zenoh,
                            op,
                        )
                    }
                    (None, true, true) => {
                        // UI never sets both; fail closed rather than silent Light-only.
                        log::warn!(
                            "CreateNode attach_light+attach_procedural_box both set; rejecting"
                        );
                        Err(anyhow::anyhow!(
                            "attach_light and attach_procedural_box are mutually exclusive"
                        ))
                    }
                }
            }
            InspectorAction::DeleteNode { entity_id } => {
                crate::spatial_lens::inspector_edit::publish_despawn_node(
                    &self.shared,
                    zenoh,
                    entity_id,
                )
            }
            InspectorAction::ReparentNode {
                child_entity_id,
                new_parent_entity_id,
            } => crate::spatial_lens::inspector_edit::publish_reparent_node(
                &self.shared,
                zenoh,
                child_entity_id,
                new_parent_entity_id,
            ),
            InspectorAction::SetNodeRotation {
                entity_id,
                before_quat,
                after_quat,
            } => crate::spatial_lens::inspector_edit::publish_set_node_rotation(
                &self.shared,
                zenoh,
                entity_id,
                before_quat,
                after_quat,
            ),
            InspectorAction::SetNodeScaleAxis {
                entity_id,
                field_id,
                before,
                after,
            } => crate::spatial_lens::inspector_edit::publish_set_node_scale(
                &self.shared,
                zenoh,
                entity_id,
                &[(field_id, before, after)],
            ),
            InspectorAction::DuplicateMulti { entity_ids } => {
                crate::spatial_lens::inspector_edit::publish_duplicate_nodes_multi(
                    &self.shared,
                    zenoh,
                    &entity_ids,
                )
                .map(|n| n as u64)
            }
            InspectorAction::DeleteMulti { entity_ids } => {
                // Selection is pruned automatically as host-confirmed deletes arrive
                // (`prune_dead_multi_selected`), preserving any peer-leased survivors.
                crate::spatial_lens::inspector_edit::publish_despawn_nodes_batch(
                    &self.shared,
                    zenoh,
                    &entity_ids,
                )
                .map(|n| n as u64)
            }
            InspectorAction::SaveSubtreePrefab { .. } => unreachable!(),
        };
        if let Err(err) = res {
            log::warn!("inspector edit publish failed: {err}");
        }
    }

    /// `F` while lens visible: select hierarchy row under sticky binding.
    pub(in crate::surface::desktop) fn activate_spatial_lens_binding(&mut self) {
        let frame = FrameViewPair::new(
            self.shared.epoch.display_frame_snapshot(),
            self.shared.scene_store.load(),
        );
        if let Some(eid) = self.lens.select_hovered_binding(&self.shared, &frame) {
            log::info!("spatial_lens select entity={eid}");
        }
    }
}
