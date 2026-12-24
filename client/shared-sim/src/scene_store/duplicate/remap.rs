//! Deterministic ID remapping and [`DuplicatePlan`] construction (S11).

use std::collections::{HashMap, HashSet};

use super::super::op::{CrdtOp, PropValue};
use super::super::trash::is_trash_entity_id;
use super::super::{ComponentId, EntityId, OpTimestamp};
use super::export::{PrefabComponent, PrefabNode, SubtreePrefab};

/// How [`PropValue::EntityRef`] / [`PropValue::ComponentRef`] pointing outside
/// the duplicated subtree are handled during remapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalRefPolicy {
    /// Preserve external references as-is (default for in-room Duplicate).
    Keep,
    /// Clear external references to `0` (unset/null) for self-contained Prefab export.
    Clear,
}

/// Deterministic old → new ID mapping produced by remapping a [`SubtreePrefab`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateIdRemap {
    pub root_entity_id: EntityId,
    /// Ordered `(old_entity_id, new_entity_id)` matching `SubtreePrefab::nodes`.
    pub entity_map: Vec<(EntityId, EntityId)>,
    /// Ordered `(old_component_id, new_component_id)` matching `SubtreePrefab::components`.
    pub component_map: Vec<(ComponentId, ComponentId)>,
}

/// Remapped subtree plus the ordered [`CrdtOp`] list needed to materialize it.
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicatePlan {
    pub remap: DuplicateIdRemap,
    pub nodes: Vec<PrefabNode>,
    pub components: Vec<PrefabComponent>,
    pub ops: Vec<CrdtOp>,
}

/// Rewrite [`PropValue::EntityRef`] and [`PropValue::ComponentRef`] according to
/// the remap tables and [`ExternalRefPolicy`].
///
/// For field-key-aware remapping (e.g. `MESH_RENDERER_MATERIALS` `ComponentRef` byte arrays),
/// use [`remap_prop_value_for_field`].
pub fn remap_prop_value(
    value: &PropValue,
    entity_lookup: &HashMap<EntityId, EntityId>,
    component_lookup: &HashMap<ComponentId, ComponentId>,
    policy: ExternalRefPolicy,
) -> PropValue {
    match value {
        PropValue::EntityRef(0) => PropValue::EntityRef(0),
        PropValue::EntityRef(id) => {
            if let Some(&new_id) = entity_lookup.get(id) {
                PropValue::EntityRef(new_id)
            } else {
                match policy {
                    ExternalRefPolicy::Keep => PropValue::EntityRef(*id),
                    ExternalRefPolicy::Clear => PropValue::EntityRef(0),
                }
            }
        }
        PropValue::ComponentRef(0) => PropValue::ComponentRef(0),
        PropValue::ComponentRef(cid) => {
            if let Some(&new_cid) = component_lookup.get(cid) {
                PropValue::ComponentRef(new_cid)
            } else {
                match policy {
                    ExternalRefPolicy::Keep => PropValue::ComponentRef(*cid),
                    ExternalRefPolicy::Clear => PropValue::ComponentRef(0),
                }
            }
        }
        other => other.clone(),
    }
}

/// Field-aware variant of [`remap_prop_value`] that also remaps each `u64` LE `ComponentRef`
/// element in `edit_field_id::MESH_RENDERER_MATERIALS` (700) according to `component_lookup`
/// and [`ExternalRefPolicy`] (s-1103).
pub fn remap_prop_value_for_field(
    prop_key: u32,
    value: &PropValue,
    entity_lookup: &HashMap<EntityId, EntityId>,
    component_lookup: &HashMap<ComponentId, ComponentId>,
    policy: ExternalRefPolicy,
) -> PropValue {
    if prop_key == alchemy_protocol::edit_field_id::MESH_RENDERER_MATERIALS {
        if let PropValue::Bytes(raw) = value {
            let Some(refs) = alchemy_protocol::decode_component_ref_list(raw) else {
                // Fail-closed: malformed or over-limit byte payload is normalized to an empty slot list.
                return PropValue::Bytes(Vec::new());
            };
            let remapped: Vec<u64> = refs
                .into_iter()
                .map(|cid| {
                    if cid == 0 {
                        0
                    } else if let Some(&new_cid) = component_lookup.get(&cid) {
                        new_cid
                    } else {
                        match policy {
                            ExternalRefPolicy::Keep => cid,
                            ExternalRefPolicy::Clear => 0,
                        }
                    }
                })
                .collect();
            return PropValue::Bytes(
                alchemy_protocol::encode_component_ref_list(&remapped).unwrap_or_default(),
            );
        }
    }
    remap_prop_value(value, entity_lookup, component_lookup, policy)
}

struct RemapTables {
    entity_map: Vec<(EntityId, EntityId)>,
    component_map: Vec<(ComponentId, ComponentId)>,
    entity_lookup: HashMap<EntityId, EntityId>,
    component_lookup: HashMap<ComponentId, ComponentId>,
}

fn build_plan_from_maps(
    prefab: &SubtreePrefab,
    new_root_parent: Option<Option<EntityId>>,
    tables: RemapTables,
    policy: ExternalRefPolicy,
    ts: OpTimestamp,
) -> Option<DuplicatePlan> {
    let RemapTables {
        entity_map,
        component_map,
        entity_lookup,
        component_lookup,
    } = tables;
    let new_root_entity_id = *entity_lookup.get(&prefab.root_entity_id)?;
    let mut remapped_nodes = Vec::with_capacity(prefab.nodes.len());
    let mut remapped_components = Vec::with_capacity(prefab.components.len());
    let mut ops = Vec::with_capacity(
        prefab.nodes.len()
            + prefab.nodes.iter().map(|n| n.props.len()).sum::<usize>()
            + prefab.components.len() * 2
            + prefab
                .components
                .iter()
                .map(|c| c.props.len())
                .sum::<usize>(),
    );

    for node in &prefab.nodes {
        let new_id = *entity_lookup.get(&node.entity_id)?;
        let new_parent = if node.entity_id == prefab.root_entity_id {
            match new_root_parent {
                Some(override_parent) => override_parent,
                None => node.parent,
            }
        } else {
            node.parent
                .map(|p| entity_lookup.get(&p).copied().unwrap_or(p))
        };

        ops.push(CrdtOp::SpawnNode {
            ts,
            node: new_id,
            parent: new_parent,
        });

        let mut props = Vec::with_capacity(node.props.len());
        for (prop_key, val) in &node.props {
            let mapped = remap_prop_value_for_field(
                *prop_key,
                val,
                &entity_lookup,
                &component_lookup,
                policy,
            );
            ops.push(CrdtOp::SetProperty {
                ts,
                node: new_id,
                prop_key: *prop_key,
                value: mapped.clone(),
            });
            props.push((*prop_key, mapped));
        }

        remapped_nodes.push(PrefabNode {
            entity_id: new_id,
            parent: new_parent,
            props,
        });
    }

    for comp in &prefab.components {
        let new_cid = *component_lookup.get(&comp.component_id)?;
        let new_owner = *entity_lookup.get(&comp.owner)?;

        ops.push(CrdtOp::AttachComponent {
            ts,
            component_id: new_cid,
            owner: new_owner,
            kind: comp.kind,
        });
        if !comp.enabled {
            let disable_ts = OpTimestamp::new(ts.lamport.checked_add(1)?, ts.actor_id);
            ops.push(CrdtOp::SetComponentEnabled {
                ts: disable_ts,
                component_id: new_cid,
                enabled: false,
            });
        }

        let mut props = Vec::with_capacity(comp.props.len());
        for (prop_key, val) in &comp.props {
            let mapped = remap_prop_value_for_field(
                *prop_key,
                val,
                &entity_lookup,
                &component_lookup,
                policy,
            );
            ops.push(CrdtOp::SetComponentProperty {
                ts,
                component_id: new_cid,
                prop_key: *prop_key,
                value: mapped.clone(),
            });
            props.push((*prop_key, mapped));
        }

        remapped_components.push(PrefabComponent {
            component_id: new_cid,
            owner: new_owner,
            kind: comp.kind,
            enabled: comp.enabled,
            props,
        });
    }

    Some(DuplicatePlan {
        remap: DuplicateIdRemap {
            root_entity_id: new_root_entity_id,
            entity_map,
            component_map,
        },
        nodes: remapped_nodes,
        components: remapped_components,
        ops,
    })
}

/// Remap a [`SubtreePrefab`] by allocating fresh IDs with `alloc_entity` and
/// `alloc_component` in deterministic prefab order.
///
/// - `new_root_parent = None`: keep the source root's parent.
/// - `new_root_parent = Some(p)`: parent the duplicated root under `p` (`None` = world root).
///
/// Returns `None` if an allocator yields `0`, `TRASH_ENTITY_ID`, or a duplicate ID.
pub fn remap_subtree_prefab<FE, FC>(
    prefab: &SubtreePrefab,
    new_root_parent: Option<Option<EntityId>>,
    mut alloc_entity: FE,
    mut alloc_component: FC,
    policy: ExternalRefPolicy,
    ts: OpTimestamp,
) -> Option<DuplicatePlan>
where
    FE: FnMut() -> Option<EntityId>,
    FC: FnMut() -> Option<ComponentId>,
{
    if prefab.nodes.is_empty() {
        return None;
    }

    let mut entity_map = Vec::with_capacity(prefab.nodes.len());
    let mut entity_lookup = HashMap::with_capacity(prefab.nodes.len());
    let mut used_new_entities = HashSet::with_capacity(prefab.nodes.len());
    for node in &prefab.nodes {
        let new_id = alloc_entity()?;
        if new_id == 0 || is_trash_entity_id(new_id) || !used_new_entities.insert(new_id) {
            return None;
        }
        entity_map.push((node.entity_id, new_id));
        entity_lookup.insert(node.entity_id, new_id);
    }

    let mut component_map = Vec::with_capacity(prefab.components.len());
    let mut component_lookup = HashMap::with_capacity(prefab.components.len());
    let mut used_new_components = HashSet::with_capacity(prefab.components.len());
    for comp in &prefab.components {
        let new_cid = alloc_component()?;
        if new_cid == 0 || !used_new_components.insert(new_cid) {
            return None;
        }
        component_map.push((comp.component_id, new_cid));
        component_lookup.insert(comp.component_id, new_cid);
    }

    build_plan_from_maps(
        prefab,
        new_root_parent,
        RemapTables {
            entity_map,
            component_map,
            entity_lookup,
            component_lookup,
        },
        policy,
        ts,
    )
}

/// Remap a [`SubtreePrefab`] using host-allocated fixed `(old, new)` tables.
///
/// Validates exact 1:1 coverage and non-zero, non-trash, unique target IDs
/// (fail-closed for untrusted wire replay).
pub fn remap_subtree_with_fixed_map(
    prefab: &SubtreePrefab,
    new_root_parent: Option<Option<EntityId>>,
    fixed_entity_map: &[(EntityId, EntityId)],
    fixed_component_map: &[(ComponentId, ComponentId)],
    policy: ExternalRefPolicy,
    ts: OpTimestamp,
) -> Option<DuplicatePlan> {
    if prefab.nodes.is_empty()
        || fixed_entity_map.len() != prefab.nodes.len()
        || fixed_component_map.len() != prefab.components.len()
    {
        return None;
    }

    let mut entity_lookup = HashMap::with_capacity(fixed_entity_map.len());
    let mut used_new_entities = HashSet::with_capacity(fixed_entity_map.len());
    for &(old_id, new_id) in fixed_entity_map {
        if old_id == 0
            || new_id == 0
            || is_trash_entity_id(new_id)
            || !used_new_entities.insert(new_id)
            || entity_lookup.insert(old_id, new_id).is_some()
        {
            return None;
        }
    }

    let mut component_lookup = HashMap::with_capacity(fixed_component_map.len());
    let mut used_new_components = HashSet::with_capacity(fixed_component_map.len());
    for &(old_cid, new_cid) in fixed_component_map {
        if old_cid == 0
            || new_cid == 0
            || !used_new_components.insert(new_cid)
            || component_lookup.insert(old_cid, new_cid).is_some()
        {
            return None;
        }
    }

    let mut ordered_entity_map = Vec::with_capacity(prefab.nodes.len());
    for node in &prefab.nodes {
        let new_id = *entity_lookup.get(&node.entity_id)?;
        ordered_entity_map.push((node.entity_id, new_id));
    }

    let mut ordered_component_map = Vec::with_capacity(prefab.components.len());
    for comp in &prefab.components {
        let new_cid = *component_lookup.get(&comp.component_id)?;
        ordered_component_map.push((comp.component_id, new_cid));
    }

    build_plan_from_maps(
        prefab,
        new_root_parent,
        RemapTables {
            entity_map: ordered_entity_map,
            component_map: ordered_component_map,
            entity_lookup,
            component_lookup,
        },
        policy,
        ts,
    )
}
