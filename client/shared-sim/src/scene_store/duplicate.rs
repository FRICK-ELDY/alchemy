//! Subtree Duplicate / Prefab export & deterministic ID remapper (S11).
//!
//! Guarantees:
//! - [`export_subtree_prefab`] walks a live, non-trashed subtree in deterministic
//!   topological order (parent before children; siblings sorted by [`EntityId`])
//!   and captures node properties + attached components in deterministic order.
//! - [`remap_subtree_prefab`] allocates new [`EntityId`] / [`ComponentId`] values
//!   before rewriting links so forward, backward, and mutual [`PropValue::EntityRef`]
//!   / [`PropValue::ComponentRef`] references within the duplicated subtree all
//!   resolve to the newly allocated IDs while leaving the source subtree untouched.
//! - External references pointing outside the duplicated subtree follow
//!   [`ExternalRefPolicy`] (`Keep` preserves the external ID; `Clear` rewrites to `0`).
//! - [`remap_subtree_with_fixed_map`] reproduces the exact same [`DuplicatePlan`]
//!   from a host-allocated `(old, new)` table (bijection + non-zero validated) for
//!   deterministic client-side mirror replay of `EditCommit`.
//!
//! Non-guarantees:
//! - Physics body cloning, Zenoh wire framing, RBAC, or host `EditCommit` broadcast
//!   (handled by `host-server` and `client`).

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet, VecDeque};

use super::trash::is_trash_entity_id;

use super::op::{CrdtOp, PropValue};
use super::registry::ComponentKind;
use super::store::SceneStore;
use super::{ComponentId, EntityId, OpTimestamp};

/// How [`PropValue::EntityRef`] / [`PropValue::ComponentRef`] pointing outside
/// the duplicated subtree are handled during remapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalRefPolicy {
    /// Preserve external references as-is (default for in-room Duplicate).
    Keep,
    /// Clear external references to `0` (unset/null) for self-contained Prefab export.
    Clear,
}

/// Snapshot of a single node inside a [`SubtreePrefab`].
#[derive(Clone, Debug, PartialEq)]
pub struct PrefabNode {
    pub entity_id: EntityId,
    /// Original parent (`None` = world root).
    pub parent: Option<EntityId>,
    /// Properties sorted by `prop_key`.
    pub props: Vec<(u32, PropValue)>,
}

/// Snapshot of a single attached component inside a [`SubtreePrefab`].
#[derive(Clone, Debug, PartialEq)]
pub struct PrefabComponent {
    pub component_id: ComponentId,
    pub owner: EntityId,
    pub kind: ComponentKind,
    pub enabled: bool,
    /// Properties sorted by `prop_key`.
    pub props: Vec<(u32, PropValue)>,
}

/// Deterministic, self-describing snapshot of a live subtree.
#[derive(Clone, Debug, PartialEq)]
pub struct SubtreePrefab {
    pub root_entity_id: EntityId,
    /// Topological order (root first; parents before children; siblings sorted by `entity_id`).
    pub nodes: Vec<PrefabNode>,
    /// Attached components across `nodes` (node order, then `component_id` ascending).
    pub components: Vec<PrefabComponent>,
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

/// Returns `true` if `entity_id` is absent or sits anywhere under `TRASH_ENTITY_ID`.
fn is_effectively_trashed(store: &SceneStore, mut entity_id: EntityId) -> bool {
    let mut guard = 0usize;
    while guard <= store.len() {
        if !store.contains(entity_id) || store.is_trashed(entity_id) {
            return true;
        }
        match store.parent(entity_id) {
            None => return false,
            Some(p) if is_trash_entity_id(p) => return true,
            Some(p) => {
                entity_id = p;
                guard += 1;
            }
        }
    }
    true
}

/// Export the live subtree rooted at `root` into a deterministic [`SubtreePrefab`].
///
/// Returns `None` if `root == 0`, `root` is missing, or `root` is inside trash.
pub fn export_subtree_prefab(store: &SceneStore, root: EntityId) -> Option<SubtreePrefab> {
    if root == 0 || is_trash_entity_id(root) || is_effectively_trashed(store, root) {
        return None;
    }

    let mut children_by_parent: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    for &eid in store.entity_ids() {
        if !store.is_live(eid) {
            continue;
        }
        if let Some(parent) = store.parent(eid) {
            children_by_parent.entry(parent).or_default().push(eid);
        }
    }
    for children in children_by_parent.values_mut() {
        children.sort_unstable();
    }

    let mut visited: HashSet<EntityId> = HashSet::new();
    let mut queue: VecDeque<EntityId> = VecDeque::new();
    let mut nodes: Vec<PrefabNode> = Vec::new();
    let mut components: Vec<PrefabComponent> = Vec::new();

    visited.insert(root);
    queue.push_back(root);

    while let Some(eid) = queue.pop_front() {
        nodes.push(PrefabNode {
            entity_id: eid,
            parent: store.parent(eid),
            props: store.properties(eid),
        });

        let mut node_comps: Vec<PrefabComponent> = store
            .entity_components(eid)
            .map(|c| PrefabComponent {
                component_id: c.id,
                owner: c.owner,
                kind: c.kind,
                enabled: c.enabled,
                props: c.properties(),
            })
            .collect();
        node_comps.sort_by_key(|c| c.component_id);
        components.extend(node_comps);

        if let Some(children) = children_by_parent.get(&eid) {
            for &child in children {
                if visited.insert(child) {
                    queue.push_back(child);
                }
            }
        }
    }

    Some(SubtreePrefab {
        root_entity_id: root,
        nodes,
        components,
    })
}

/// Rewrite [`PropValue::EntityRef`] and [`PropValue::ComponentRef`] according to
/// the remap tables and [`ExternalRefPolicy`].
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
            let mapped = remap_prop_value(val, &entity_lookup, &component_lookup, policy);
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
            let mapped = remap_prop_value(val, &entity_lookup, &component_lookup, policy);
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

/// Apply all ops in a [`DuplicatePlan`] to `store` via [`SceneStore::apply`].
///
/// Returns `true` if every op applied cleanly.
pub fn apply_duplicate_plan(store: &mut SceneStore, plan: &DuplicatePlan) -> bool {
    plan.ops
        .iter()
        .all(|op| store.apply(op.clone()).is_success())
}

/// Apply all ops in a [`DuplicatePlan`] to `store` via [`SceneStore::apply_sparse`]
/// (host facade path; does not enqueue SimPatches).
///
/// Returns `true` if every op applied cleanly.
pub fn apply_duplicate_plan_sparse(store: &mut SceneStore, plan: &DuplicatePlan) -> bool {
    plan.ops
        .iter()
        .all(|op| store.apply_sparse(op.clone()).is_success())
}

/// Convenience helper: export `root`, deterministically remap with allocators,
/// and apply the resulting ops to `store`.
pub fn duplicate_subtree_in_store<FE, FC>(
    store: &mut SceneStore,
    root: EntityId,
    new_root_parent: Option<Option<EntityId>>,
    alloc_entity: FE,
    alloc_component: FC,
    policy: ExternalRefPolicy,
    ts: OpTimestamp,
) -> Option<DuplicateIdRemap>
where
    FE: FnMut() -> Option<EntityId>,
    FC: FnMut() -> Option<ComponentId>,
{
    let prefab = export_subtree_prefab(store, root)?;
    let plan = remap_subtree_prefab(
        &prefab,
        new_root_parent,
        alloc_entity,
        alloc_component,
        policy,
        ts,
    )?;
    if !apply_duplicate_plan(store, &plan) {
        return None;
    }
    Some(plan.remap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::TRASH_ENTITY_ID;
    use crate::scene_store::ComponentKind;

    const PROP_TARGET_ENTITY: u32 = 9001;
    const PROP_TARGET_COMP: u32 = 9002;
    const PROP_EXT_ENTITY: u32 = 9003;
    const PROP_EXT_COMP: u32 = 9004;
    const PROP_LABEL_F32: u32 = 9005;

    fn ts(lamport: u64) -> OpTimestamp {
        OpTimestamp {
            lamport,
            actor_id: 1,
        }
    }

    /// Build a multi-level subtree with mutual EntityRef / ComponentRef references
    /// plus an external entity + component outside the subtree.
    fn build_sample_store() -> SceneStore {
        let mut store = SceneStore::new();
        let t1 = ts(1);

        // External entity 99 + component 900 (outside duplicated subtree)
        assert!(store
            .apply(CrdtOp::SpawnNode {
                ts: t1,
                node: 99,
                parent: None,
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                ts: t1,
                component_id: 900,
                owner: 99,
                kind: ComponentKind::Material,
            })
            .is_success());

        // Subtree: root 10 -> children 20, 30; child 20 -> grandchild 40
        for (node, parent) in [(10, None), (30, Some(10)), (20, Some(10)), (40, Some(20))] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    ts: t1,
                    node,
                    parent,
                })
                .is_success());
        }

        // Components: 100 on 10, 200 on 20 (disabled), 300 on 30, 400 on 40
        for (cid, owner, kind) in [
            (100, 10, ComponentKind::Material),
            (200, 20, ComponentKind::Light),
            (300, 30, ComponentKind::Material),
            (400, 40, ComponentKind::Light),
        ] {
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    ts: t1,
                    component_id: cid,
                    owner,
                    kind,
                })
                .is_success());
        }
        assert!(store
            .apply(CrdtOp::SetComponentEnabled {
                ts: ts(2),
                component_id: 200,
                enabled: false,
            })
            .is_success());

        // Mutual & cross-level node/component references inside subtree + external refs
        let prop_ops = [
            // Root 10 points to grandchild 40 and component 400 + external 99 / 900
            CrdtOp::SetProperty {
                ts: t1,
                node: 10,
                prop_key: PROP_TARGET_ENTITY,
                value: PropValue::EntityRef(40),
            },
            CrdtOp::SetProperty {
                ts: t1,
                node: 10,
                prop_key: PROP_TARGET_COMP,
                value: PropValue::ComponentRef(400),
            },
            CrdtOp::SetProperty {
                ts: t1,
                node: 10,
                prop_key: PROP_EXT_ENTITY,
                value: PropValue::EntityRef(99),
            },
            CrdtOp::SetProperty {
                ts: t1,
                node: 10,
                prop_key: PROP_EXT_COMP,
                value: PropValue::ComponentRef(900),
            },
            CrdtOp::SetProperty {
                ts: t1,
                node: 10,
                prop_key: PROP_LABEL_F32,
                value: PropValue::F32(42.5),
            },
            // Grandchild 40 points back to root 10 and sibling-branch component 300
            CrdtOp::SetProperty {
                ts: t1,
                node: 40,
                prop_key: PROP_TARGET_ENTITY,
                value: PropValue::EntityRef(10),
            },
            CrdtOp::SetProperty {
                ts: t1,
                node: 40,
                prop_key: PROP_TARGET_COMP,
                value: PropValue::ComponentRef(300),
            },
            // Component 100 points to child 20 and component 200 (mutual with 200 -> 100)
            CrdtOp::SetComponentProperty {
                ts: t1,
                component_id: 100,
                prop_key: PROP_TARGET_ENTITY,
                value: PropValue::EntityRef(20),
            },
            CrdtOp::SetComponentProperty {
                ts: t1,
                component_id: 100,
                prop_key: PROP_TARGET_COMP,
                value: PropValue::ComponentRef(200),
            },
            CrdtOp::SetComponentProperty {
                ts: t1,
                component_id: 200,
                prop_key: PROP_TARGET_COMP,
                value: PropValue::ComponentRef(100),
            },
            CrdtOp::SetComponentProperty {
                ts: t1,
                component_id: 200,
                prop_key: PROP_EXT_COMP,
                value: PropValue::ComponentRef(900),
            },
            // Unset ref (0) stays 0
            CrdtOp::SetComponentProperty {
                ts: t1,
                component_id: 300,
                prop_key: PROP_TARGET_ENTITY,
                value: PropValue::EntityRef(0),
            },
        ];
        for op in prop_ops {
            assert!(store.apply(op).is_success());
        }
        store
    }

    #[test]
    fn duplicate_subtree_remaps_internal_mutual_refs_and_preserves_source() {
        let mut store = build_sample_store();
        let mut next_e = 1000u32;
        let mut next_c = 5000u64;

        let remap = duplicate_subtree_in_store(
            &mut store,
            10,
            None,
            || {
                let id = next_e;
                next_e += 1;
                Some(id)
            },
            || {
                let cid = next_c;
                next_c += 1;
                Some(cid)
            },
            ExternalRefPolicy::Keep,
            ts(10),
        )
        .expect("duplicate succeeds");

        // Deterministic topological order: 10 -> (20, 30) -> 40
        assert_eq!(
            remap.entity_map,
            vec![(10, 1000), (20, 1001), (30, 1002), (40, 1003)]
        );
        assert_eq!(remap.root_entity_id, 1000);
        assert_eq!(
            remap.component_map,
            vec![(100, 5000), (200, 5001), (300, 5002), (400, 5003)]
        );

        // Hierarchy in duplicate is self-contained
        assert_eq!(store.parent(1000), None);
        assert_eq!(store.parent(1001), Some(1000));
        assert_eq!(store.parent(1002), Some(1000));
        assert_eq!(store.parent(1003), Some(1001));

        // Internal refs point to new IDs; external refs kept under Keep policy
        assert_eq!(
            store.property(1000, PROP_TARGET_ENTITY),
            Some(&PropValue::EntityRef(1003))
        );
        assert_eq!(
            store.property(1000, PROP_TARGET_COMP),
            Some(&PropValue::ComponentRef(5003))
        );
        assert_eq!(
            store.property(1000, PROP_EXT_ENTITY),
            Some(&PropValue::EntityRef(99))
        );
        assert_eq!(
            store.property(1000, PROP_EXT_COMP),
            Some(&PropValue::ComponentRef(900))
        );
        assert_eq!(
            store.property(1000, PROP_LABEL_F32),
            Some(&PropValue::F32(42.5))
        );

        // Mutual back-references inside duplicate resolve to duplicate IDs
        assert_eq!(
            store.property(1003, PROP_TARGET_ENTITY),
            Some(&PropValue::EntityRef(1000))
        );
        assert_eq!(
            store.property(1003, PROP_TARGET_COMP),
            Some(&PropValue::ComponentRef(5002))
        );

        // Component ownership, enabled flag, and mutual component refs preserved/remapped
        assert_eq!(store.component(5001).map(|c| c.enabled), Some(false));
        assert_eq!(store.component(5001).map(|c| c.owner), Some(1001));
        assert_eq!(
            store.component_property(5000, PROP_TARGET_ENTITY),
            Some(&PropValue::EntityRef(1001))
        );
        assert_eq!(
            store.component_property(5000, PROP_TARGET_COMP),
            Some(&PropValue::ComponentRef(5001))
        );
        assert_eq!(
            store.component_property(5001, PROP_TARGET_COMP),
            Some(&PropValue::ComponentRef(5000))
        );
        assert_eq!(
            store.component_property(5001, PROP_EXT_COMP),
            Some(&PropValue::ComponentRef(900))
        );
        assert_eq!(
            store.component_property(5002, PROP_TARGET_ENTITY),
            Some(&PropValue::EntityRef(0))
        );

        // Source subtree remains completely untouched
        assert_eq!(store.parent(40), Some(20));
        assert_eq!(
            store.property(10, PROP_TARGET_ENTITY),
            Some(&PropValue::EntityRef(40))
        );
        assert_eq!(
            store.property(40, PROP_TARGET_ENTITY),
            Some(&PropValue::EntityRef(10))
        );
        assert_eq!(
            store.component_property(100, PROP_TARGET_COMP),
            Some(&PropValue::ComponentRef(200))
        );
        assert_eq!(
            store.component_property(200, PROP_TARGET_COMP),
            Some(&PropValue::ComponentRef(100))
        );
    }

    #[test]
    fn external_ref_clear_policy_zeroes_only_external_refs() {
        let mut store = build_sample_store();
        let mut next_e = 2000u32;
        let mut next_c = 6000u64;

        let remap = duplicate_subtree_in_store(
            &mut store,
            10,
            Some(Some(99)),
            || {
                let id = next_e;
                next_e += 1;
                Some(id)
            },
            || {
                let cid = next_c;
                next_c += 1;
                Some(cid)
            },
            ExternalRefPolicy::Clear,
            ts(10),
        )
        .expect("duplicate succeeds");

        assert_eq!(store.parent(remap.root_entity_id), Some(99));
        // Internal refs still remapped
        assert_eq!(
            store.property(2000, PROP_TARGET_ENTITY),
            Some(&PropValue::EntityRef(2003))
        );
        assert_eq!(
            store.component_property(6000, PROP_TARGET_COMP),
            Some(&PropValue::ComponentRef(6001))
        );
        // External refs cleared to 0
        assert_eq!(
            store.property(2000, PROP_EXT_ENTITY),
            Some(&PropValue::EntityRef(0))
        );
        assert_eq!(
            store.property(2000, PROP_EXT_COMP),
            Some(&PropValue::ComponentRef(0))
        );
        assert_eq!(
            store.component_property(6001, PROP_EXT_COMP),
            Some(&PropValue::ComponentRef(0))
        );
    }

    #[test]
    fn fixed_map_replays_identically_and_rejects_invalid_tables() {
        let store = build_sample_store();
        let prefab = export_subtree_prefab(&store, 10).expect("export");
        let mut next_e = 3000u32;
        let mut next_c = 7000u64;
        let plan_a = remap_subtree_prefab(
            &prefab,
            None,
            || {
                let id = next_e;
                next_e += 1;
                Some(id)
            },
            || {
                let cid = next_c;
                next_c += 1;
                Some(cid)
            },
            ExternalRefPolicy::Keep,
            ts(15),
        )
        .expect("plan_a");

        // Reversed input order in fixed map must produce the exact same canonical plan
        let mut rev_e = plan_a.remap.entity_map.clone();
        rev_e.reverse();
        let mut rev_c = plan_a.remap.component_map.clone();
        rev_c.reverse();
        let plan_b = remap_subtree_with_fixed_map(
            &prefab,
            None,
            &rev_e,
            &rev_c,
            ExternalRefPolicy::Keep,
            ts(15),
        )
        .expect("plan_b");
        assert_eq!(plan_a, plan_b);

        // Duplicate target ID rejected
        let mut dup_e = plan_a.remap.entity_map.clone();
        dup_e[1].1 = dup_e[0].1;
        assert!(remap_subtree_with_fixed_map(
            &prefab,
            None,
            &dup_e,
            &plan_a.remap.component_map,
            ExternalRefPolicy::Keep,
            ts(15),
        )
        .is_none());

        // TRASH target ID rejected
        let mut trash_e = plan_a.remap.entity_map.clone();
        trash_e[0].1 = TRASH_ENTITY_ID;
        assert!(remap_subtree_with_fixed_map(
            &prefab,
            None,
            &trash_e,
            &plan_a.remap.component_map,
            ExternalRefPolicy::Keep,
            ts(15),
        )
        .is_none());
    }

    #[test]
    fn export_rejects_missing_and_trashed_subtrees() {
        let mut store = build_sample_store();
        assert!(export_subtree_prefab(&store, 0).is_none());
        assert!(export_subtree_prefab(&store, 7777).is_none());
        assert!(export_subtree_prefab(&store, TRASH_ENTITY_ID).is_none());

        // Move root 10 to trash -> both 10 and descendant 40 must be rejected
        assert!(store
            .apply(CrdtOp::MoveNode {
                ts: ts(5),
                node: 10,
                new_parent: Some(TRASH_ENTITY_ID),
            })
            .is_success());
        assert!(export_subtree_prefab(&store, 10).is_none());
        assert!(export_subtree_prefab(&store, 40).is_none());
    }
}
