//! Desktop `InspectorAction` dispatch to signed `…/edit` publishers and Drive Prefab save.
//!
//! Guarantees: routes every `InspectorAction` variant (component/node field edits with Undo
//! recording, node lifecycle CRUD, batch ops, and shared `SceneInspector` Slot close) through
//! the Zenoh-owning Desktop thread.
//! Non-guarantees: Spatial Lens per-frame tick or Gizmo drag dispatch (see `spatial_lens.rs`).

use crate::spatial_lens::InspectorAction;
use crate::surface::desktop::{inventory_flow, App};

impl App {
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
            InspectorAction::CloseSharedInspector { entity_id } => {
                crate::spatial_lens::inspector_edit::publish_despawn_node_no_undo(
                    &self.shared,
                    zenoh,
                    entity_id,
                )
            }
            InspectorAction::ClearSharedInspectorRefs {
                entity_id,
                component_id,
            } => {
                let clear_root = crate::spatial_lens::inspector_edit::publish_set_component_field(
                    &self.shared,
                    zenoh,
                    entity_id,
                    component_id,
                    alchemy_protocol::edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY,
                    alchemy_shared_sim::PropValue::EntityRef(0),
                    vec![],
                );
                let clear_sel = crate::spatial_lens::inspector_edit::publish_set_component_field(
                    &self.shared,
                    zenoh,
                    entity_id,
                    component_id,
                    alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                    alchemy_shared_sim::PropValue::EntityRef(0),
                    vec![],
                );
                clear_root.and(clear_sel)
            }
            InspectorAction::ApplyFormulaText { root_entity_id } => {
                let scene = self.shared.scene_store.load();
                let can_edit =
                    crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
                if self.lens.state.formula_text.root_entity_id != Some(root_entity_id) {
                    self.lens
                        .state
                        .formula_text
                        .sync_from_scene(&scene, Some(root_entity_id));
                }
                match self.lens.state.formula_text.prepare_apply(
                    &scene,
                    self.lens.state.read_only,
                    can_edit,
                ) {
                    Some(
                        crate::spatial_lens::formula_text::FormulaApplyDispatch::PhaseASpawnPrefab {
                            spawn_prefab,
                            plan,
                        },
                    ) => {
                        match crate::spatial_lens::inspector_edit::publish_formula_spawn_prefab(
                            &self.shared,
                            zenoh,
                            spawn_prefab,
                        ) {
                            Ok(op_id) => {
                                self.lens.state.formula_text.mark_phase_a_in_flight(op_id, plan);
                                Ok(op_id)
                            }
                            Err(err) => {
                                self.lens
                                    .state
                                    .formula_text
                                    .mark_publish_failed(err.to_string(), false);
                                Err(err)
                            }
                        }
                    }
                    Some(
                        crate::spatial_lens::formula_text::FormulaApplyDispatch::PhaseBBatch { ops },
                    ) => match crate::spatial_lens::inspector_edit::publish_formula_batch(
                        &self.shared,
                        zenoh,
                        ops,
                    ) {
                        Ok(op_id) => {
                            self.lens.state.formula_text.mark_phase_b_in_flight(op_id);
                            Ok(op_id)
                        }
                        Err(err) => {
                            self.lens
                                .state
                                .formula_text
                                .mark_publish_failed(err.to_string(), false);
                            Err(err)
                        }
                    },
                    None => Ok(0),
                }
            }
            InspectorAction::ApplyShaderText { root_entity_id } => {
                let scene = self.shared.scene_store.load();
                let can_edit =
                    crate::spatial_lens::shared_slot::can_edit_scene_in_room(&self.shared);
                if self.lens.state.shader_text.root_entity_id != Some(root_entity_id) {
                    self.lens
                        .state
                        .shader_text
                        .sync_from_scene(&scene, Some(root_entity_id));
                }
                match self.lens.state.shader_text.prepare_apply(
                    &scene,
                    self.lens.state.read_only,
                    can_edit,
                ) {
                    Some(
                        crate::spatial_lens::shader_text::ShaderApplyDispatch::PhaseASpawnPrefab {
                            spawn_prefab,
                            plan,
                        },
                    ) => {
                        match crate::spatial_lens::inspector_edit::publish_formula_spawn_prefab(
                            &self.shared,
                            zenoh,
                            spawn_prefab,
                        ) {
                            Ok(op_id) => {
                                self.lens
                                    .state
                                    .shader_text
                                    .mark_phase_a_in_flight(op_id, plan);
                                Ok(op_id)
                            }
                            Err(err) => {
                                self.lens
                                    .state
                                    .shader_text
                                    .mark_publish_failed(err.to_string(), false);
                                Err(err)
                            }
                        }
                    }
                    Some(crate::spatial_lens::shader_text::ShaderApplyDispatch::PhaseBBatch {
                        ops,
                    }) => match crate::spatial_lens::inspector_edit::publish_formula_batch(
                        &self.shared,
                        zenoh,
                        ops,
                    ) {
                        Ok(op_id) => {
                            self.lens.state.shader_text.mark_phase_b_in_flight(op_id);
                            Ok(op_id)
                        }
                        Err(err) => {
                            self.lens
                                .state
                                .shader_text
                                .mark_publish_failed(err.to_string(), false);
                            Err(err)
                        }
                    },
                    None => Ok(0),
                }
            }
            InspectorAction::SaveSubtreePrefab { .. } => unreachable!(),
        };
        if let Err(err) = res {
            log::warn!("inspector edit publish failed: {err}");
        }
    }

    /// Publish an XR-prepared Formula / Shader two-phase Apply payload and return the outcome (s-1113).
    pub(in crate::surface::desktop) fn dispatch_xr_text_apply(
        &self,
        request_id: u64,
        kind: crate::spatial_lens::XrTextApplyKind,
        phase_b: bool,
        payload: crate::spatial_lens::XrTextApplyPayload,
    ) {
        let result = match self.zenoh.as_ref() {
            Some(zenoh) => match payload {
                crate::spatial_lens::XrTextApplyPayload::PhaseASpawnPrefab(spawn_prefab) => {
                    crate::spatial_lens::inspector_edit::publish_formula_spawn_prefab(
                        &self.shared,
                        zenoh,
                        spawn_prefab,
                    )
                    .map_err(|err| err.to_string())
                }
                crate::spatial_lens::XrTextApplyPayload::PhaseBBatch(ops) => {
                    crate::spatial_lens::inspector_edit::publish_formula_batch(
                        &self.shared,
                        zenoh,
                        ops,
                    )
                    .map_err(|err| err.to_string())
                }
            },
            None => Err(if phase_b {
                "Zenoh disconnected before Phase B".to_owned()
            } else {
                "Zenoh disconnected".to_owned()
            }),
        };
        if let Ok(mut queue) = self.shared.xr_text_apply_publish_results.lock() {
            if queue.len() >= 64 {
                queue.remove(0);
            }
            queue.push(crate::spatial_lens::XrTextApplyPublishResult {
                request_id,
                kind,
                phase_b,
                result,
            });
        }
    }
}
