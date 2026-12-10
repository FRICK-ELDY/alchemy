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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::{ApplyOutcome, CrdtOp, OpTimestamp};

    #[test]
    fn from_scene_store_exports_parents_and_props() {
        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        assert!(store.seed_node(2, Some(1)));
        let outcome = store.apply(CrdtOp::SetProperty {
            ts: OpTimestamp {
                lamport: 1,
                actor_id: 1,
            },
            node: 2,
            prop_key: 7,
            value: PropValue::U32(42),
        });
        assert_eq!(outcome, ApplyOutcome::Applied);

        let snap = RoomSnapshot::from_scene_store(&store, 3, 11, [9u8; 32]);
        assert_eq!(snap.host_epoch, 3);
        assert_eq!(snap.room_seq, 11);
        assert_eq!(snap.op_chain_hash, [9u8; 32]);
        assert!(snap.exec_poses.is_empty());
        assert_eq!(snap.nodes.len(), 2);

        let n1 = snap.nodes.iter().find(|n| n.entity_id == 1).unwrap();
        assert_eq!(n1.parent, None);
        assert!(n1.props.is_empty());

        let n2 = snap.nodes.iter().find(|n| n.entity_id == 2).unwrap();
        assert_eq!(n2.parent, Some(1));
        assert_eq!(n2.props, vec![(7, PropValue::U32(42))]);
    }

    #[test]
    fn from_scene_store_sorts_nodes_by_entity_id() {
        let mut store = SceneStore::new();
        // Insert out of id order so dense walk ≠ entity_id order.
        assert!(store.seed_node(5, None));
        assert!(store.seed_node(1, None));
        assert!(store.seed_node(3, Some(1)));
        let dense: Vec<_> = store.entity_ids().to_vec();
        assert_ne!(dense, vec![1, 3, 5], "precondition: dense ≠ sorted");

        let snap = RoomSnapshot::from_scene_store(&store, 0, 0, [0u8; 32]);
        let ids: Vec<_> = snap.nodes.iter().map(|n| n.entity_id).collect();
        assert_eq!(ids, vec![1, 3, 5]);
    }

    #[test]
    fn to_scene_store_restores_trashed_node_with_components() {
        let mut host = SceneStore::new();
        assert!(host.seed_node(1, None));
        assert!(host.seed_node(2, Some(1)));
        assert_eq!(
            host.apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(10, 1),
                component_id: 901,
                owner: 2,
                kind: ComponentKind::Material,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(11, 1),
                component_id: 901,
                prop_key: alchemy_protocol::edit_field_id::MATERIAL_METALLIC,
                value: PropValue::F32(0.9),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.move_to_trash_sparse(2, OpTimestamp::new(12, 1)),
            Ok(Some(1))
        );

        let snap = RoomSnapshot::from_scene_store(&host, 1, 7, [0x55; 32]);
        let rebuilt = snap.to_scene_store();
        assert!(rebuilt.is_live(1));
        assert!(rebuilt.is_trashed(2));
        let comp = rebuilt.component(901).expect("trashed node component");
        assert_eq!(comp.owner, 2);
        assert_eq!(
            comp.property(alchemy_protocol::edit_field_id::MATERIAL_METALLIC),
            Some(&PropValue::F32(0.9))
        );
        assert_eq!(
            RoomSnapshot::from_scene_store(&rebuilt, 1, 7, [0x55; 32]),
            snap
        );
    }

    #[test]
    fn save_reload_roundtrip_preserves_multi_components_enabled_and_props() {
        let mut host = SceneStore::new();
        assert_eq!(
            host.apply_sparse(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(1, 1),
                node: 10,
                parent: None,
            }),
            ApplyOutcome::Applied
        );
        // Attach two Light components and one Material component; disable one Light; detach another.
        assert_eq!(
            host.apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(2, 1),
                component_id: 1001,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(3, 1),
                component_id: 1002,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::AttachComponent {
                ts: OpTimestamp::new(4, 1),
                component_id: 1003,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::SetComponentProperty {
                ts: OpTimestamp::new(5, 1),
                component_id: 1001,
                prop_key: alchemy_protocol::edit_field_id::LIGHT_RANGE,
                value: PropValue::F32(18.0),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::SetComponentEnabled {
                ts: OpTimestamp::new(6, 1),
                component_id: 1002,
                enabled: false,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            host.apply_sparse(CrdtOp::DetachComponent {
                ts: OpTimestamp::new(7, 1),
                component_id: 1003,
            }),
            ApplyOutcome::Applied
        );

        let saved = RoomSnapshot::from_scene_store(&host, 2, 42, [0xAB; 32]);
        let reloaded = saved.to_scene_store();

        let c1 = reloaded.component(1001).expect("light 1001");
        assert!(c1.attached && c1.enabled);
        assert_eq!(
            c1.property(alchemy_protocol::edit_field_id::LIGHT_RANGE),
            Some(&PropValue::F32(18.0))
        );
        let c2 = reloaded.component(1002).expect("light 1002");
        assert!(c2.attached && !c2.enabled);
        assert!(reloaded.component(1003).is_none());
        assert_eq!(
            RoomSnapshot::from_scene_store(&reloaded, 2, 42, [0xAB; 32]),
            saved
        );
    }
}
