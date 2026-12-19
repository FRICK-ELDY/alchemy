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

/// World-space TRS pose paired with a [`PrefabNode`] for Drive Prefab persistence & Take Out (S13).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrefabNodeTrs {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
}

impl Default for PrefabNodeTrs {
    fn default() -> Self {
        Self {
            translation: [0.0, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
        }
    }
}

impl PrefabNodeTrs {
    /// True when all components are finite, scale is within `(0, 1000]`, and rotation is non-zero.
    #[inline]
    pub fn is_valid(&self) -> bool {
        let q_len_sq = self.rotation[0] * self.rotation[0]
            + self.rotation[1] * self.rotation[1]
            + self.rotation[2] * self.rotation[2]
            + self.rotation[3] * self.rotation[3];
        self.translation.iter().all(|v| v.is_finite())
            && self.rotation.iter().all(|v| v.is_finite())
            && self
                .scale
                .iter()
                .all(|v| v.is_finite() && *v > 0.0 && *v <= 1000.0)
            && q_len_sq.is_finite()
            && q_len_sq >= 1e-12
    }

    /// Normalize quaternion to unit length (returns `None` if invalid).
    pub fn normalized(&self) -> Option<Self> {
        if !self.is_valid() {
            return None;
        }
        let inv = (self.rotation[0] * self.rotation[0]
            + self.rotation[1] * self.rotation[1]
            + self.rotation[2] * self.rotation[2]
            + self.rotation[3] * self.rotation[3])
            .sqrt()
            .recip();
        Some(Self {
            translation: self.translation,
            rotation: [
                self.rotation[0] * inv,
                self.rotation[1] * inv,
                self.rotation[2] * inv,
                self.rotation[3] * inv,
            ],
            scale: self.scale,
        })
    }
}

/// Self-contained subtree Prefab document combining sparse [`SubtreePrefab`] with relative TRS poses (S13 / S19).
#[derive(Clone, Debug, PartialEq)]
pub struct SubtreePrefabDocument {
    pub prefab: SubtreePrefab,
    /// Relative poses aligned 1:1 with `prefab.nodes` (root translation normalized to `[0, 0, 0]`).
    pub poses: Vec<(EntityId, PrefabNodeTrs)>,
    /// Additive 128-bit persistent identities aligned 1:1 with `prefab.nodes` (Phase 1b
    /// non-guarantee: not yet carried on wire/v2 JSON and re-derived from `entity_id` embed on decode · S19).
    pub stable_uuids: Vec<(EntityId, [u8; 16])>,
}

/// Export a live subtree + relative poses (root translated to origin) for Drive Prefab save (S13).
pub fn export_subtree_prefab_document(
    store: &SceneStore,
    root: EntityId,
    mut pose_of: impl FnMut(EntityId) -> Option<PrefabNodeTrs>,
) -> Option<SubtreePrefabDocument> {
    let prefab = export_subtree_prefab(store, root)?;
    let root_origin = pose_of(root)
        .and_then(|t| t.normalized())
        .map(|t| t.translation)
        .unwrap_or([0.0, 0.0, 0.0]);
    let mut poses = Vec::with_capacity(prefab.nodes.len());
    let mut stable_uuids = Vec::with_capacity(prefab.nodes.len());
    for node in &prefab.nodes {
        let raw = pose_of(node.entity_id)
            .and_then(|t| t.normalized())
            .unwrap_or_default();
        let rel = PrefabNodeTrs {
            translation: [
                raw.translation[0] - root_origin[0],
                raw.translation[1] - root_origin[1],
                raw.translation[2] - root_origin[2],
            ],
            rotation: raw.rotation,
            scale: raw.scale,
        };
        if !rel.is_valid() {
            return None;
        }
        poses.push((node.entity_id, rel));
        stable_uuids.push((
            node.entity_id,
            crate::ids::stable_uuid_to_bytes(crate::ids::stable_from_entity_id(node.entity_id)),
        ));
    }
    Some(SubtreePrefabDocument {
        prefab,
        poses,
        stable_uuids,
    })
}

/// Convert a `(prop_key, PropValue)` into wire [`alchemy_protocol::PrefabSpawnProp`] (S13).
pub fn prop_value_to_spawn_proto(
    prop_key: u32,
    val: &PropValue,
) -> alchemy_protocol::PrefabSpawnProp {
    use alchemy_protocol::prefab_spawn_prop::Value as ProtoVal;
    let value = match val {
        PropValue::Bool(b) => Some(ProtoVal::BoolVal(*b)),
        PropValue::U32(u) => Some(ProtoVal::U32Val(*u)),
        PropValue::F32(f) => Some(ProtoVal::F32Val(*f)),
        PropValue::F32x3(arr) => {
            let mut b = Vec::with_capacity(12);
            for v in arr {
                b.extend_from_slice(&v.to_le_bytes());
            }
            Some(ProtoVal::F32x3Val(b))
        }
        PropValue::F32x4(arr) => {
            let mut b = Vec::with_capacity(16);
            for v in arr {
                b.extend_from_slice(&v.to_le_bytes());
            }
            Some(ProtoVal::F32x4Val(b))
        }
        PropValue::Bytes(bytes) => Some(ProtoVal::BytesVal(bytes.clone())),
        PropValue::Blake3(h) => Some(ProtoVal::Blake3Val(h.to_vec())),
        PropValue::EntityRef(id) => Some(ProtoVal::EntityRefVal(*id)),
        PropValue::ComponentRef(id) => Some(ProtoVal::ComponentRefVal(*id)),
    };
    alchemy_protocol::PrefabSpawnProp { prop_key, value }
}

/// Decode a wire [`alchemy_protocol::PrefabSpawnProp`] with finite-float / length validation (S13).
pub fn prop_value_from_spawn_proto(
    prop: &alchemy_protocol::PrefabSpawnProp,
) -> Option<(u32, PropValue)> {
    use alchemy_protocol::prefab_spawn_prop::Value as ProtoVal;
    let val = match prop.value.as_ref()? {
        ProtoVal::BoolVal(b) => PropValue::Bool(*b),
        ProtoVal::U32Val(u) => PropValue::U32(*u),
        ProtoVal::F32Val(f) => {
            if !f.is_finite() {
                return None;
            }
            PropValue::F32(*f)
        }
        ProtoVal::F32x3Val(b) => {
            if b.len() != 12 {
                return None;
            }
            let mut arr = [0.0f32; 3];
            for (i, dst) in arr.iter_mut().enumerate() {
                let v = f32::from_le_bytes(b[i * 4..(i + 1) * 4].try_into().ok()?);
                if !v.is_finite() {
                    return None;
                }
                *dst = v;
            }
            PropValue::F32x3(arr)
        }
        ProtoVal::F32x4Val(b) => {
            if b.len() != 16 {
                return None;
            }
            let mut arr = [0.0f32; 4];
            for (i, dst) in arr.iter_mut().enumerate() {
                let v = f32::from_le_bytes(b[i * 4..(i + 1) * 4].try_into().ok()?);
                if !v.is_finite() {
                    return None;
                }
                *dst = v;
            }
            PropValue::F32x4(arr)
        }
        ProtoVal::BytesVal(b) => {
            if b.len() > alchemy_protocol::decode_limits::MAX_SCENE_SNAPSHOT_PROP_BYTES {
                return None;
            }
            PropValue::Bytes(b.clone())
        }
        ProtoVal::Blake3Val(b) => {
            let arr: [u8; 32] = b.as_slice().try_into().ok()?;
            PropValue::Blake3(arr)
        }
        ProtoVal::EntityRefVal(id) => PropValue::EntityRef(*id),
        ProtoVal::ComponentRefVal(id) => PropValue::ComponentRef(*id),
    };
    Some((prop.prop_key, val))
}

impl SubtreePrefabDocument {
    /// Collect `(local_entity_id, blake3_hex, trs)` for every node carrying a mesh BLAKE3 (S13).
    pub fn mesh_children(&self) -> Vec<(EntityId, String, PrefabNodeTrs)> {
        let pose_map: HashMap<EntityId, PrefabNodeTrs> = self.poses.iter().copied().collect();
        let mut out = Vec::new();
        for node in &self.prefab.nodes {
            if let Some((_, PropValue::Bytes(b))) = node
                .props
                .iter()
                .find(|(k, _)| *k == alchemy_protocol::edit_field_id::BLAKE3)
            {
                if let Ok(hex) = std::str::from_utf8(b) {
                    if hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                        let trs = pose_map.get(&node.entity_id).copied().unwrap_or_default();
                        out.push((node.entity_id, hex.to_ascii_lowercase(), trs));
                    }
                }
            }
        }
        out
    }

    /// Encode this document into a wire [`alchemy_protocol::EditSpawnPrefab`] proposal payload (S13).
    pub fn to_edit_spawn_prefab(
        &self,
        parent_entity_id: u32,
        offset: [f64; 3],
        spawn_ticket: String,
    ) -> alchemy_protocol::EditSpawnPrefab {
        let pose_map: HashMap<EntityId, PrefabNodeTrs> = self.poses.iter().copied().collect();
        let node_set: HashSet<EntityId> = self.prefab.nodes.iter().map(|n| n.entity_id).collect();
        let nodes = self
            .prefab
            .nodes
            .iter()
            .map(|n| {
                let trs = pose_map.get(&n.entity_id).copied().unwrap_or_default();
                let parent_local_id = if n.entity_id == self.prefab.root_entity_id {
                    0
                } else {
                    n.parent.filter(|p| node_set.contains(p)).unwrap_or(0)
                };
                let blake3 = n
                    .props
                    .iter()
                    .find_map(|(k, v)| {
                        if *k == alchemy_protocol::edit_field_id::BLAKE3 {
                            if let PropValue::Bytes(b) = v {
                                return std::str::from_utf8(b).ok().map(str::to_ascii_lowercase);
                            }
                        }
                        None
                    })
                    .unwrap_or_default();
                let props = n
                    .props
                    .iter()
                    .map(|(k, v)| prop_value_to_spawn_proto(*k, v))
                    .collect();
                alchemy_protocol::PrefabSpawnNode {
                    local_entity_id: n.entity_id,
                    parent_local_id,
                    x: trs.translation[0],
                    y: trs.translation[1],
                    z: trs.translation[2],
                    qx: trs.rotation[0],
                    qy: trs.rotation[1],
                    qz: trs.rotation[2],
                    qw: trs.rotation[3],
                    sx: trs.scale[0],
                    sy: trs.scale[1],
                    sz: trs.scale[2],
                    blake3,
                    props,
                }
            })
            .collect();
        let components = self
            .prefab
            .components
            .iter()
            .map(|c| alchemy_protocol::PrefabSpawnComponent {
                local_component_id: c.component_id,
                owner_local_id: c.owner,
                component_kind: u32::from(c.kind.as_u16()),
                enabled: c.enabled,
                props: c
                    .props
                    .iter()
                    .map(|(k, v)| prop_value_to_spawn_proto(*k, v))
                    .collect(),
            })
            .collect();
        alchemy_protocol::EditSpawnPrefab {
            parent_entity_id,
            offset_x: offset[0],
            offset_y: offset[1],
            offset_z: offset[2],
            root_local_entity_id: self.prefab.root_entity_id,
            nodes,
            components,
            spawn_ticket,
            new_root_entity_id: 0,
            entity_remap: Vec::new(),
            component_remap: Vec::new(),
        }
    }
}

/// Validate and decode a wire [`alchemy_protocol::EditSpawnPrefab`] into a [`SubtreePrefabDocument`] (S13).
///
/// Enforces DoS ceilings, unique non-zero local IDs, acyclic single-root topology,
/// finite normalized TRS, and consistent `blake3` declarations (fail-closed).
pub fn subtree_prefab_from_edit_spawn_prefab(
    msg: &alchemy_protocol::EditSpawnPrefab,
) -> Option<SubtreePrefabDocument> {
    if msg.nodes.is_empty()
        || msg.nodes.len() > alchemy_protocol::MAX_PREFAB_SPAWN_NODES
        || msg.components.len() > alchemy_protocol::MAX_PREFAB_SPAWN_COMPONENTS
        || msg.root_local_entity_id == 0
        || is_trash_entity_id(msg.root_local_entity_id)
    {
        return None;
    }

    let mut seen_nodes: HashSet<EntityId> = HashSet::with_capacity(msg.nodes.len());
    let mut parent_by_id: HashMap<EntityId, Option<EntityId>> =
        HashMap::with_capacity(msg.nodes.len());
    let mut raw_nodes: Vec<(PrefabNode, PrefabNodeTrs)> = Vec::with_capacity(msg.nodes.len());

    for n in &msg.nodes {
        if n.local_entity_id == 0
            || is_trash_entity_id(n.local_entity_id)
            || !seen_nodes.insert(n.local_entity_id)
        {
            return None;
        }
        if n.props.len() > alchemy_protocol::MAX_PREFAB_SPAWN_PROPS_PER_ITEM {
            return None;
        }
        let trs = PrefabNodeTrs {
            translation: [n.x, n.y, n.z],
            rotation: [n.qx, n.qy, n.qz, n.qw],
            scale: [n.sx, n.sy, n.sz],
        }
        .normalized()?;

        let mut props: Vec<(u32, PropValue)> = Vec::with_capacity(n.props.len());
        let mut prop_keys: HashSet<u32> = HashSet::with_capacity(n.props.len());
        let mut prop_blake3: Option<String> = None;
        for p in &n.props {
            let (k, v) = prop_value_from_spawn_proto(p)?;
            if !prop_keys.insert(k) {
                return None;
            }
            if let Some(spec) = super::registry::NODE_FIELD_SPECS
                .iter()
                .find(|f| f.field_id == k)
            {
                if !(spec.validate)(&v) || !super::legacy_compat::validate_legacy_node_prop(k, &v) {
                    return None;
                }
            } else if !matches!(v, PropValue::EntityRef(_) | PropValue::ComponentRef(_)) {
                return None;
            }
            if k == alchemy_protocol::edit_field_id::BLAKE3 {
                let PropValue::Bytes(ref b) = v else {
                    return None;
                };
                let s = std::str::from_utf8(b).ok()?;
                if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return None;
                }
                prop_blake3 = Some(s.to_ascii_lowercase());
            }
            props.push((k, v));
        }
        if !n.blake3.is_empty() {
            if n.blake3.len() != 64 || !n.blake3.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let norm = n.blake3.to_ascii_lowercase();
            if let Some(ref pb) = prop_blake3 {
                if pb != &norm {
                    return None;
                }
            } else {
                props.push((
                    alchemy_protocol::edit_field_id::BLAKE3,
                    PropValue::Bytes(norm.into_bytes()),
                ));
            }
        } else if prop_blake3.is_some() {
            // Do not allow smuggling a BLAKE3 prop without declaring `node.blake3` (SpawnTicket gate).
            return None;
        }
        props.sort_by_key(|(k, _)| *k);

        let parent = (n.parent_local_id != 0).then_some(n.parent_local_id);
        if n.local_entity_id == msg.root_local_entity_id && parent.is_some() {
            return None;
        }
        if n.local_entity_id != msg.root_local_entity_id && parent.is_none() {
            return None;
        }
        parent_by_id.insert(n.local_entity_id, parent);
        raw_nodes.push((
            PrefabNode {
                entity_id: n.local_entity_id,
                parent,
                props,
            },
            trs,
        ));
    }

    if !seen_nodes.contains(&msg.root_local_entity_id) {
        return None;
    }
    // Validate every non-root parent exists in `seen_nodes` and reaches `root_local_entity_id` (acyclic).
    for &id in &seen_nodes {
        let mut cur = id;
        let mut steps = 0usize;
        while let Some(Some(p)) = parent_by_id.get(&cur) {
            if !seen_nodes.contains(p) || *p == cur {
                return None;
            }
            cur = *p;
            steps += 1;
            if steps > seen_nodes.len() {
                return None;
            }
        }
        if cur != msg.root_local_entity_id {
            return None;
        }
    }

    // Order nodes topologically (BFS from root, siblings sorted by local_entity_id).
    let mut by_id: HashMap<EntityId, (PrefabNode, PrefabNodeTrs)> = raw_nodes
        .into_iter()
        .map(|(n, t)| (n.entity_id, (n, t)))
        .collect();
    let mut children_map: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    for (&id, &parent) in &parent_by_id {
        if let Some(p) = parent {
            children_map.entry(p).or_default().push(id);
        }
    }
    for kids in children_map.values_mut() {
        kids.sort_unstable();
    }

    let mut nodes = Vec::with_capacity(by_id.len());
    let mut poses = Vec::with_capacity(by_id.len());
    let mut queue = VecDeque::new();
    queue.push_back(msg.root_local_entity_id);
    while let Some(eid) = queue.pop_front() {
        let (node, trs) = by_id.remove(&eid)?;
        nodes.push(node);
        poses.push((eid, trs));
        if let Some(kids) = children_map.get(&eid) {
            for &kid in kids {
                queue.push_back(kid);
            }
        }
    }
    if nodes.len() != seen_nodes.len() {
        return None;
    }

    let mut seen_comps: HashSet<ComponentId> = HashSet::with_capacity(msg.components.len());
    let mut components = Vec::with_capacity(msg.components.len());
    for c in &msg.components {
        if c.local_component_id == 0
            || !seen_comps.insert(c.local_component_id)
            || !seen_nodes.contains(&c.owner_local_id)
            || c.props.len() > alchemy_protocol::MAX_PREFAB_SPAWN_PROPS_PER_ITEM
        {
            return None;
        }
        let kind_u16 = u16::try_from(c.component_kind).ok()?;
        let kind = ComponentKind::from_u16(kind_u16)?;
        let comp_spec = super::registry::ALL_COMPONENT_SPECS
            .iter()
            .copied()
            .find(|s| s.kind == kind)?;
        let mut props = Vec::with_capacity(c.props.len());
        let mut prop_keys = HashSet::with_capacity(c.props.len());
        for p in &c.props {
            let (k, mut v) = prop_value_from_spawn_proto(p)?;
            if !prop_keys.insert(k) {
                return None;
            }
            if let Some(spec) = comp_spec.field(k) {
                if !(spec.validate)(&v) {
                    return None;
                }
                // s-814: canonicalize AssetUri props (lowercase authority + 64-hex) so SpawnPrefab
                // matches SetField normalization identically.
                if matches!(spec.kind, super::components::FieldValueKind::AssetUri) {
                    if let PropValue::Bytes(raw) = &v {
                        let canonical = alchemy_protocol::decode_asset_uri(raw)?;
                        v = PropValue::Bytes(canonical.into_bytes());
                    } else {
                        return None;
                    }
                }
            } else if !matches!(v, PropValue::EntityRef(_) | PropValue::ComponentRef(_)) {
                return None;
            }
            props.push((k, v));
        }
        props.sort_by_key(|(k, _)| *k);
        components.push(PrefabComponent {
            component_id: c.local_component_id,
            owner: c.owner_local_id,
            kind,
            enabled: c.enabled,
            props,
        });
    }
    // Sort components deterministically by (node topological order, local_component_id).
    let node_rank: HashMap<EntityId, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.entity_id, i))
        .collect();
    components.sort_by_key(|c| (node_rank[&c.owner], c.component_id));

    let stable_uuids = nodes
        .iter()
        .map(|n| {
            (
                n.entity_id,
                crate::ids::stable_uuid_to_bytes(crate::ids::stable_from_entity_id(n.entity_id)),
            )
        })
        .collect();

    Some(SubtreePrefabDocument {
        prefab: SubtreePrefab {
            root_entity_id: msg.root_local_entity_id,
            nodes,
            components,
        },
        poses,
        stable_uuids,
    })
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
