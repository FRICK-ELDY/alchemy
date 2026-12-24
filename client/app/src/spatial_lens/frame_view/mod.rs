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

use std::collections::HashSet;
use std::sync::Arc;

use alchemy_shared_sim::{EntityId, SceneStore};

use crate::sync::epoch_view::DisplayFrame;
use alchemy_client_core::pending_edits::PendingEditOverlay;

/// Wire sparse property key for node Name (`edit_field_id::NODE_NAME` · S13).
pub const NODE_PROP_NAME: u32 = alchemy_protocol::edit_field_id::NODE_NAME;
/// Wire sparse property key for node Active flag (`edit_field_id::NODE_ACTIVE` · S13).
pub const NODE_PROP_ACTIVE: u32 = alchemy_protocol::edit_field_id::NODE_ACTIVE;

/// Frozen pair of dense display frame + sparse `SceneStore` snapshot for one render frame (S3 · §8.2).
#[derive(Clone, Debug)]
pub struct FrameViewPair {
    pub display: Option<Arc<DisplayFrame>>,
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
pub struct HierarchyTreeRow {
    pub entity_id: EntityId,
    pub depth: u16,
    pub has_children: bool,
}

/// Flatten the subtree rooted at `root_entity_id` into deterministic DFS order (`EntityId` ascending · s-887).
///
/// Falls back to an empty list when `root_entity_id` is not live in `scene`.
/// Cycle-safe via a visited set.
pub fn flatten_scene_hierarchy_from(
    scene: &SceneStore,
    root_entity_id: EntityId,
) -> Vec<HierarchyTreeRow> {
    flatten_scene_hierarchy_from_inner(scene, root_entity_id, None)
}

/// Flatten the subtree rooted at `root_entity_id`, skipping descendants of any entity in
/// `collapsed` while preserving `has_children: true` on collapsed parents (s-904).
pub fn flatten_scene_hierarchy_from_with_collapsed(
    scene: &SceneStore,
    root_entity_id: EntityId,
    collapsed: &HashSet<EntityId>,
) -> Vec<HierarchyTreeRow> {
    let filter = (!collapsed.is_empty()).then_some(collapsed);
    flatten_scene_hierarchy_from_inner(scene, root_entity_id, filter)
}

fn flatten_scene_hierarchy_from_inner(
    scene: &SceneStore,
    root_entity_id: EntityId,
    collapsed: Option<&HashSet<EntityId>>,
) -> Vec<HierarchyTreeRow> {
    if root_entity_id == 0 || !scene.is_live(root_entity_id) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    let mut stack: Vec<(EntityId, u16)> = vec![(root_entity_id, 0)];
    while let Some((eid, depth)) = stack.pop() {
        if !visited.insert(eid) || !scene.is_live(eid) {
            continue;
        }
        let kids = scene.children_of(Some(eid));
        let has_children = kids.iter().any(|&c| c != eid && scene.is_live(c));
        out.push(HierarchyTreeRow {
            entity_id: eid,
            depth,
            has_children,
        });
        if collapsed.is_some_and(|set| set.contains(&eid)) {
            continue;
        }
        for &child in kids.iter().rev() {
            if child != eid && scene.is_live(child) && !visited.contains(&child) {
                stack.push((child, depth.saturating_add(1)));
            }
        }
    }
    out
}

/// Mark descendants of collapsed parents as visited without emitting rows so orphan/cycle
/// fallback checks do not misclassify intentionally hidden subtrees as disconnected nodes.
fn mark_collapsed_descendants_visited(
    scene: &SceneStore,
    skipped_parents: &[EntityId],
    visited: &mut HashSet<EntityId>,
) {
    let mut stack: Vec<EntityId> = Vec::new();
    for &parent in skipped_parents {
        for &child in scene.children_of(Some(parent)) {
            if child != parent && scene.contains(child) && !visited.contains(&child) {
                stack.push(child);
            }
        }
    }
    while let Some(eid) = stack.pop() {
        if !visited.insert(eid) {
            continue;
        }
        for &child in scene.children_of(Some(eid)) {
            if child != eid && scene.contains(child) && !visited.contains(&child) {
                stack.push(child);
            }
        }
    }
}

/// Flatten `scene` parent/child tree into deterministic DFS order (`EntityId` ascending).
///
/// Uses `SceneStore::children_of` (already sorted, O(1) lookup · S16) so normal scenes
/// traverse in O(N) without rebuilding a `HashMap` or sorting every frame.
/// Guards against orphan parents / disconnected cycles via a visited set.
pub fn flatten_scene_hierarchy(scene: &SceneStore) -> Vec<HierarchyTreeRow> {
    flatten_scene_hierarchy_inner(scene, None)
}

/// Flatten `scene` parent/child tree into deterministic DFS order, skipping descendants of
/// entities in `collapsed` while preserving `has_children: true` on collapsed parents (s-904).
pub fn flatten_scene_hierarchy_with_collapsed(
    scene: &SceneStore,
    collapsed: &HashSet<EntityId>,
) -> Vec<HierarchyTreeRow> {
    let filter = (!collapsed.is_empty()).then_some(collapsed);
    flatten_scene_hierarchy_inner(scene, filter)
}

fn flatten_scene_hierarchy_inner(
    scene: &SceneStore,
    collapsed: Option<&HashSet<EntityId>>,
) -> Vec<HierarchyTreeRow> {
    let total = scene.len();
    if total == 0 {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(total);
    let mut visited = HashSet::with_capacity(total);
    let mut stack: Vec<(EntityId, u16)> = Vec::new();
    let mut skipped_collapsed: Vec<EntityId> = Vec::new();

    // Fast path: merge sorted `root_entity_ids` and virtual-trash children (both O(1) slice lookups)
    // in descending EntityId order onto the DFS stack so even scenes with trashed nodes avoid a
    // second full-store pass.
    let roots = scene.root_entity_ids();
    let trashed = scene.children_of(Some(alchemy_shared_sim::TRASH_ENTITY_ID));
    if trashed.is_empty() {
        for &root in roots.iter().rev() {
            stack.push((root, 0));
        }
    } else {
        let mut i = roots.len();
        let mut j = trashed.len();
        while i > 0 || j > 0 {
            let take_root = match (i > 0, j > 0) {
                (true, true) => roots[i - 1] >= trashed[j - 1],
                (true, false) => true,
                (false, true) => false,
                (false, false) => unreachable!(),
            };
            if take_root {
                i -= 1;
                stack.push((roots[i], 0));
            } else {
                j -= 1;
                stack.push((trashed[j], 0));
            }
        }
    }

    while let Some((eid, depth)) = stack.pop() {
        if !visited.insert(eid) {
            continue;
        }
        let kids = scene.children_of(Some(eid));
        let has_children = kids.iter().any(|&c| c != eid && scene.contains(c));
        out.push(HierarchyTreeRow {
            entity_id: eid,
            depth,
            has_children,
        });
        if has_children && collapsed.is_some_and(|set| set.contains(&eid)) {
            skipped_collapsed.push(eid);
            continue;
        }
        for &child in kids.iter().rev() {
            if child != eid && scene.contains(child) && !visited.contains(&child) {
                stack.push((child, depth.saturating_add(1)));
            }
        }
    }

    if visited.len() < total && !skipped_collapsed.is_empty() {
        mark_collapsed_descendants_visited(scene, &skipped_collapsed, &mut visited);
    }

    // Slow path: orphan parents (e.g. missing parent or virtual TRASH) or disconnected cycles.
    // Re-runs DFS with merged sorted roots so output order stays deterministic by EntityId.
    if visited.len() < total {
        out.clear();
        visited.clear();
        stack.clear();
        skipped_collapsed.clear();

        let mut extra_roots: Vec<EntityId> = scene
            .entity_ids()
            .iter()
            .copied()
            .filter(|&eid| {
                scene
                    .parent(eid)
                    .is_none_or(|p| !scene.contains(p) || p == eid)
            })
            .collect();
        extra_roots.sort_unstable();
        for &root in extra_roots.iter().rev() {
            stack.push((root, 0));
        }

        while let Some((eid, depth)) = stack.pop() {
            if !visited.insert(eid) {
                continue;
            }
            let kids = scene.children_of(Some(eid));
            let has_children = kids.iter().any(|&c| c != eid && scene.contains(c));
            out.push(HierarchyTreeRow {
                entity_id: eid,
                depth,
                has_children,
            });
            if has_children && collapsed.is_some_and(|set| set.contains(&eid)) {
                skipped_collapsed.push(eid);
                continue;
            }
            for &child in kids.iter().rev() {
                if child != eid && scene.contains(child) && !visited.contains(&child) {
                    stack.push((child, depth.saturating_add(1)));
                }
            }
        }

        if visited.len() < total && !skipped_collapsed.is_empty() {
            mark_collapsed_descendants_visited(scene, &skipped_collapsed, &mut visited);
        }

        if visited.len() < total {
            let mut remaining: Vec<EntityId> = scene
                .entity_ids()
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
    }

    out
}

mod draft;
pub use draft::{resolve_component_field, resolve_node_active, resolve_node_name, InspectorDraft};

#[cfg(test)]
mod tests;
