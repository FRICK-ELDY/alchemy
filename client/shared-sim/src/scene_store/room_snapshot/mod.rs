//! Late Join RoomSnapshot skeleton (x00e5 枠).
//!
//! Guarantees: data shape for Scene Store full dump + optional execution-face
//! poses; [`RoomSnapshot::from_scene_store`] exports sparse parents/props with
//! **`nodes` sorted by `entity_id` ascending** and props by `prop_key`
//! (deterministic compare / hash input for Verifier / Late Join).
//! Non-guarantees: Zenoh `…/snapshot` / `…/sim_state` wire replacement;
//! PROTOCOL_PIN carriage; Verifier Spot-Check heuristics;
//! [`TrashStore`] TTL / FIFO GC metadata (export is Scene Store rows only —
//! trashed parents appear as `Some(TRASH_ENTITY_ID)`, but lease-tick / queue
//! order is not restored from this snapshot).

use super::{
    is_trash_entity_id, ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue,
    SceneStore, TRASH_ENTITY_ID,
};

/// One sparse Scene Store row in a [`RoomSnapshot`].
#[derive(Clone, Debug, PartialEq)]
pub struct RoomSnapshotNode {
    pub entity_id: EntityId,
    /// Additive 128-bit persistent identity (big-endian; Phase 1b non-guarantee: not yet
    /// carried on wire proto and re-derived from `entity_id` embed on decode · S19).
    pub stable_uuid: [u8; 16],
    pub parent: Option<EntityId>,
    /// Property bag sorted by `prop_key` ascending (deterministic export).
    pub props: Vec<(u32, PropValue)>,
}

/// One attached first-class component in a [`RoomSnapshot`] (S2).
#[derive(Clone, Debug, PartialEq)]
pub struct RoomSnapshotComponent {
    pub component_id: ComponentId,
    pub owner: EntityId,
    pub kind: ComponentKind,
    pub enabled: bool,
    /// Property bag sorted by `prop_key` ascending (deterministic export).
    pub props: Vec<(u32, PropValue)>,
}

/// Execution-face pose placeholder (not `…/sim_state` wire).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomSnapshotPose {
    pub entity_id: EntityId,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub scale: [f32; 3],
}

/// Late Join / handover skeleton: Scene Store full dump + optional exec poses.
///
/// Current production Late Join remains RenderFrame `…/snapshot`; planned
/// handover speed restore remains `…/sim_state`. This type does not weaken
/// those contracts.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomSnapshot {
    pub host_epoch: u64,
    pub room_seq: u64,
    pub op_chain_hash: [u8; 32],
    /// Sparse rows sorted by [`RoomSnapshotNode::entity_id`] ascending.
    pub nodes: Vec<RoomSnapshotNode>,
    /// Attached components sorted by [`RoomSnapshotComponent::component_id`] ascending.
    pub components: Vec<RoomSnapshotComponent>,
    /// Caller-supplied execution poses (default empty from [`Self::from_scene_store`]).
    ///
    /// **Contract:** when non-empty, must be sorted by [`RoomSnapshotPose::entity_id`]
    /// ascending (same as `nodes`) so Verifier / Late Join compare/hash is stable.
    pub exec_poses: Vec<RoomSnapshotPose>,
}

impl RoomSnapshot {
    /// Export every sparse row (including trashed) with parent + props + attached components.
    ///
    /// Order is **`entity_id` ascending** for nodes and **`component_id` ascending**
    /// for components (deterministic compare / hash).
    /// Does **not** include [`super::TrashStore`] TTL/FIFO metadata.
    /// `exec_poses` is left empty — host / Arena attach denser state later.
    pub fn from_scene_store(
        store: &SceneStore,
        host_epoch: u64,
        room_seq: u64,
        op_chain_hash: [u8; 32],
    ) -> Self {
        let mut nodes = Vec::with_capacity(store.len());
        let mut components = Vec::with_capacity(store.component_count());
        for &entity_id in store.entity_ids() {
            nodes.push(RoomSnapshotNode {
                entity_id,
                stable_uuid: crate::ids::stable_uuid_to_bytes(crate::ids::stable_from_entity_id(
                    entity_id,
                )),
                parent: store.parent(entity_id),
                props: store.properties(entity_id),
            });
            for comp in store.entity_components(entity_id) {
                components.push(RoomSnapshotComponent {
                    component_id: comp.id,
                    owner: comp.owner,
                    kind: comp.kind,
                    enabled: comp.enabled,
                    props: comp.properties(),
                });
            }
        }
        nodes.sort_by_key(|n| n.entity_id);
        components.sort_by_key(|c| c.component_id);
        Self {
            host_epoch,
            room_seq,
            op_chain_hash,
            nodes,
            components,
            exec_poses: Vec::new(),
        }
    }

    /// Rebuild a [`SceneStore`] from this snapshot (Late Join / gap resync; S2).
    pub fn to_scene_store(&self) -> SceneStore {
        let mut store = SceneStore::new();
        let mut trashed: Vec<EntityId> = Vec::new();
        for node in &self.nodes {
            let is_trashed = matches!(node.parent, Some(p) if is_trash_entity_id(p));
            let seed_parent = if is_trashed { None } else { node.parent };
            if !store.seed_node(node.entity_id, seed_parent) {
                continue;
            }
            if is_trashed {
                trashed.push(node.entity_id);
            }
            let prop_ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
            for (prop_key, value) in &node.props {
                let _ = store.apply_sparse(CrdtOp::SetProperty {
                    ts: prop_ts,
                    node: node.entity_id,
                    prop_key: *prop_key,
                    value: value.clone(),
                });
            }
        }
        for comp in &self.components {
            let attach_ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
            if !store
                .apply_sparse(CrdtOp::AttachComponent {
                    ts: attach_ts,
                    component_id: comp.component_id,
                    owner: comp.owner,
                    kind: comp.kind,
                })
                .is_success()
            {
                continue;
            }
            if !comp.enabled {
                let en_ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
                let _ = store.apply_sparse(CrdtOp::SetComponentEnabled {
                    ts: en_ts,
                    component_id: comp.component_id,
                    enabled: false,
                });
            }
            let prop_ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
            for (prop_key, value) in &comp.props {
                let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
                    ts: prop_ts,
                    component_id: comp.component_id,
                    prop_key: *prop_key,
                    value: value.clone(),
                });
            }
        }
        for entity_id in trashed {
            let trash_ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
            let _ = store.apply_sparse(CrdtOp::MoveNode {
                ts: trash_ts,
                node: entity_id,
                new_parent: Some(TRASH_ENTITY_ID),
            });
        }
        store
    }

    /// Convert to wire protobuf [`alchemy_protocol::SceneSnapshot`] (S8 Late Join).
    pub fn to_proto(&self) -> alchemy_protocol::SceneSnapshot {
        use alchemy_protocol::scene_snapshot_prop::Value as ProtoVal;
        let encode_prop =
            |(prop_key, val): &(u32, PropValue)| -> alchemy_protocol::SceneSnapshotProp {
                let value = match val {
                    PropValue::Bool(b) => Some(ProtoVal::BoolVal(*b)),
                    PropValue::U32(u) => Some(ProtoVal::U32Val(*u)),
                    PropValue::F32(f) => Some(ProtoVal::F32Val(*f)),
                    PropValue::F32x3([x, y, z]) => {
                        Some(ProtoVal::F32x3Val(alchemy_protocol::SceneSnapshotF32x3 {
                            x: *x,
                            y: *y,
                            z: *z,
                        }))
                    }
                    PropValue::F32x4([x, y, z, w]) => {
                        Some(ProtoVal::F32x4Val(alchemy_protocol::SceneSnapshotF32x4 {
                            x: *x,
                            y: *y,
                            z: *z,
                            w: *w,
                        }))
                    }
                    PropValue::Bytes(b) => Some(ProtoVal::BytesVal(b.clone())),
                    PropValue::Blake3(h) => Some(ProtoVal::Blake3Val(h.to_vec())),
                    PropValue::EntityRef(id) => Some(ProtoVal::EntityRefVal(*id)),
                    PropValue::ComponentRef(id) => Some(ProtoVal::ComponentRefVal(*id)),
                };
                alchemy_protocol::SceneSnapshotProp {
                    prop_key: *prop_key,
                    value,
                }
            };
        alchemy_protocol::SceneSnapshot {
            host_epoch: self.host_epoch,
            room_seq: self.room_seq,
            op_chain_hash: self.op_chain_hash.to_vec(),
            nodes: self
                .nodes
                .iter()
                .map(|n| alchemy_protocol::SceneSnapshotNode {
                    entity_id: n.entity_id,
                    parent_entity_id: n.parent.unwrap_or(0),
                    props: n.props.iter().map(encode_prop).collect(),
                })
                .collect(),
            components: self
                .components
                .iter()
                .map(|c| alchemy_protocol::SceneSnapshotComponent {
                    component_id: c.component_id,
                    owner_entity_id: c.owner,
                    component_kind: u32::from(c.kind.as_u16()),
                    enabled: c.enabled,
                    props: c.props.iter().map(encode_prop).collect(),
                })
                .collect(),
            duplicate_origins: Vec::new(),
        }
    }

    /// Reconstruct from wire protobuf [`alchemy_protocol::SceneSnapshot`] (S8 Late Join).
    ///
    /// Unknown component kinds or malformed `blake3_val` (len != 32) are skipped fail-closed.
    pub fn from_proto(proto: &alchemy_protocol::SceneSnapshot) -> Self {
        use alchemy_protocol::scene_snapshot_prop::Value as ProtoVal;
        let decode_prop = |p: &alchemy_protocol::SceneSnapshotProp| -> Option<(u32, PropValue)> {
            let val = match p.value.as_ref()? {
                ProtoVal::BoolVal(b) => PropValue::Bool(*b),
                ProtoVal::U32Val(u) => PropValue::U32(*u),
                ProtoVal::F32Val(f) => f.is_finite().then_some(PropValue::F32(*f))?,
                ProtoVal::F32x3Val(v) => (v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
                    .then_some(PropValue::F32x3([v.x, v.y, v.z]))?,
                ProtoVal::F32x4Val(v) => {
                    (v.x.is_finite() && v.y.is_finite() && v.z.is_finite() && v.w.is_finite())
                        .then_some(PropValue::F32x4([v.x, v.y, v.z, v.w]))?
                }
                ProtoVal::BytesVal(b) => PropValue::Bytes(b.clone()),
                ProtoVal::Blake3Val(b) => {
                    let arr: [u8; 32] = b.as_slice().try_into().ok()?;
                    PropValue::Blake3(arr)
                }
                ProtoVal::EntityRefVal(id) => PropValue::EntityRef(*id),
                ProtoVal::ComponentRefVal(id) => PropValue::ComponentRef(*id),
            };
            Some((p.prop_key, val))
        };
        let mut op_chain_hash = [0u8; 32];
        if proto.op_chain_hash.len() == 32 {
            op_chain_hash.copy_from_slice(&proto.op_chain_hash);
        }
        let nodes = proto
            .nodes
            .iter()
            .map(|n| RoomSnapshotNode {
                entity_id: n.entity_id,
                stable_uuid: crate::ids::stable_uuid_to_bytes(crate::ids::stable_from_entity_id(
                    n.entity_id,
                )),
                parent: (n.parent_entity_id != 0).then_some(n.parent_entity_id),
                props: n.props.iter().filter_map(decode_prop).collect(),
            })
            .collect();
        let components = proto
            .components
            .iter()
            .filter_map(|c| {
                let kind_u16 = u16::try_from(c.component_kind).ok()?;
                let kind = ComponentKind::from_u16(kind_u16)?;
                Some(RoomSnapshotComponent {
                    component_id: c.component_id,
                    owner: c.owner_entity_id,
                    kind,
                    enabled: c.enabled,
                    props: c.props.iter().filter_map(decode_prop).collect(),
                })
            })
            .collect();
        Self {
            host_epoch: proto.host_epoch,
            room_seq: proto.room_seq,
            op_chain_hash,
            nodes,
            components,
            exec_poses: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
