//! Per-`ShaderRoot` graph extraction, formatting, and deterministic node matching (s-1051).
//!
//! Guarantees:
//! - Extracts only direct child Slots belonging to the requested `ShaderRoot` entity and rejects
//!   missing/detached roots or unsupported `SHADER_ROOT_SCHEMA_VERSION` fail-closed (`None`).
//! - Matches desired AST nodes against existing child Slots deterministically:
//!   1. Unique valid non-reserved DSL identifier `NODE_NAME` exact match.
//!   2. Duplicate valid `NODE_NAME` exact match broken by existing `ComponentId` ascending.
//!   3. Remaining unmatched nodes matched by identical `ShaderOp` broken by existing
//!      `ComponentId` ascending.
//!
//! Non-guarantees:
//! - Cross-root node matching or preserving arbitrary non-Shader child Slots.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use super::super::dsl::{format_shader_dsl, is_reserved_identifier};
use super::super::graph::{ShaderGraph, ShaderGraphNode};
use super::super::schema::is_valid_shader_ident;
use crate::scene_store::{ComponentKind, EntityId, SceneStore, SHADER_ROOT_SCHEMA_VERSION_V1};

/// Result of matching desired AST nodes against existing child Slots under a `ShaderRoot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MatchResult {
    /// Pairs of `(existing_idx, desired_idx)` that preserve the existing Slot & `ComponentId`.
    pub matched: Vec<(usize, usize)>,
    /// Indices into `desired` that must be spawned as new child Slots in Phase A.
    pub added_desired: Vec<usize>,
    /// Indices into `existing` whose child Slots must be despawned in Phase B.
    pub removed_existing: Vec<usize>,
}

/// Extract a single `ShaderRoot`'s [`ShaderGraph`] from `store` by its owner `root_entity_id` (s-1051).
///
/// Returns `None` if `root_entity_id` is not live, carries no attached `ShaderRoot` component,
/// or has an unsupported `SHADER_ROOT_SCHEMA_VERSION` (fail-closed).
pub fn extract_shader_root_graph(
    store: &SceneStore,
    root_entity_id: EntityId,
) -> Option<ShaderGraph> {
    if !store.is_live(root_entity_id) {
        return None;
    }
    let root_comp = store
        .entity_components(root_entity_id)
        .find(|c| c.attached && c.kind == ComponentKind::ShaderRoot)?;
    let graph = ShaderGraph::from_scene_store(store, root_comp.id)?;
    if graph.root.schema_version != SHADER_ROOT_SCHEMA_VERSION_V1 {
        return None;
    }
    Some(graph)
}

/// Format the live child Slots under `root_entity_id` into canonical Shader DSL text (s-1051).
///
/// Returns `None` if `root_entity_id` is not a valid v1 `ShaderRoot`.
pub fn format_shader_root_dsl(store: &SceneStore, root_entity_id: EntityId) -> Option<String> {
    extract_shader_root_graph(store, root_entity_id).map(|g| format_shader_dsl(&g))
}

/// Deterministically match `desired` AST nodes against `existing` child-Slot nodes (sorted by
/// `component_id` ascending).
pub(super) fn match_shader_nodes(
    existing: &[ShaderGraphNode],
    desired: &[ShaderGraphNode],
) -> MatchResult {
    let mut existing_used = vec![false; existing.len()];
    let mut desired_used = vec![false; desired.len()];
    let mut matched: Vec<(usize, usize)> = Vec::new();

    // Count valid DSL identifier occurrences across existing nodes.
    let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for node in existing {
        if is_valid_shader_dsl_identifier(&node.name) {
            *name_counts.entry(node.name.as_str()).or_insert(0) += 1;
        }
    }

    // Pass 1: unique valid `NODE_NAME` exact match (highest priority).
    let mut unique_existing_by_name: BTreeMap<&str, usize> = BTreeMap::new();
    for (ei, node) in existing.iter().enumerate() {
        if is_valid_shader_dsl_identifier(&node.name)
            && name_counts.get(node.name.as_str()) == Some(&1)
        {
            unique_existing_by_name.insert(node.name.as_str(), ei);
        }
    }
    for (di, dnode) in desired.iter().enumerate() {
        if !is_valid_shader_dsl_identifier(&dnode.name) {
            continue;
        }
        if let Some(&ei) = unique_existing_by_name.get(dnode.name.as_str()) {
            if !existing_used[ei] {
                existing_used[ei] = true;
                desired_used[di] = true;
                matched.push((ei, di));
            }
        }
    }

    // Pass 2: duplicate valid `NODE_NAME` exact match, broken by existing `ComponentId` ascending.
    // (`existing` is already sorted by `component_id` ascending.)
    for (di, dnode) in desired.iter().enumerate() {
        if desired_used[di] || !is_valid_shader_dsl_identifier(&dnode.name) {
            continue;
        }
        if let Some((ei, _)) = existing
            .iter()
            .enumerate()
            .find(|&(ei, enode)| !existing_used[ei] && enode.name == dnode.name)
        {
            existing_used[ei] = true;
            desired_used[di] = true;
            matched.push((ei, di));
        }
    }

    // Pass 3: remaining unnamed/auto-named nodes (including `SurfaceOut`) matched by identical
    // `ShaderOp`, broken by existing `ComponentId` ascending.
    for (di, dnode) in desired.iter().enumerate() {
        if desired_used[di] {
            continue;
        }
        if let Some((ei, _)) = existing
            .iter()
            .enumerate()
            .find(|&(ei, enode)| !existing_used[ei] && enode.op == dnode.op)
        {
            existing_used[ei] = true;
            desired_used[di] = true;
            matched.push((ei, di));
        }
    }

    matched.sort_unstable_by_key(|&(ei, _)| existing[ei].component_id);
    let added_desired = (0..desired.len()).filter(|&di| !desired_used[di]).collect();
    let removed_existing = (0..existing.len())
        .filter(|&ei| !existing_used[ei])
        .collect();

    MatchResult {
        matched,
        added_desired,
        removed_existing,
    }
}

#[inline]
pub(super) fn is_valid_shader_dsl_identifier(s: &str) -> bool {
    is_valid_shader_ident(s) && !is_reserved_identifier(s)
}
