//! Deferred Phase B batch operations, node-field delta emission, and Phase A remap resolution (s-912).
//!
//! Guarantees:
//! - Resolves every symbolic local ID against host `entity_remap` / `component_remap` tables
//!   fail-closed (`FormulaDiffError::InvalidRemap` on missing or zero mapping).
//! - Separates internal spawned-node references (remapped atomically inside Phase A `EditSpawnPrefab`)
//!   from external/existing references (written in Phase B `apply_batch`).
//!
//! Non-guarantees:
//! - Node matching or top-level Phase A Prefab assembly (see `matcher` and `plan`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use alchemy_protocol::edit_op::Op;
use alchemy_protocol::{
    edit_field_id, EditDespawn, EditOp, EditReparent, EditSetField, PrefabSpawnProp,
    MAX_EDIT_BATCH_OPS,
};

use super::super::ast::FormulaGraphNode;
use super::encode::{
    build_spawn_formula_node_props, const_payload_from_value, encode_set_field_bytes,
    existing_field_matches, in_a_is_external_component, target_component_is_internal_node,
};
use super::error::FormulaDiffError;
use crate::scene_store::{ComponentId, ComponentRecord, EntityId, PropValue};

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
    ExternalEntityRef(EntityId),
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
    SetFormulaField {
        entity: NodeTarget,
        component: CompTarget,
        field_id: u32,
        value: DeferredPropValue,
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
) -> Result<Vec<EditOp>, FormulaDiffError> {
    if phase_b_ops.len() > MAX_EDIT_BATCH_OPS {
        return Err(FormulaDiffError::BatchLimitExceeded {
            op_count: phase_b_ops.len(),
            max: MAX_EDIT_BATCH_OPS,
        });
    }
    let eid_map: BTreeMap<EntityId, EntityId> = entity_remap.iter().copied().collect();
    let cid_map: BTreeMap<ComponentId, ComponentId> = component_remap.iter().copied().collect();

    let resolve_entity = |target: NodeTarget| -> Result<EntityId, FormulaDiffError> {
        match target {
            NodeTarget::Existing(eid) => Ok(eid),
            NodeTarget::SpawnedLocal(local) => {
                let &real = eid_map
                    .get(&local)
                    .ok_or_else(|| FormulaDiffError::InvalidRemap {
                        detail: format!("missing entity_remap for local entity {local}"),
                    })?;
                if real == 0 {
                    return Err(FormulaDiffError::InvalidRemap {
                        detail: format!("zero entity_remap for local entity {local}"),
                    });
                }
                Ok(real)
            }
        }
    };
    let resolve_comp = |target: CompTarget| -> Result<ComponentId, FormulaDiffError> {
        match target {
            CompTarget::Existing(cid) => Ok(cid),
            CompTarget::SpawnedLocal(local) => {
                let &real = cid_map
                    .get(&local)
                    .ok_or_else(|| FormulaDiffError::InvalidRemap {
                        detail: format!("missing component_remap for local comp {local}"),
                    })?;
                if real == 0 {
                    return Err(FormulaDiffError::InvalidRemap {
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
            DeferredBatchOp::SetFormulaField {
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
                    DeferredPropValue::ExternalEntityRef(e) => PropValue::EntityRef(*e),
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

/// Build Phase A `PrefabSpawnProp`s for a newly spawned `FormulaNode`, pushing any external or
/// existing-node reference ports onto `phase_b_ops`.
pub(super) fn build_spawned_node_component_props(
    dnode: &FormulaGraphNode,
    local_eid: EntityId,
    local_cid: ComponentId,
    desired_cid_to_comp: &BTreeMap<ComponentId, CompTarget>,
    phase_b_ops: &mut Vec<DeferredBatchOp>,
) -> Result<Vec<PrefabSpawnProp>, FormulaDiffError> {
    let mut deferred_comp_field = |field_id: u32, value: DeferredPropValue| {
        phase_b_ops.push(DeferredBatchOp::SetFormulaField {
            entity: NodeTarget::SpawnedLocal(local_eid),
            component: CompTarget::SpawnedLocal(local_cid),
            field_id,
            value,
        });
    };

    let mut classify_port =
        |field_id: u32, raw_cid: ComponentId, is_external: bool| -> ComponentId {
            if raw_cid == 0 {
                return 0;
            }
            if is_external {
                deferred_comp_field(field_id, DeferredPropValue::ExternalCompRef(raw_cid));
                return 0;
            }
            match desired_cid_to_comp.get(&raw_cid).copied() {
                Some(CompTarget::SpawnedLocal(target_local)) => target_local,
                Some(CompTarget::Existing(existing_cid)) => {
                    deferred_comp_field(
                        field_id,
                        DeferredPropValue::CompRef(CompTarget::Existing(existing_cid)),
                    );
                    0
                }
                None => {
                    deferred_comp_field(field_id, DeferredPropValue::ExternalCompRef(raw_cid));
                    0
                }
            }
        };

    let in_a_local = classify_port(
        edit_field_id::FORMULA_NODE_IN_A,
        dnode.in_a,
        in_a_is_external_component(dnode.op),
    );
    let in_b_local = classify_port(edit_field_id::FORMULA_NODE_IN_B, dnode.in_b, false);
    let in_c_local = classify_port(edit_field_id::FORMULA_NODE_IN_C, dnode.in_c, false);
    let impulse_in_local = classify_port(
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        dnode.impulse_in,
        false,
    );
    let target_comp_local = classify_port(
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        dnode.target_component,
        !target_component_is_internal_node(dnode.op),
    );

    if dnode.source_entity != 0 {
        deferred_comp_field(
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            DeferredPropValue::ExternalEntityRef(dnode.source_entity),
        );
    }
    if dnode.target_entity != 0 {
        deferred_comp_field(
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            DeferredPropValue::ExternalEntityRef(dnode.target_entity),
        );
    }

    build_spawn_formula_node_props(
        dnode,
        in_a_local,
        in_b_local,
        in_c_local,
        impulse_in_local,
        target_comp_local,
    )
}

/// Emit minimal delta `SetField` ops for a matched existing `FormulaNode`.
pub(super) fn emit_existing_node_field_deltas(
    enode: &FormulaGraphNode,
    comp_rec: &ComponentRecord,
    dnode: &FormulaGraphNode,
    desired_cid_to_comp: &BTreeMap<ComponentId, CompTarget>,
    phase_b_ops: &mut Vec<DeferredBatchOp>,
) -> Result<(), FormulaDiffError> {
    let (const_f32x4, const_u32) = const_payload_from_value(dnode.const_value)?;
    let entity = NodeTarget::Existing(enode.owner_entity_id);
    let component = CompTarget::Existing(enode.component_id);

    let mut push_literal_if_changed = |field_id: u32, desired_val: PropValue| {
        if !existing_field_matches(comp_rec, field_id, &desired_val) {
            phase_b_ops.push(DeferredBatchOp::SetFormulaField {
                entity,
                component,
                field_id,
                value: DeferredPropValue::Literal(desired_val),
            });
        }
    };

    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_OP,
        PropValue::U32(dnode.op as u32),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_VALUE_TYPE,
        PropValue::U32(dnode.value_type as u32),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
        PropValue::EntityRef(dnode.source_entity),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
        PropValue::U32(dnode.source_field_id),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_TARGET_ENTITY,
        PropValue::EntityRef(dnode.target_entity),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
        PropValue::U32(dnode.target_field_id),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
        PropValue::U32(dnode.field_channel as u32),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_CONST_F32X4,
        PropValue::F32x4(const_f32x4),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_CONST_U32,
        PropValue::U32(const_u32),
    );
    push_literal_if_changed(
        edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT,
        PropValue::U32(u32::from(dnode.impulse_in_slot)),
    );

    let mut push_comp_ref_if_changed = |field_id: u32, raw_cid: ComponentId, is_external: bool| {
        if raw_cid == 0 {
            if !existing_field_matches(comp_rec, field_id, &PropValue::ComponentRef(0)) {
                phase_b_ops.push(DeferredBatchOp::SetFormulaField {
                    entity,
                    component,
                    field_id,
                    value: DeferredPropValue::Literal(PropValue::ComponentRef(0)),
                });
            }
            return;
        }
        if is_external {
            if !existing_field_matches(comp_rec, field_id, &PropValue::ComponentRef(raw_cid)) {
                phase_b_ops.push(DeferredBatchOp::SetFormulaField {
                    entity,
                    component,
                    field_id,
                    value: DeferredPropValue::ExternalCompRef(raw_cid),
                });
            }
            return;
        }
        match desired_cid_to_comp.get(&raw_cid).copied() {
            Some(CompTarget::Existing(target_cid)) => {
                if !existing_field_matches(comp_rec, field_id, &PropValue::ComponentRef(target_cid))
                {
                    phase_b_ops.push(DeferredBatchOp::SetFormulaField {
                        entity,
                        component,
                        field_id,
                        value: DeferredPropValue::CompRef(CompTarget::Existing(target_cid)),
                    });
                }
            }
            Some(CompTarget::SpawnedLocal(local_cid)) => {
                phase_b_ops.push(DeferredBatchOp::SetFormulaField {
                    entity,
                    component,
                    field_id,
                    value: DeferredPropValue::CompRef(CompTarget::SpawnedLocal(local_cid)),
                });
            }
            None => {
                if !existing_field_matches(comp_rec, field_id, &PropValue::ComponentRef(raw_cid)) {
                    phase_b_ops.push(DeferredBatchOp::SetFormulaField {
                        entity,
                        component,
                        field_id,
                        value: DeferredPropValue::ExternalCompRef(raw_cid),
                    });
                }
            }
        }
    };

    push_comp_ref_if_changed(
        edit_field_id::FORMULA_NODE_IN_A,
        dnode.in_a,
        in_a_is_external_component(dnode.op),
    );
    push_comp_ref_if_changed(edit_field_id::FORMULA_NODE_IN_B, dnode.in_b, false);
    push_comp_ref_if_changed(edit_field_id::FORMULA_NODE_IN_C, dnode.in_c, false);
    push_comp_ref_if_changed(
        edit_field_id::FORMULA_NODE_IMPULSE_IN,
        dnode.impulse_in,
        false,
    );
    push_comp_ref_if_changed(
        edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
        dnode.target_component,
        !target_component_is_internal_node(dnode.op),
    );

    Ok(())
}
