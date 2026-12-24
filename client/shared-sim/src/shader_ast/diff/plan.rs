//! Two-path Shader AST Diff Apply planner (`EditSpawnPrefab` + S13 `apply_batch` · s-1051).
//!
//! Guarantees:
//! - Existing-only updates/deletes emit zero Phase A ops and a single S13 `apply_batch`
//!   (`<= MAX_EDIT_BATCH_OPS = 32`, fail-closed on overflow).
//! - Additions build a single Phase A `EditSpawnPrefab` carrying all new child Slots, `ShaderNode`
//!   components, initial non-external properties, and internal node-to-node references, while
//!   pre-validating the exact Phase B `apply_batch` op count (`<= MAX_EDIT_BATCH_OPS`) BEFORE
//!   emitting Phase A.
//! - Automatically switches an existing `ShaderRoot`'s `SHADER_ROOT_MODE` to `ShaderMode::DualAst`
//!   in Phase B when it is not already `DualAst` so applied DSL graphs compile and render cleanly.
//! - [`ShaderDiffPlan::resolve_phase_b_ops`] resolves all symbolic local IDs against host
//!   `EditCommit` `entity_remap` / `component_remap` tables fail-closed.
//!
//! Non-guarantees:
//! - Transport signing, SoftLease acquisition, or single-`scene_rev` atomicity across Phase A + B.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

use alchemy_protocol::{
    edit_field_id, is_valid_node_name, EditOp, EditSpawnPrefab, PrefabSpawnComponent,
    PrefabSpawnNode, MAX_EDIT_BATCH_OPS, MAX_PREFAB_SPAWN_COMPONENTS, MAX_PREFAB_SPAWN_NODES,
};

use super::super::dsl::parse_shader_dsl;
use super::super::graph::ShaderGraph;
use super::encode::is_named_shader_op;
use super::error::ShaderDiffError;
use super::matcher::{extract_shader_root_graph, match_shader_nodes};
use super::resolve::{
    build_spawned_node_component_props, emit_existing_node_field_deltas,
    resolve_deferred_phase_b_ops, CompTarget, DeferredBatchOp, DeferredPropValue, NodeTarget,
};
use crate::scene_store::{
    prop_value_to_spawn_proto, ComponentId, ComponentKind, EntityId, PropValue, SceneStore,
    ShaderMode, SHADER_ROOT_SCHEMA_VERSION_V1,
};

/// Deterministic two-phase apply plan produced from a Shader AST diff (s-1051).
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderDiffPlan {
    /// Target existing `ShaderRoot` entity ID (`None` when creating a brand-new `ShaderRoot`).
    pub root_entity_id: Option<EntityId>,
    /// Phase A `EditSpawnPrefab` payload (present iff new nodes or a new root are spawned).
    pub phase_a_spawn: Option<EditSpawnPrefab>,
    /// Symbolic Phase B ops (exact count validated `<= MAX_EDIT_BATCH_OPS` at plan time).
    phase_b_ops: Vec<DeferredBatchOp>,
    /// Number of existing child Slots preserved in place.
    pub matched_count: usize,
    /// Number of newly added `ShaderNode` child Slots.
    pub added_count: usize,
    /// Number of obsolete child Slots scheduled for `Despawn`.
    pub removed_count: usize,
}

impl ShaderDiffPlan {
    /// True when the desired AST already matches the live `ShaderRoot` with zero Ops required.
    #[inline]
    pub fn is_noop(&self) -> bool {
        self.phase_a_spawn.is_none() && self.phase_b_ops.is_empty()
    }

    /// Exact number of S13 `apply_batch` Ops that Phase B will emit (always `<= MAX_EDIT_BATCH_OPS`).
    #[inline]
    pub fn phase_b_op_count(&self) -> usize {
        self.phase_b_ops.len()
    }

    /// Resolve Phase B symbolic ops into concrete wire [`EditOp`]s using the host `EditCommit`
    /// `entity_remap` and `component_remap` tables from Phase A (empty slices when `phase_a_spawn`
    /// is `None`).
    pub fn resolve_phase_b_ops(
        &self,
        entity_remap: &[(EntityId, EntityId)],
        component_remap: &[(ComponentId, ComponentId)],
    ) -> Result<Vec<EditOp>, ShaderDiffError> {
        resolve_deferred_phase_b_ops(&self.phase_b_ops, entity_remap, component_remap)
    }
}

/// Parse Shader DSL `text` and plan a two-phase diff apply against an existing `ShaderRoot` (s-1051).
pub fn plan_shader_text_diff(
    store: &SceneStore,
    root_entity_id: EntityId,
    text: &str,
) -> Result<ShaderDiffPlan, ShaderDiffError> {
    let desired = parse_shader_dsl(text)?;
    plan_shader_diff_for_existing_root(store, root_entity_id, &desired)
}

/// Plan a deterministic two-phase diff apply between an existing `ShaderRoot`'s live child Slots
/// in `store` and a `desired` [`ShaderGraph`] (s-1051).
pub fn plan_shader_diff_for_existing_root(
    store: &SceneStore,
    root_entity_id: EntityId,
    desired: &ShaderGraph,
) -> Result<ShaderDiffPlan, ShaderDiffError> {
    let existing_graph =
        extract_shader_root_graph(store, root_entity_id).ok_or(ShaderDiffError::RootNotFound {
            entity_id: root_entity_id,
        })?;
    if !desired.is_valid() {
        return Err(ShaderDiffError::InvalidPayload {
            detail: "desired ShaderGraph failed validation".to_owned(),
        });
    }
    if !existing_graph.quarantined_nodes.is_empty() {
        return Err(ShaderDiffError::InvalidPayload {
            detail: format!(
                "existing ShaderRoot contains {} quarantined ShaderNode(s); repair before diff apply",
                existing_graph.quarantined_nodes.len()
            ),
        });
    }

    let existing_nodes = &existing_graph.nodes;
    let mut seen_owner_eids: BTreeSet<EntityId> = BTreeSet::new();
    for enode in existing_nodes {
        if !seen_owner_eids.insert(enode.owner_entity_id) {
            return Err(ShaderDiffError::InvalidPayload {
                detail: format!(
                    "multiple ShaderNode components share child Slot {}",
                    enode.owner_entity_id
                ),
            });
        }
    }
    let desired_nodes = &desired.nodes;
    let matching = match_shader_nodes(existing_nodes, desired_nodes);

    let mut desired_cid_to_comp: BTreeMap<ComponentId, CompTarget> = BTreeMap::new();
    let mut desired_idx_to_local: BTreeMap<usize, (EntityId, ComponentId)> = BTreeMap::new();

    for &(ei, di) in &matching.matched {
        desired_cid_to_comp.insert(
            desired_nodes[di].component_id,
            CompTarget::Existing(existing_nodes[ei].component_id),
        );
    }
    for (slot_offset, &di) in matching.added_desired.iter().enumerate() {
        let local_eid = (slot_offset as EntityId) + 1;
        let local_cid = (slot_offset as ComponentId) + 1;
        desired_idx_to_local.insert(di, (local_eid, local_cid));
        desired_cid_to_comp.insert(
            desired_nodes[di].component_id,
            CompTarget::SpawnedLocal(local_cid),
        );
    }

    let mut phase_b_ops: Vec<DeferredBatchOp> = Vec::new();

    if existing_graph.root.mode != ShaderMode::DualAst {
        phase_b_ops.push(DeferredBatchOp::SetShaderField {
            entity: NodeTarget::Existing(root_entity_id),
            component: CompTarget::Existing(existing_graph.root.root_component_id),
            field_id: edit_field_id::SHADER_ROOT_MODE,
            value: DeferredPropValue::Literal(PropValue::U32(ShaderMode::DualAst as u32)),
        });
    }

    let phase_a_spawn = if matching.added_desired.is_empty() {
        None
    } else {
        let node_count = matching.added_desired.len();
        if node_count > MAX_PREFAB_SPAWN_NODES || node_count > MAX_PREFAB_SPAWN_COMPONENTS {
            return Err(ShaderDiffError::PrefabLimitExceeded {
                nodes: node_count,
                max_nodes: MAX_PREFAB_SPAWN_NODES,
                components: node_count,
                max_components: MAX_PREFAB_SPAWN_COMPONENTS,
            });
        }
        let mut prefab_nodes = Vec::with_capacity(node_count);
        let mut prefab_components = Vec::with_capacity(node_count);

        for (slot_offset, &di) in matching.added_desired.iter().enumerate() {
            let dnode = &desired_nodes[di];
            let (local_eid, local_cid) = desired_idx_to_local[&di];
            let parent_local_id = if slot_offset == 0 { 0 } else { 1 };
            if slot_offset > 0 {
                phase_b_ops.push(DeferredBatchOp::ReparentSpawned {
                    child_local_eid: local_eid,
                    expected_parent_local_eid: 1,
                    new_parent_eid: root_entity_id,
                });
            }

            let mut node_props = Vec::new();
            if is_named_shader_op(dnode.op) && !dnode.name.is_empty() {
                if !is_valid_node_name(&dnode.name) {
                    return Err(ShaderDiffError::InvalidPayload {
                        detail: format!("invalid node name '{}'", dnode.name),
                    });
                }
                node_props.push(prop_value_to_spawn_proto(
                    edit_field_id::NODE_NAME,
                    &PropValue::Bytes(dnode.name.as_bytes().to_vec()),
                ));
            }
            prefab_nodes.push(make_identity_prefab_node(
                local_eid,
                parent_local_id,
                node_props,
            ));

            let comp_props = build_spawned_node_component_props(
                dnode,
                local_eid,
                local_cid,
                &desired_cid_to_comp,
                &mut phase_b_ops,
            )?;
            prefab_components.push(PrefabSpawnComponent {
                local_component_id: local_cid,
                owner_local_id: local_eid,
                component_kind: ComponentKind::ShaderNode as u32,
                enabled: dnode.enabled,
                props: comp_props,
            });
        }

        Some(EditSpawnPrefab {
            parent_entity_id: root_entity_id,
            offset_x: 0.0,
            offset_y: 0.0,
            offset_z: 0.0,
            root_local_entity_id: 1,
            nodes: prefab_nodes,
            components: prefab_components,
            spawn_ticket: String::new(),
            new_root_entity_id: 0,
            entity_remap: Vec::new(),
            component_remap: Vec::new(),
        })
    };

    for &(ei, di) in &matching.matched {
        let enode = &existing_nodes[ei];
        let dnode = &desired_nodes[di];
        let Some(comp_rec) = store.component(enode.component_id) else {
            return Err(ShaderDiffError::InvalidPayload {
                detail: format!("missing existing component {}", enode.component_id),
            });
        };

        if is_named_shader_op(dnode.op) && enode.name != dnode.name {
            if !is_valid_node_name(&dnode.name) {
                return Err(ShaderDiffError::InvalidPayload {
                    detail: format!("invalid node name '{}'", dnode.name),
                });
            }
            phase_b_ops.push(DeferredBatchOp::SetNodeName {
                target: NodeTarget::Existing(enode.owner_entity_id),
                name: dnode.name.clone(),
            });
        }

        if enode.enabled != dnode.enabled {
            phase_b_ops.push(DeferredBatchOp::SetComponentEnabled {
                component_id: enode.component_id,
                enabled: dnode.enabled,
            });
        }

        emit_existing_node_field_deltas(
            enode,
            comp_rec,
            dnode,
            &desired_cid_to_comp,
            &mut phase_b_ops,
        )?;
    }

    let matched_owner_eids: BTreeSet<EntityId> = matching
        .matched
        .iter()
        .map(|&(ei, _)| existing_nodes[ei].owner_entity_id)
        .collect();
    let mut despawned_eids: BTreeSet<EntityId> = BTreeSet::new();
    for &ei in &matching.removed_existing {
        let eid = existing_nodes[ei].owner_entity_id;
        if !matched_owner_eids.contains(&eid) && despawned_eids.insert(eid) {
            phase_b_ops.push(DeferredBatchOp::DespawnExisting { entity_id: eid });
        }
    }

    if phase_b_ops.len() > MAX_EDIT_BATCH_OPS {
        return Err(ShaderDiffError::BatchLimitExceeded {
            op_count: phase_b_ops.len(),
            max: MAX_EDIT_BATCH_OPS,
        });
    }

    Ok(ShaderDiffPlan {
        root_entity_id: Some(root_entity_id),
        phase_a_spawn,
        phase_b_ops,
        matched_count: matching.matched.len(),
        added_count: matching.added_desired.len(),
        removed_count: matching.removed_existing.len(),
    })
}

/// Plan creation of a brand-new `ShaderRoot` Slot plus all child `ShaderNode` Slots under
/// `parent_entity_id` (`0` = scene root) in a single atomic Phase A `EditSpawnPrefab` (s-1051).
pub fn plan_shader_create_new_root(
    parent_entity_id: EntityId,
    root_name: &str,
    desired: &ShaderGraph,
) -> Result<ShaderDiffPlan, ShaderDiffError> {
    if !desired.is_valid() {
        return Err(ShaderDiffError::InvalidPayload {
            detail: "desired ShaderGraph failed validation".to_owned(),
        });
    }
    let total_nodes = 1 + desired.nodes.len();
    let total_comps = 1 + desired.nodes.len();
    if total_nodes > MAX_PREFAB_SPAWN_NODES || total_comps > MAX_PREFAB_SPAWN_COMPONENTS {
        return Err(ShaderDiffError::PrefabLimitExceeded {
            nodes: total_nodes,
            max_nodes: MAX_PREFAB_SPAWN_NODES,
            components: total_comps,
            max_components: MAX_PREFAB_SPAWN_COMPONENTS,
        });
    }

    let mut desired_cid_to_comp: BTreeMap<ComponentId, CompTarget> = BTreeMap::new();
    for (idx, dnode) in desired.nodes.iter().enumerate() {
        let local_cid = (idx as ComponentId) + 2;
        desired_cid_to_comp.insert(dnode.component_id, CompTarget::SpawnedLocal(local_cid));
    }

    let mut prefab_nodes = Vec::with_capacity(total_nodes);
    let mut prefab_components = Vec::with_capacity(total_comps);
    let mut phase_b_ops: Vec<DeferredBatchOp> = Vec::new();

    let mut root_props = Vec::new();
    if !root_name.is_empty() {
        if !is_valid_node_name(root_name) {
            return Err(ShaderDiffError::InvalidPayload {
                detail: format!("invalid root name '{root_name}'"),
            });
        }
        root_props.push(prop_value_to_spawn_proto(
            edit_field_id::NODE_NAME,
            &PropValue::Bytes(root_name.as_bytes().to_vec()),
        ));
    }
    prefab_nodes.push(make_identity_prefab_node(1, 0, root_props));
    prefab_components.push(PrefabSpawnComponent {
        local_component_id: 1,
        owner_local_id: 1,
        component_kind: ComponentKind::ShaderRoot as u32,
        enabled: true,
        props: vec![
            prop_value_to_spawn_proto(
                edit_field_id::SHADER_ROOT_MODE,
                &PropValue::U32(ShaderMode::DualAst as u32),
            ),
            prop_value_to_spawn_proto(edit_field_id::SHADER_ROOT_UNPACKED, &PropValue::Bool(false)),
            prop_value_to_spawn_proto(
                edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
                &PropValue::U32(SHADER_ROOT_SCHEMA_VERSION_V1),
            ),
        ],
    });

    for (idx, dnode) in desired.nodes.iter().enumerate() {
        let local_eid = (idx as EntityId) + 2;
        let local_cid = (idx as ComponentId) + 2;
        let mut node_props = Vec::new();
        if is_named_shader_op(dnode.op) && !dnode.name.is_empty() {
            if !is_valid_node_name(&dnode.name) {
                return Err(ShaderDiffError::InvalidPayload {
                    detail: format!("invalid node name '{}'", dnode.name),
                });
            }
            node_props.push(prop_value_to_spawn_proto(
                edit_field_id::NODE_NAME,
                &PropValue::Bytes(dnode.name.as_bytes().to_vec()),
            ));
        }
        prefab_nodes.push(make_identity_prefab_node(local_eid, 1, node_props));

        let comp_props = build_spawned_node_component_props(
            dnode,
            local_eid,
            local_cid,
            &desired_cid_to_comp,
            &mut phase_b_ops,
        )?;
        prefab_components.push(PrefabSpawnComponent {
            local_component_id: local_cid,
            owner_local_id: local_eid,
            component_kind: ComponentKind::ShaderNode as u32,
            enabled: dnode.enabled,
            props: comp_props,
        });
    }

    if phase_b_ops.len() > MAX_EDIT_BATCH_OPS {
        return Err(ShaderDiffError::BatchLimitExceeded {
            op_count: phase_b_ops.len(),
            max: MAX_EDIT_BATCH_OPS,
        });
    }

    Ok(ShaderDiffPlan {
        root_entity_id: None,
        phase_a_spawn: Some(EditSpawnPrefab {
            parent_entity_id,
            offset_x: 0.0,
            offset_y: 0.0,
            offset_z: 0.0,
            root_local_entity_id: 1,
            nodes: prefab_nodes,
            components: prefab_components,
            spawn_ticket: String::new(),
            new_root_entity_id: 0,
            entity_remap: Vec::new(),
            component_remap: Vec::new(),
        }),
        phase_b_ops,
        matched_count: 0,
        added_count: desired.nodes.len(),
        removed_count: 0,
    })
}

fn make_identity_prefab_node(
    local_entity_id: EntityId,
    parent_local_id: EntityId,
    props: Vec<alchemy_protocol::PrefabSpawnProp>,
) -> PrefabSpawnNode {
    PrefabSpawnNode {
        local_entity_id,
        parent_local_id,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        props,
        blake3: String::new(),
    }
}
