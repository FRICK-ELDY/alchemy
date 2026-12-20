//! Deterministic live subtree snapshot export ([`SubtreePrefab`]).

use std::collections::{HashSet, VecDeque};

use super::super::op::PropValue;
use super::super::registry::ComponentKind;
use super::super::store::SceneStore;
use super::super::trash::is_trash_entity_id;
use super::super::{ComponentId, EntityId};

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

        // S16: O(subtree size) via incrementally maintained `SceneStore::children_of` (already sorted).
        for &child in store.children_of(Some(eid)) {
            if store.is_live(child) && visited.insert(child) {
                queue.push_back(child);
            }
        }
    }

    Some(SubtreePrefab {
        root_entity_id: root,
        nodes,
        components,
    })
}
