//! Per-`FormulaRoot` graph extraction, formatting, and deterministic node matching (s-912).
//!
//! Guarantees:
//! - Extracts only direct child Slots belonging to the requested `FormulaRoot` entity
//!   (including disabled roots so text editing works before enabling) and rejects unknown
//!   `schema_version` fail-closed (`None`).
//! - Matches desired AST nodes against existing child Slots deterministically:
//!   1. Unique valid non-reserved DSL identifier `NODE_NAME` exact match.
//!   2. Duplicate valid `NODE_NAME` exact match broken by existing `ComponentId` ascending.
//!   3. Remaining unmatched nodes matched by identical `FormulaOp` broken by existing
//!      `ComponentId` ascending.
//!
//! Non-guarantees:
//! - Cross-root node matching or preserving arbitrary non-Formula child Slots.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use alchemy_protocol::edit_field_id;

use super::super::ast::{
    format_formula_dsl, FormulaFieldChannel, FormulaGraph, FormulaGraphNode, FormulaGraphRoot,
    FormulaOp, FormulaValue, FormulaValueType, FORMULA_ROOT_SCHEMA_VERSION_V1,
    MAX_LOGIC_NODES_PER_TICK,
};
use crate::scene_store::{
    ComponentId, ComponentKind, ComponentRecord, EntityId, PropValue, SceneStore,
    FORMULA_NODE_CONST_MAX, FORMULA_NODE_CONST_MIN, FORMULA_NODE_FIELD_ID_MAX,
    FORMULA_NODE_IMPULSE_IN_SLOT_MAX,
};

/// Result of matching desired AST nodes against existing child Slots under a `FormulaRoot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MatchResult {
    /// Pairs of `(existing_idx, desired_idx)` that preserve the existing Slot & `ComponentId`.
    pub matched: Vec<(usize, usize)>,
    /// Indices into `desired` that must be spawned as new child Slots in Phase A.
    pub added_desired: Vec<usize>,
    /// Indices into `existing` whose child Slots must be despawned in Phase B.
    pub removed_existing: Vec<usize>,
}

/// Extract a single `FormulaRoot`'s [`FormulaGraph`] from `store` (including disabled roots so
/// users can view and edit Formula text before enabling it · s-912).
///
/// Returns `None` if `root_entity_id` is not live, carries no `FormulaRoot` component, or has
/// an unsupported `FORMULA_ROOT_SCHEMA_VERSION` / invalid root property (fail-closed).
pub fn extract_formula_root_graph(
    store: &SceneStore,
    root_entity_id: EntityId,
) -> Option<FormulaGraph> {
    if !store.is_live(root_entity_id) {
        return None;
    }
    let root_comp = store
        .entity_components(root_entity_id)
        .find(|c| c.kind == ComponentKind::FormulaRoot)?;
    let schema_version = match root_comp.property(edit_field_id::FORMULA_ROOT_SCHEMA_VERSION) {
        None => FORMULA_ROOT_SCHEMA_VERSION_V1,
        Some(PropValue::U32(v)) => *v,
        Some(_) => return None,
    };
    if schema_version != FORMULA_ROOT_SCHEMA_VERSION_V1 {
        return None;
    }
    let unpacked = match root_comp.property(edit_field_id::FORMULA_ROOT_UNPACKED) {
        Some(PropValue::Bool(b)) => *b,
        None => false,
        Some(_) => return None,
    };
    let prop_enabled = match root_comp.property(edit_field_id::FORMULA_ROOT_ENABLED) {
        Some(PropValue::Bool(b)) => *b,
        None => true,
        Some(_) => return None,
    };
    let root = FormulaGraphRoot {
        root_component_id: root_comp.id,
        root_entity_id,
        unpacked,
        enabled: root_comp.enabled && prop_enabled,
        schema_version,
    };

    let mut nodes: Vec<FormulaGraphNode> = Vec::new();
    let mut quarantined_nodes: Vec<ComponentId> = Vec::new();
    for &child_eid in store.children_of(Some(root_entity_id)) {
        if !store.is_live(child_eid) {
            continue;
        }
        let slot_name = match store.property(child_eid, edit_field_id::NODE_NAME) {
            Some(PropValue::Bytes(b)) => std::str::from_utf8(b).unwrap_or("").to_owned(),
            _ => String::new(),
        };
        for comp in store.entity_components(child_eid) {
            if comp.kind != ComponentKind::FormulaNode {
                continue;
            }
            match decode_formula_node(comp, root_entity_id, &slot_name) {
                Some(node) => nodes.push(node),
                None => quarantined_nodes.push(comp.id),
            }
        }
    }
    nodes.sort_unstable_by_key(|n| n.component_id);
    quarantined_nodes.sort_unstable();
    let truncated = nodes.len() > MAX_LOGIC_NODES_PER_TICK;
    if truncated {
        nodes.truncate(MAX_LOGIC_NODES_PER_TICK);
    }

    Some(FormulaGraph::from_parts(
        vec![root],
        nodes,
        Vec::new(),
        quarantined_nodes,
        truncated,
    ))
}

/// Format the live child Slots under `root_entity_id` into canonical Formula DSL text (s-912).
///
/// Returns `None` if `root_entity_id` is not a valid v1 `FormulaRoot`.
pub fn format_formula_root_dsl(store: &SceneStore, root_entity_id: EntityId) -> Option<String> {
    extract_formula_root_graph(store, root_entity_id).map(|g| format_formula_dsl(&g))
}

/// Deterministically match `desired` AST nodes against `existing` child-Slot nodes (sorted by
/// `component_id` ascending).
pub(super) fn match_formula_nodes(
    existing: &[FormulaGraphNode],
    desired: &[FormulaGraphNode],
) -> MatchResult {
    let mut existing_used = vec![false; existing.len()];
    let mut desired_used = vec![false; desired.len()];
    let mut matched: Vec<(usize, usize)> = Vec::new();

    // Count valid DSL identifier occurrences across existing nodes.
    let mut name_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for node in existing {
        if is_valid_dsl_identifier(&node.name) {
            *name_counts.entry(node.name.as_str()).or_insert(0) += 1;
        }
    }

    // Pass 1: unique valid `NODE_NAME` exact match (highest priority).
    let mut unique_existing_by_name: BTreeMap<&str, usize> = BTreeMap::new();
    for (ei, node) in existing.iter().enumerate() {
        if is_valid_dsl_identifier(&node.name) && name_counts.get(node.name.as_str()) == Some(&1) {
            unique_existing_by_name.insert(node.name.as_str(), ei);
        }
    }
    for (di, dnode) in desired.iter().enumerate() {
        if !is_valid_dsl_identifier(&dnode.name) {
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
        if desired_used[di] || !is_valid_dsl_identifier(&dnode.name) {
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

    // Pass 3: remaining unnamed/auto-named nodes matched by identical `FormulaOp`, broken by
    // existing `ComponentId` ascending.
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

pub(super) fn is_valid_dsl_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !matches!(
        s,
        "bind"
            | "var"
            | "let"
            | "drive"
            | "on"
            | "set"
            | "true"
            | "false"
            | "bool"
            | "i32"
            | "f32"
            | "vec3"
            | "quat"
            | "entity"
            | "comp"
            | "field"
            | "lerp"
            | "clamp"
            | "select"
            | "button"
            | "timer"
            | "grab_start"
            | "grab_end"
            | "pulse"
            | "transform_delta"
    )
}

fn decode_formula_node(
    comp: &ComponentRecord,
    root_entity_id: EntityId,
    slot_name: &str,
) -> Option<FormulaGraphNode> {
    let op = match comp.property(edit_field_id::FORMULA_NODE_OP) {
        None => FormulaOp::default(),
        Some(PropValue::U32(raw)) => FormulaOp::from_u32(*raw)?,
        Some(_) => return None,
    };
    let value_type = match comp.property(edit_field_id::FORMULA_NODE_VALUE_TYPE) {
        None => FormulaValueType::default(),
        Some(PropValue::U32(raw)) => FormulaValueType::from_u32(*raw)?,
        Some(_) => return None,
    };
    let field_channel = match comp.property(edit_field_id::FORMULA_NODE_FIELD_CHANNEL) {
        None => FormulaFieldChannel::default(),
        Some(PropValue::U32(raw)) => FormulaFieldChannel::from_u32(*raw)?,
        Some(_) => return None,
    };
    let const_f32x4 = match comp.property(edit_field_id::FORMULA_NODE_CONST_F32X4) {
        None => [0.0; 4],
        Some(PropValue::F32x4(v)) => {
            if !v.iter().all(|x| {
                x.is_finite() && (FORMULA_NODE_CONST_MIN..=FORMULA_NODE_CONST_MAX).contains(x)
            }) {
                return None;
            }
            *v
        }
        Some(_) => return None,
    };
    let const_u32 = match comp.property(edit_field_id::FORMULA_NODE_CONST_U32) {
        None => 0,
        Some(PropValue::U32(v)) => *v,
        Some(_) => return None,
    };
    let in_a = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IN_A)?;
    let in_b = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IN_B)?;
    let in_c = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IN_C)?;
    let impulse_in = read_comp_ref(comp, edit_field_id::FORMULA_NODE_IMPULSE_IN)?;
    let impulse_in_slot_raw = read_u32(comp, edit_field_id::FORMULA_NODE_IMPULSE_IN_SLOT)?;
    if impulse_in_slot_raw > FORMULA_NODE_IMPULSE_IN_SLOT_MAX {
        return None;
    }
    let impulse_in_slot = impulse_in_slot_raw as u8;
    let source_entity = read_entity_ref(comp, edit_field_id::FORMULA_NODE_SOURCE_ENTITY)?;
    let source_field_id = read_u32(comp, edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID)?;
    if source_field_id > FORMULA_NODE_FIELD_ID_MAX {
        return None;
    }
    let target_entity = read_entity_ref(comp, edit_field_id::FORMULA_NODE_TARGET_ENTITY)?;
    let target_component = read_comp_ref(comp, edit_field_id::FORMULA_NODE_TARGET_COMPONENT)?;
    let target_field_id = read_u32(comp, edit_field_id::FORMULA_NODE_TARGET_FIELD_ID)?;
    if target_field_id > FORMULA_NODE_FIELD_ID_MAX {
        return None;
    }
    let const_value = FormulaValue::from_const_payload(
        value_type,
        const_f32x4,
        const_u32,
        source_entity,
        target_component,
    )?;

    Some(FormulaGraphNode {
        component_id: comp.id,
        owner_entity_id: comp.owner,
        root_entity_id,
        enabled: comp.enabled,
        name: slot_name.to_owned(),
        op,
        value_type,
        in_a,
        in_b,
        in_c,
        impulse_in,
        impulse_in_slot,
        source_entity,
        source_field_id,
        target_entity,
        target_component,
        target_field_id,
        field_channel,
        const_value,
    })
}

fn read_comp_ref(comp: &ComponentRecord, field_id: u32) -> Option<ComponentId> {
    match comp.property(field_id) {
        None => Some(0),
        Some(PropValue::ComponentRef(id)) => Some(*id),
        Some(_) => None,
    }
}

fn read_entity_ref(comp: &ComponentRecord, field_id: u32) -> Option<EntityId> {
    match comp.property(field_id) {
        None => Some(0),
        Some(PropValue::EntityRef(id)) => Some(*id),
        Some(_) => None,
    }
}

fn read_u32(comp: &ComponentRecord, field_id: u32) -> Option<u32> {
    match comp.property(field_id) {
        None => Some(0),
        Some(PropValue::U32(v)) => Some(*v),
        Some(_) => None,
    }
}
