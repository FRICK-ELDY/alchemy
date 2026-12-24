//! `HeldRefGrab` spatial drop node spawning (`ReadComponentField` / `DriveField` / `SetField`)
//! and Phase A -> Phase B pull-wire commit resolution (s-1060).

#![forbid(unsafe_code)]

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::EditCommit;
use alchemy_shared_sim::dual_ast::{
    plan_ref_node_spawn, FormulaExternalRef, FormulaInputPort, FormulaRefSpawnMode,
};
use alchemy_shared_sim::shader_ast::{
    plan_shader_pull_input_const, plan_shader_texture_ref_spawn, ShaderExternalRef,
    ShaderInputPort, ShaderPullSpawnReject,
};
use alchemy_shared_sim::{ComponentKind, EntityId, PropValue, SceneStore};

use super::commands::{is_entity_or_ancestor_locked, shader_graph_for_root};
use super::prefab::build_ref_node_spawn_prefab;
use super::shader_prefab::{
    build_shader_param_texture_spawn_prefab, build_shader_pull_const_prefab,
};
use super::{
    DualEditorCommand, DualEditorFeedback, DualEditorInteraction, DualEditorRejectReason,
    PendingPullWireConnect, WireDrag, WireDragAnchor, DEFAULT_WIRE_PREVIEW_DIST_M,
    MAX_PENDING_PULL_WIRES,
};
use crate::spatial_lens::extract::{GrabbedRefPayload, HeldRefGrab};
use crate::world_hit::Ray;

impl DualEditorInteraction {
    /// Register an in-flight Phase A `Const` pull-spawn `op_id` awaiting host `component_remap`.
    pub fn register_pending_pull_wire(&mut self, op_id: u64, pending: PendingPullWireConnect) {
        if op_id == 0 {
            return;
        }
        if self.pending_pull_wires.len() >= MAX_PENDING_PULL_WIRES {
            self.pending_pull_wires.remove(0);
        }
        self.pending_pull_wires.push((op_id, pending));
    }

    /// Clear all pending Phase A -> Phase B pull-wire entries (e.g. on room leave/switch).
    pub fn clear_pending_pull_wires(&mut self) {
        self.pending_pull_wires.clear();
    }

    /// Synchronize pending Phase A pull-wire state against the live `SceneStore`.
    ///
    /// Clears all entries when the scene is empty (room leave/switch) and drops any entry whose
    /// target node entity is no longer live so a reused `op_id` in another room cannot misfire.
    pub fn sync_from_scene(&mut self, store: &SceneStore) {
        if self.pending_pull_wires.is_empty() {
            return;
        }
        if store.is_empty() {
            self.pending_pull_wires.clear();
            return;
        }
        self.pending_pull_wires
            .retain(|(_, p)| store.is_live(p.target_entity_id));
    }

    /// Resolve a host `EditCommit` for an in-flight Phase A `Const` pull-spawn into its Phase B
    /// `SetComponentField` wiring command (s-1060).
    ///
    /// Returns `None` when `commit.op_id` does not match a registered pull-spawn, when Phase A
    /// was rejected by the host, or when `component_remap` does not contain `local_component_id`.
    pub fn resolve_pending_pull_wire_commit(
        &mut self,
        commit: &EditCommit,
    ) -> Option<DualEditorCommand> {
        let idx = self
            .pending_pull_wires
            .iter()
            .position(|(op_id, _)| *op_id == commit.op_id)?;
        let (_, pending) = self.pending_pull_wires.remove(idx);
        if !commit.accepted {
            return None;
        }
        let new_component_id = commit.ops.iter().find_map(|edit_op| {
            let Some(Op::SpawnPrefab(ref sp)) = edit_op.op else {
                return None;
            };
            sp.component_remap
                .iter()
                .find(|m| m.old_component_id == pending.local_component_id)
                .map(|m| m.new_component_id)
        })?;
        if new_component_id == 0 {
            return None;
        }
        Some(DualEditorCommand::SetComponentField {
            entity_id: pending.target_entity_id,
            component_id: pending.target_component_id,
            field_id: pending.field_id,
            value: PropValue::ComponentRef(new_component_id),
        })
    }

    /// Spawn a `ReadComponentField` (`Source`), `DriveField` (`Drive`), or `SetField` (`Write`)
    /// node in empty space from a `s-905` [`HeldRefGrab`] while `FluxTool` is equipped (s-1060).
    ///
    /// Fail-closed on `read_only`, locked target/packing root, non-finite ray, unsupported ref
    /// kind/field, or `ComponentRole::Logic` self-rewrite, recording local warning feedback.
    #[allow(clippy::too_many_arguments)]
    pub fn try_spawn_ref_node_at_ray(
        &mut self,
        store: &SceneStore,
        ray: Ray,
        held: HeldRefGrab,
        field_id: Option<u32>,
        mode: FormulaRefSpawnMode,
        packing_root_entity_id: Option<EntityId>,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        if !ray.origin.is_finite() || !ray.dir.is_finite() || ray.dir.length_squared() <= 1e-6 {
            return None;
        }
        let dir = ray.dir.normalize_or_zero();
        let spawn_pos = ray.origin + dir * DEFAULT_WIRE_PREVIEW_DIST_M;
        if !spawn_pos.is_finite() {
            return None;
        }

        let target_cid = match held.payload {
            GrabbedRefPayload::Component { component_id, .. } => Some(component_id),
            GrabbedRefPayload::Entity { .. } => None,
        };

        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: target_cid,
                world_pos: spawn_pos,
            });
            return None;
        }

        if let Some(root_eid) = packing_root_entity_id.filter(|&eid| eid != 0 && store.is_live(eid))
        {
            if is_entity_or_ancestor_locked(store, root_eid) {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::Locked,
                    target_component_id: target_cid,
                    world_pos: spawn_pos,
                });
                return None;
            }
        }
        if let GrabbedRefPayload::Component {
            owner_entity_id, ..
        } = held.payload
        {
            if is_entity_or_ancestor_locked(store, owner_entity_id) {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::Locked,
                    target_component_id: target_cid,
                    world_pos: spawn_pos,
                });
                return None;
            }
        }

        let is_shader_packing_root = packing_root_entity_id.is_some_and(|eid| {
            eid != 0
                && store.is_live(eid)
                && store
                    .entity_components(eid)
                    .any(|c| c.attached && c.kind == ComponentKind::ShaderRoot)
                && !store
                    .entity_components(eid)
                    .any(|c| c.attached && c.kind == ComponentKind::FormulaRoot)
        });
        if is_shader_packing_root {
            let shader_ref = match held.payload {
                GrabbedRefPayload::Entity { entity_id } => ShaderExternalRef::Entity(entity_id),
                GrabbedRefPayload::Component {
                    owner_entity_id,
                    component_id,
                    kind,
                } => ShaderExternalRef::Component {
                    owner_entity_id,
                    component_id,
                    kind,
                },
            };
            return match plan_shader_texture_ref_spawn(store, shader_ref) {
                Ok(spec) => {
                    let prefab = build_shader_param_texture_spawn_prefab(
                        store,
                        &spec,
                        spawn_pos,
                        packing_root_entity_id,
                        read_only,
                    )?;
                    self.last_feedback = None;
                    Some(DualEditorCommand::SpawnFormulaNode {
                        prefab,
                        pending_wire: None,
                    })
                }
                Err(reject) => {
                    self.last_feedback = Some(DualEditorFeedback {
                        reason: DualEditorRejectReason::ShaderExternalRef(reject),
                        target_component_id: target_cid,
                        world_pos: spawn_pos,
                    });
                    None
                }
            };
        }

        let external_ref = match held.payload {
            GrabbedRefPayload::Entity { entity_id } => FormulaExternalRef::Entity(entity_id),
            GrabbedRefPayload::Component {
                owner_entity_id,
                component_id,
                kind,
            } => FormulaExternalRef::Component {
                owner_entity_id,
                component_id,
                kind,
            },
        };

        match plan_ref_node_spawn(store, external_ref, field_id, mode) {
            Ok(spec) => {
                let prefab = build_ref_node_spawn_prefab(
                    store,
                    &spec,
                    spawn_pos,
                    packing_root_entity_id,
                    read_only,
                )?;
                self.last_feedback = None;
                Some(DualEditorCommand::SpawnFormulaNode {
                    prefab,
                    pending_wire: None,
                })
            }
            Err(reject) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::RefSpawn(reject),
                    target_component_id: target_cid,
                    world_pos: spawn_pos,
                });
                None
            }
        }
    }

    pub(super) fn finish_shader_empty_space_pull_spawn(
        &mut self,
        store: &SceneStore,
        drag: WireDrag,
        read_only: bool,
    ) -> Option<DualEditorCommand> {
        if read_only {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ReadOnly,
                target_component_id: Some(drag.anchor_component_id),
                world_pos: drag.tip_world_pos,
            });
            return None;
        }
        if is_entity_or_ancestor_locked(store, drag.anchor_owner_entity_id)
            || is_entity_or_ancestor_locked(store, drag.anchor_root_entity_id)
        {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::Locked,
                target_component_id: Some(drag.anchor_component_id),
                world_pos: drag.tip_world_pos,
            });
            return None;
        }
        let slot = match drag.anchor {
            WireDragAnchor::Input(FormulaInputPort::DataIn(slot)) => slot,
            WireDragAnchor::Input(FormulaInputPort::ImpulseIn) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::ShaderPullSpawn(
                        ShaderPullSpawnReject::UnsupportedPort,
                    ),
                    target_component_id: Some(drag.anchor_component_id),
                    world_pos: drag.tip_world_pos,
                });
                return None;
            }
            WireDragAnchor::Output(_) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::ShaderPullSpawn(
                        ShaderPullSpawnReject::UnsupportedPort,
                    ),
                    target_component_id: Some(drag.anchor_component_id),
                    world_pos: drag.tip_world_pos,
                });
                return None;
            }
        };
        let Some(sgraph) = shader_graph_for_root(store, drag.anchor_root_entity_id) else {
            self.last_feedback = Some(DualEditorFeedback {
                reason: DualEditorRejectReason::ShaderPullSpawn(
                    ShaderPullSpawnReject::NodeNotFound,
                ),
                target_component_id: Some(drag.anchor_component_id),
                world_pos: drag.tip_world_pos,
            });
            return None;
        };
        match plan_shader_pull_input_const(
            &sgraph,
            drag.anchor_component_id,
            ShaderInputPort::DataIn(slot),
        ) {
            Ok(plan) => {
                let (prefab, pending) =
                    build_shader_pull_const_prefab(store, &plan, drag.tip_world_pos, read_only)?;
                self.last_feedback = None;
                Some(DualEditorCommand::SpawnFormulaNode {
                    prefab,
                    pending_wire: Some(pending),
                })
            }
            Err(reject) => {
                self.last_feedback = Some(DualEditorFeedback {
                    reason: DualEditorRejectReason::ShaderPullSpawn(reject),
                    target_component_id: Some(drag.anchor_component_id),
                    world_pos: drag.tip_world_pos,
                });
                None
            }
        }
    }
}
