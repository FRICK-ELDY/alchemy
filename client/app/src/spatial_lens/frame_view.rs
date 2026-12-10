//! Per-frame frozen view pair (`FrameViewPair`), Hierarchy tree flattener, and 3-layer overlay
//! resolution (`InspectorDraft` → `PendingEditOverlay` → `Arc<SceneStore>` → `FieldSpec::default_value`).
//!
//! Guarantees:
//! - Hierarchy, Inspector, and 3D renderers read the exact same frozen `Arc<SceneStore>` within a frame.
//! - Active drag / text-input drafts live solely in [`InspectorDraft`] and never mutate Published state.
//! - Rejecting an `op_id` in [`PendingEditOverlay`] immediately rolls back resolved UI values to the
//!   host-confirmed `SceneStore` generation.
//! - Hierarchy flattening is deterministic (sorted by `EntityId`) and cycle-safe.
//!
//! Non-guarantees:
//! - Cross-frame undo/redo stack (handled separately).

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use alchemy_shared_sim::scene_store::registry::FieldSpec;
use alchemy_shared_sim::{ComponentId, EntityId, PropValue, SceneStore};

use crate::epoch_view::DisplayFrame;
use crate::pending_edits::PendingEditOverlay;

/// Local sparse property key for node Name (until wire `ENTITY_NAME` is added in S5).
#[allow(dead_code)]
pub const NODE_PROP_NAME: u32 = 0x0001_0001;
/// Local sparse property key for node Active flag (until wire `ENTITY_ACTIVE` is added in S5).
#[allow(dead_code)]
pub const NODE_PROP_ACTIVE: u32 = 0x0001_0002;

/// Frozen pair of dense display frame + sparse `SceneStore` snapshot for one render frame (S3 · §8.2).
#[derive(Clone, Debug)]
pub struct FrameViewPair {
    #[allow(dead_code)]
    pub display: Option<Arc<DisplayFrame>>,
    #[allow(dead_code)]
    pub scene: Arc<SceneStore>,
}

impl FrameViewPair {
    /// Build a frozen frame pair from a display snapshot and a `SceneStore` snapshot.
    #[inline]
    pub fn new(display: Option<Arc<DisplayFrame>>, scene: Arc<SceneStore>) -> Self {
        Self { display, scene }
    }
}

/// One flattened visible row in the Hierarchy tree derived from `SceneStore`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct HierarchyTreeRow {
    pub entity_id: EntityId,
    pub depth: u16,
    pub has_children: bool,
}

/// Flatten `scene` parent/child tree into deterministic DFS order (`EntityId` ascending).
///
/// Guards against corrupted cycles via a visited set.
#[allow(dead_code)]
pub fn flatten_scene_hierarchy(scene: &SceneStore) -> Vec<HierarchyTreeRow> {
    let entity_ids = scene.entity_ids();
    let live: HashSet<EntityId> = entity_ids.iter().copied().collect();
    let mut children_map: HashMap<Option<EntityId>, Vec<EntityId>> = HashMap::new();
    for &eid in entity_ids {
        let parent_key = scene.parent(eid).filter(|p| live.contains(p) && *p != eid);
        children_map.entry(parent_key).or_default().push(eid);
    }
    for kids in children_map.values_mut() {
        kids.sort_unstable();
    }

    let mut out = Vec::with_capacity(entity_ids.len());
    let mut visited = HashSet::with_capacity(entity_ids.len());
    let mut stack: Vec<(EntityId, u16)> = Vec::new();

    if let Some(roots) = children_map.get(&None) {
        for &root in roots.iter().rev() {
            stack.push((root, 0));
        }
    }

    while let Some((eid, depth)) = stack.pop() {
        if !visited.insert(eid) {
            continue;
        }
        let kids = children_map.get(&Some(eid));
        let has_children = kids.is_some_and(|k| !k.is_empty());
        out.push(HierarchyTreeRow {
            entity_id: eid,
            depth,
            has_children,
        });
        if let Some(kids) = kids {
            for &child in kids.iter().rev() {
                if !visited.contains(&child) {
                    stack.push((child, depth.saturating_add(1)));
                }
            }
        }
    }

    // Any disconnected cycle nodes not reachable from roots are appended at depth 0 deterministically.
    if visited.len() < entity_ids.len() {
        let mut remaining: Vec<EntityId> = entity_ids
            .iter()
            .copied()
            .filter(|eid| !visited.contains(eid))
            .collect();
        remaining.sort_unstable();
        for eid in remaining {
            out.push(HierarchyTreeRow {
                entity_id: eid,
                depth: 0,
                has_children: false,
            });
        }
    }

    out
}

/// Active unsubmitted UI edit draft (at most one item at a time; never mutates Published `SceneStore`).
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub enum InspectorDraft {
    /// Active keyboard text input (e.g. Entity Name).
    Text {
        entity_id: EntityId,
        field_id: u32,
        text: String,
    },
    /// Active horizontal scalar drag on a component field or slot scalar.
    Scalar {
        entity_id: EntityId,
        component_id: Option<ComponentId>,
        field_id: u32,
        sub_slot: u8,
        binding: u32,
        start_u: f32,
        base_value: f32,
        current_value: f32,
    },
}

/// Resolve a component field value through the fixed 4-tier priority (S3 · §8.1):
/// 1. [`InspectorDraft`]
/// 2. [`PendingEditOverlay`]
/// 3. [`SceneStore`] (`ComponentRecord::props`)
/// 4. [`FieldSpec::default_value`]
#[allow(dead_code)]
pub fn resolve_component_field(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    draft: Option<&InspectorDraft>,
    entity_id: EntityId,
    component_id: ComponentId,
    spec: &FieldSpec,
) -> PropValue {
    if let Some(InspectorDraft::Scalar {
        entity_id: d_eid,
        component_id: Some(d_cid),
        field_id: d_fid,
        current_value,
        ..
    }) = draft
    {
        if *d_eid == entity_id && *d_cid == component_id && *d_fid == spec.field_id {
            return PropValue::F32(*current_value);
        }
    }

    if let Some(val) = pending.component_field(entity_id, component_id, spec.field_id) {
        return val.clone();
    }

    if let Some(rec) = scene.component(component_id) {
        if rec.owner == entity_id && rec.attached {
            if let Some(val) = scene.component_property(component_id, spec.field_id) {
                return val.clone();
            }
        }
    }

    (spec.default_value)()
}

/// Resolve an entity's display name (`Draft → Pending → SceneStore → None`).
#[allow(dead_code)]
pub fn resolve_node_name<'a>(
    scene: &'a SceneStore,
    pending: &'a PendingEditOverlay,
    draft: Option<&'a InspectorDraft>,
    entity_id: EntityId,
) -> Option<&'a str> {
    if let Some(InspectorDraft::Text {
        entity_id: d_eid,
        field_id,
        text,
    }) = draft
    {
        if *d_eid == entity_id && *field_id == NODE_PROP_NAME {
            return Some(text.as_str());
        }
    }

    if let Some(PropValue::Bytes(b)) = pending.node_field(entity_id, NODE_PROP_NAME) {
        return std::str::from_utf8(b).ok();
    }

    scene
        .property(entity_id, NODE_PROP_NAME)
        .and_then(|val| match val {
            PropValue::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        })
}

/// Resolve an entity's `Active` flag (`Pending → SceneStore → true`).
#[allow(dead_code)]
pub fn resolve_node_active(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    entity_id: EntityId,
) -> bool {
    if let Some(PropValue::Bool(b)) = pending.node_field(entity_id, NODE_PROP_ACTIVE) {
        return *b;
    }

    scene
        .property(entity_id, NODE_PROP_ACTIVE)
        .and_then(|val| match *val {
            PropValue::Bool(b) => Some(b),
            _ => None,
        })
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pending_edits::PendingEditOp;
    use alchemy_shared_sim::scene_store::registry::{lookup_field_spec, ComponentKind};
    use alchemy_shared_sim::{CrdtOp, OpTimestamp};

    fn ts(clock: u64) -> OpTimestamp {
        OpTimestamp {
            clock,
            actor_id: 1,
            op_id: clock,
        }
    }

    #[test]
    fn switching_to_unedited_entity_never_leaks_previous_values() {
        let mut store = SceneStore::new();
        store.apply(CrdtOp::AddNode {
            ts: ts(1),
            node: 1,
            parent: None,
        });
        store.apply(CrdtOp::AddNode {
            ts: ts(2),
            node: 2,
            parent: None,
        });
        let c1 = 101;
        let c2 = 102;
        store.apply(CrdtOp::AttachComponent {
            ts: ts(3),
            owner: 1,
            component_id: c1,
            kind: ComponentKind::Material,
        });
        store.apply(CrdtOp::AttachComponent {
            ts: ts(4),
            owner: 2,
            component_id: c2,
            kind: ComponentKind::Material,
        });

        let metallic = lookup_field_spec(alchemy_protocol::edit_field_id::MATERIAL_METALLIC)
            .expect("MATERIAL_METALLIC");

        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(5),
            component_id: c1,
            field_id: metallic.field_id,
            value: PropValue::F32(0.85),
        });

        let pending = PendingEditOverlay::default();
        assert_eq!(
            resolve_component_field(&store, &pending, None, 1, c1, metallic),
            PropValue::F32(0.85)
        );
        // Entity 2 was never edited -> must resolve to FieldSpec::default_value (0.0), not 0.85.
        assert_eq!(
            resolve_component_field(&store, &pending, None, 2, c2, metallic),
            (metallic.default_value)()
        );
    }

    #[test]
    fn reject_removes_pending_and_rolls_back_ui_immediately() {
        let mut store = SceneStore::new();
        store.apply(CrdtOp::AddNode {
            ts: ts(1),
            node: 10,
            parent: None,
        });
        let cid = 201;
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2),
            owner: 10,
            component_id: cid,
            kind: ComponentKind::Light,
        });
        let range =
            lookup_field_spec(alchemy_protocol::edit_field_id::LIGHT_RANGE).expect("LIGHT_RANGE");

        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(3),
            component_id: cid,
            field_id: range.field_id,
            value: PropValue::F32(12.0),
        });

        let mut pending = PendingEditOverlay::default();
        pending.push(
            99,
            PendingEditOp::SetComponentField {
                entity_id: 10,
                component_id: cid,
                field_id: range.field_id,
                value: PropValue::F32(45.0),
            },
        );
        assert_eq!(
            resolve_component_field(&store, &pending, None, 10, cid, range),
            PropValue::F32(45.0)
        );

        // Host rejects op_id = 99 -> remove rolls back to confirmed 12.0 immediately.
        assert!(pending.remove(99));
        assert_eq!(
            resolve_component_field(&store, &pending, None, 10, cid, range),
            PropValue::F32(12.0)
        );
    }

    #[test]
    fn two_components_of_same_kind_resolve_independently() {
        let mut store = SceneStore::new();
        store.apply(CrdtOp::AddNode {
            ts: ts(1),
            node: 7,
            parent: None,
        });
        let l0 = 301;
        let l1 = 302;
        store.apply(CrdtOp::AttachComponent {
            ts: ts(2),
            owner: 7,
            component_id: l0,
            kind: ComponentKind::Light,
        });
        store.apply(CrdtOp::AttachComponent {
            ts: ts(3),
            owner: 7,
            component_id: l1,
            kind: ComponentKind::Light,
        });

        let range =
            lookup_field_spec(alchemy_protocol::edit_field_id::LIGHT_RANGE).expect("LIGHT_RANGE");

        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(4),
            component_id: l0,
            field_id: range.field_id,
            value: PropValue::F32(5.0),
        });
        store.apply(CrdtOp::SetComponentProperty {
            ts: ts(5),
            component_id: l1,
            field_id: range.field_id,
            value: PropValue::F32(25.0),
        });

        let pending = PendingEditOverlay::default();
        let draft = InspectorDraft::Scalar {
            entity_id: 7,
            component_id: Some(l0),
            field_id: range.field_id,
            sub_slot: 0,
            binding: 0,
            start_u: 0.0,
            base_value: 5.0,
            current_value: 8.5,
        };

        // Draft only affects l0; l1 remains 25.0 and Published store remains 5.0.
        assert_eq!(
            resolve_component_field(&store, &pending, Some(&draft), 7, l0, range),
            PropValue::F32(8.5)
        );
        assert_eq!(
            resolve_component_field(&store, &pending, Some(&draft), 7, l1, range),
            PropValue::F32(25.0)
        );
        assert_eq!(
            resolve_component_field(&store, &pending, None, 7, l0, range),
            PropValue::F32(5.0)
        );
    }

    #[test]
    fn frame_view_pair_freezes_single_scene_generation() {
        let snap = alchemy_shared_sim::SceneStoreSnapshot::new();
        let mut s1 = SceneStore::new();
        s1.apply(CrdtOp::AddNode {
            ts: ts(1),
            node: 1,
            parent: None,
        });
        snap.publish(s1);

        let frame = FrameViewPair::new(None, snap.load());
        assert_eq!(frame.scene.entity_ids(), &[1]);

        // Publish a newer generation while the frame is still being rendered.
        let mut s2 = SceneStore::new();
        s2.apply(CrdtOp::AddNode {
            ts: ts(1),
            node: 1,
            parent: None,
        });
        s2.apply(CrdtOp::AddNode {
            ts: ts(2),
            node: 2,
            parent: None,
        });
        snap.publish(s2);

        // Frozen FrameViewPair still sees generation 1 consistently across Hierarchy & Inspector.
        assert_eq!(frame.scene.entity_ids(), &[1]);
    }

    #[test]
    fn flatten_hierarchy_is_deterministic_and_cycle_safe() {
        let mut store = SceneStore::new();
        store.apply(CrdtOp::AddNode {
            ts: ts(1),
            node: 2,
            parent: None,
        });
        store.apply(CrdtOp::AddNode {
            ts: ts(2),
            node: 1,
            parent: None,
        });
        store.apply(CrdtOp::AddNode {
            ts: ts(3),
            node: 3,
            parent: Some(1),
        });

        let rows = flatten_scene_hierarchy(&store);
        assert_eq!(
            rows,
            vec![
                HierarchyTreeRow {
                    entity_id: 1,
                    depth: 0,
                    has_children: true,
                },
                HierarchyTreeRow {
                    entity_id: 3,
                    depth: 1,
                    has_children: false,
                },
                HierarchyTreeRow {
                    entity_id: 2,
                    depth: 0,
                    has_children: false,
                },
            ]
        );
    }
}
