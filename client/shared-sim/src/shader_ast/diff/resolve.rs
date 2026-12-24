//! Deferred Phase B batch operations, node-field delta emission, and Phase A remap resolution (s-1051).
//!
//! Guarantees:
//! - Resolves every symbolic local ID against host `entity_remap` / `component_remap` tables
//!   fail-closed (`ShaderDiffError::InvalidRemap` on missing or zero mapping).
//! - Separates internal spawned-node references (remapped atomically inside Phase A `EditSpawnPrefab`)
//!   from external `Texture2D` / pre-existing `ShaderNode` references (written in Phase B `apply_batch`).
//!
//! Non-guarantees:
//! - Node matching or top-level Phase A Prefab assembly (see `matcher` and `plan`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, EditDespawn, EditOp, EditReparent, EditSetComponentEnabled, EditSetField,
    PrefabSpawnProp, MAX_EDIT_BATCH_OPS,
};

use super::super::graph::ShaderGraphNode;
use super::encode::{
    build_spawn_shader_node_props, encode_set_field_bytes, existing_field_matches,
    validate_const_f32x4, validate_param_range,
};
use super::error::ShaderDiffError;
use crate::scene_store::{ComponentId, ComponentRecord, EntityId, PropValue};

const INPUT_FIELD_IDS: [u32; 4] = [
    edit_field_id::SHADER_NODE_IN_A,
    edit_field_id::SHADER_NODE_IN_B,
    edit_field_id::SHADER_NODE_IN_C,
    edit_field_id::SHADER_NODE_IN_D,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NodeTarget {
    Existing(EntityId),
    SpawnedLocal(EntityId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompTarget {
    Existing(ComponentId),
    SpawnedLocal(ComponentId),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum DeferredPropValue {
    Literal(PropValue),
    CompRef(CompTarget),
    ExternalCompRef(ComponentId),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum DeferredBatchOp {
    ReparentSpawned {
        child_local_eid: EntityId,
        expected_parent_local_eid: EntityId,
        new_parent_eid: EntityId,
    },
    SetNodeName {
        target: NodeTarget,
        name: String,
    },
    SetShaderField {
        entity: NodeTarget,
        component: CompTarget,
        field_id: u32,
        value: DeferredPropValue,
    },
    SetComponentEnabled {
        component_id: ComponentId,
        enabled: bool,
    },
    DespawnExisting {
        entity_id: EntityId,
    },
}

/// Resolve symbolic Phase B ops into concrete wire [`EditOp`]s using host `EditCommit` remaps.
pub(super) fn resolve_deferred_phase_b_ops(
    phase_b_ops: &[DeferredBatchOp],
    entity_remap: &[(EntityId, EntityId)],
    component_remap: &[(ComponentId, ComponentId)],
) -> Result<Vec<EditOp>, ShaderDiffError> {
    if phase_b_ops.len() > MAX_EDIT_BATCH_OPS {
        return Err(ShaderDiffError::BatchLimitExceeded {
            op_count: phase_b_ops.len(),
            max: MAX_EDIT_BATCH_OPS,
        });
    }
    let eid_map: BTreeMap<EntityId, EntityId> = entity_remap.iter().copied().collect();
    let cid_map: BTreeMap<ComponentId, ComponentId> = component_remap.iter().copied().collect();

    let resolve_entity = |target: NodeTarget| -> Result<EntityId, ShaderDiffError> {
        match target {
            NodeTarget::Existing(eid) => Ok(eid),
            NodeTarget::SpawnedLocal(local) => {
                let &real = eid_map
                    .get(&local)
                    .ok_or_else(|| ShaderDiffError::InvalidRemap {
                        detail: format!("missing entity_remap for local entity {local}"),
                    })?;
                if real == 0 {
                    return Err(ShaderDiffError::InvalidRemap {
                        detail: format!("zero entity_remap for local entity {local}"),
                    });
                }
                Ok(real)
            }
        }
    };
    let resolve_comp = |target: CompTarget| -> Result<ComponentId, ShaderDiffError> {
        match target {
            CompTarget::Existing(cid) => Ok(cid),
            CompTarget::SpawnedLocal(local) => {
                let &real = cid_map
                    .get(&local)
                    .ok_or_else(|| ShaderDiffError::InvalidRemap {
                        detail: format!("missing component_remap for local comp {local}"),
                    })?;
                if real == 0 {
                    return Err(ShaderDiffError::InvalidRemap {
                        detail: format!("zero component_remap for local comp {local}"),
                    });
                }
                Ok(real)
            }
        }
    };

    let mut ops = Vec::with_capacity(phase_b_ops.len());
    for item in phase_b_ops {
        match item {
            DeferredBatchOp::ReparentSpawned {
                child_local_eid,
                expected_parent_local_eid,
                new_parent_eid,
            } => {
                let child = resolve_entity(NodeTarget::SpawnedLocal(*child_local_eid))?;
                let expected_parent =
                    resolve_entity(NodeTarget::SpawnedLocal(*expected_parent_local_eid))?;
                ops.push(EditOp {
                    op: Some(Op::Reparent(EditReparent {
                        child_entity_id: child,
                        new_parent_entity_id: *new_parent_eid,
                        expected_parent_entity_id: expected_parent,
                    })),
                });
            }
            DeferredBatchOp::SetNodeName { target, name } => {
                let eid = resolve_entity(*target)?;
                let bytes = encode_set_field_bytes(
                    edit_field_id::NODE_NAME,
                    &PropValue::Bytes(name.as_bytes().to_vec()),
                )?;
                ops.push(EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: eid,
                        field_id: edit_field_id::NODE_NAME,
                        value: bytes,
                        expected_value_hash: Vec::new(),
                        component_id: 0,
                    })),
                });
            }
            DeferredBatchOp::SetShaderField {
                entity,
                component,
                field_id,
                value,
            } => {
                let eid = resolve_entity(*entity)?;
                let cid = resolve_comp(*component)?;
                let prop = match value {
                    DeferredPropValue::Literal(v) => v.clone(),
                    DeferredPropValue::CompRef(t) => PropValue::ComponentRef(resolve_comp(*t)?),
                    DeferredPropValue::ExternalCompRef(c) => PropValue::ComponentRef(*c),
                };
                let bytes = encode_set_field_bytes(*field_id, &prop)?;
                ops.push(EditOp {
                    op: Some(Op::SetField(EditSetField {
                        entity_id: eid,
                        field_id: *field_id,
                        value: bytes,
                        expected_value_hash: Vec::new(),
                        component_id: cid,
                    })),
                });
            }
            DeferredBatchOp::SetComponentEnabled {
                component_id,
                enabled,
            } => {
                ops.push(EditOp {
                    op: Some(Op::SetComponentEnabled(EditSetComponentEnabled {
                        component_id: *component_id,
                        enabled: *enabled,
                    })),
                });
            }
            DeferredBatchOp::DespawnExisting { entity_id } => {
                ops.push(EditOp {
                    op: Some(Op::Despawn(EditDespawn {
                        entity_id: *entity_id,
                    })),
                });
            }
        }
    }
    Ok(ops)
}

/// Build Phase A `PrefabSpawnProp`s for a newly spawned `ShaderNode`, pushing any external
/// `Texture2D` or pre-existing `ShaderNode` reference ports onto `phase_b_ops`.
pub(super) fn build_spawned_node_component_props(
    dnode: &ShaderGraphNode,
    local_eid: EntityId,
    local_cid: ComponentId,
    desired_cid_to_comp: &BTreeMap<ComponentId, CompTarget>,
    phase_b_ops: &mut Vec<DeferredBatchOp>,
) -> Result<Vec<PrefabSpawnProp>, ShaderDiffError> {
    let mut deferred_comp_field = |field_id: u32, value: DeferredPropValue| {
        phase_b_ops.push(DeferredBatchOp::SetShaderField {
            entity: NodeTarget::SpawnedLocal(local_eid),
            component: CompTarget::SpawnedLocal(local_cid),
            field_id,
            value,
        });
    };

    let mut inputs_local = [0 as ComponentId; 4];
    for (port_idx, &raw_cid) in dnode.inputs.iter().enumerate() {
        if raw_cid == 0 {
            continue;
        }
        let field_id = INPUT_FIELD_IDS[port_idx];
        match desired_cid_to_comp.get(&raw_cid).copied() {
            Some(CompTarget::SpawnedLocal(target_local)) => {
                inputs_local[port_idx] = target_local;
            }
            Some(CompTarget::Existing(existing_cid)) => {
                deferred_comp_field(
                    field_id,
                    DeferredPropValue::CompRef(CompTarget::Existing(existing_cid)),
                );
            }
            None => {
                deferred_comp_field(field_id, DeferredPropValue::ExternalCompRef(raw_cid));
            }
        }
    }

    // `SHADER_NODE_TEXTURE_REF` always targets an external `Texture2D` component.
    if dnode.texture_ref != 0 {
        deferred_comp_field(
            edit_field_id::SHADER_NODE_TEXTURE_REF,
            DeferredPropValue::ExternalCompRef(dnode.texture_ref),
        );
    }

    build_spawn_shader_node_props(dnode, inputs_local)
}

/// Emit minimal delta `SetField` ops for a matched existing `ShaderNode`.
pub(super) fn emit_existing_node_field_deltas(
    enode: &ShaderGraphNode,
    comp_rec: &ComponentRecord,
    dnode: &ShaderGraphNode,
    desired_cid_to_comp: &BTreeMap<ComponentId, CompTarget>,
    phase_b_ops: &mut Vec<DeferredBatchOp>,
) -> Result<(), ShaderDiffError> {
    let const_f32x4 = validate_const_f32x4(dnode.const_f32x4)?;
    let param_range = validate_param_range(dnode.param_range)?;
    let entity = NodeTarget::Existing(enode.owner_entity_id);
    let component = CompTarget::Existing(enode.component_id);

    let mut push_literal_if_changed = |field_id: u32, desired_val: PropValue| {
        if !existing_field_matches(comp_rec, field_id, &desired_val) {
            phase_b_ops.push(DeferredBatchOp::SetShaderField {
                entity,
                component,
                field_id,
                value: DeferredPropValue::Literal(desired_val),
            });
        }
    };

    push_literal_if_changed(
        edit_field_id::SHADER_NODE_OP,
        PropValue::U32(dnode.op as u32),
    );
    push_literal_if_changed(
        edit_field_id::SHADER_NODE_VALUE_TYPE,
        PropValue::U32(dnode.value_type as u32),
    );
    push_literal_if_changed(
        edit_field_id::SHADER_NODE_CONST_F32X4,
        PropValue::F32x4(const_f32x4),
    );
    push_literal_if_changed(
        edit_field_id::SHADER_NODE_PARAM_RANGE,
        PropValue::F32x4(param_range),
    );
    push_literal_if_changed(
        edit_field_id::SHADER_NODE_PARAM_U32,
        PropValue::U32(dnode.param_u32),
    );

    for (port_idx, &raw_cid) in dnode.inputs.iter().enumerate() {
        let field_id = INPUT_FIELD_IDS[port_idx];
        if raw_cid == 0 {
            if !existing_field_matches(comp_rec, field_id, &PropValue::ComponentRef(0)) {
                phase_b_ops.push(DeferredBatchOp::SetShaderField {
                    entity,
                    component,
                    field_id,
                    value: DeferredPropValue::Literal(PropValue::ComponentRef(0)),
                });
            }
            continue;
        }
        match desired_cid_to_comp.get(&raw_cid).copied() {
            Some(CompTarget::Existing(target_cid)) => {
                if !existing_field_matches(comp_rec, field_id, &PropValue::ComponentRef(target_cid))
                {
                    phase_b_ops.push(DeferredBatchOp::SetShaderField {
                        entity,
                        component,
                        field_id,
                        value: DeferredPropValue::CompRef(CompTarget::Existing(target_cid)),
                    });
                }
            }
            Some(CompTarget::SpawnedLocal(local_cid)) => {
                phase_b_ops.push(DeferredBatchOp::SetShaderField {
                    entity,
                    component,
                    field_id,
                    value: DeferredPropValue::CompRef(CompTarget::SpawnedLocal(local_cid)),
                });
            }
            None => {
                if !existing_field_matches(comp_rec, field_id, &PropValue::ComponentRef(raw_cid)) {
                    phase_b_ops.push(DeferredBatchOp::SetShaderField {
                        entity,
                        component,
                        field_id,
                        value: DeferredPropValue::ExternalCompRef(raw_cid),
                    });
                }
            }
        }
    }

    // `SHADER_NODE_TEXTURE_REF` is always an external `Texture2D` component ref.
    let tex_field = edit_field_id::SHADER_NODE_TEXTURE_REF;
    if !existing_field_matches(
        comp_rec,
        tex_field,
        &PropValue::ComponentRef(dnode.texture_ref),
    ) {
        let value = if dnode.texture_ref == 0 {
            DeferredPropValue::Literal(PropValue::ComponentRef(0))
        } else {
            DeferredPropValue::ExternalCompRef(dnode.texture_ref)
        };
        phase_b_ops.push(DeferredBatchOp::SetShaderField {
            entity,
            component,
            field_id: tex_field,
            value,
        });
    }

    Ok(())
}
