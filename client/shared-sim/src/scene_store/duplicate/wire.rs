//! Wire [`alchemy_protocol::EditSpawnPrefab`] property codec and fail-closed decoder (S13).

use std::collections::{HashMap, HashSet, VecDeque};

use super::super::op::PropValue;
use super::super::registry::ComponentKind;
use super::super::trash::is_trash_entity_id;
use super::super::{ComponentId, EntityId};
use super::document::{PrefabNodeTrs, SubtreePrefabDocument};
use super::export::{PrefabComponent, PrefabNode, SubtreePrefab};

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
            if let Some(spec) = super::super::registry::NODE_FIELD_SPECS
                .iter()
                .find(|f| f.field_id == k)
            {
                if !(spec.validate)(&v)
                    || !super::super::legacy_compat::validate_legacy_node_prop(k, &v)
                {
                    return None;
                }
            } else if k == alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB {
                let PropValue::Bytes(raw) = &v else {
                    return None;
                };
                if raw.is_empty() || raw.len() > 256 {
                    return None;
                }
                let Ok(sub) = core::str::from_utf8(raw) else {
                    return None;
                };
                if sub.trim() != sub || sub.chars().any(|c| c.is_control()) {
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
        let comp_spec = super::super::registry::ALL_COMPONENT_SPECS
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
                if matches!(
                    spec.kind,
                    super::super::components::FieldValueKind::AssetUri
                ) {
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
