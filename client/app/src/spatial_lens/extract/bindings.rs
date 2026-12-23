//! Spatial Lens binding IDs, property schemas, attach-browser helpers, and world TRS queries.
//!
//! Guarantees: stable `binding_id` encoding/decoding shared between layout emission and hit
//! dispatch, plus read-only world pose/TRS extraction from `EpochViewState`.
//! Non-guarantees: mutable UI state or GPU primitive packing.

use std::sync::{Arc, OnceLock};

use alchemy_shared_sim::{CategoryPathChildren, MAX_CATEGORY_PATH_SUBCATEGORIES};

use super::super::binding::{
    action_binding, comp_field_binding, comp_header_binding, decode_attach_category_slot,
    decode_attach_kind_disc, encode_hierarchy_binding, encode_hierarchy_collapse_binding,
    slot_attr_binding, ACTION_ATTACH_BROWSER_BACK, ACTION_ATTACH_MENU_BG, ACTION_CLEAR_HIERARCHY,
    ACTION_CLEAR_SELECTION, ACTION_CLOSE_PANEL, ACTION_CREATE_BOX, ACTION_CREATE_CHILD_ENTITY,
    ACTION_CREATE_EMPTY, ACTION_CREATE_LIGHT, ACTION_CREATE_PARENT_ENTITY, ACTION_CREATE_SPHERE,
    ACTION_DELETE_NODE, ACTION_FORMULA_APPLY, ACTION_FORMULA_COMPLETION_TRIGGER,
    ACTION_FORMULA_REVERT, ACTION_FORMULA_SCROLL_DOWN, ACTION_FORMULA_SCROLL_LEFT,
    ACTION_FORMULA_SCROLL_RIGHT, ACTION_FORMULA_SCROLL_UP, ACTION_FORMULA_TEXT_FOCUS,
    ACTION_FORMULA_TOGGLE_DETACH, ACTION_FORMULA_TOGGLE_UNPACK, ACTION_GIZMO_ROTATE,
    ACTION_GIZMO_SCALE, ACTION_GIZMO_SNAP, ACTION_GIZMO_SPACE, ACTION_GIZMO_TRANSLATE,
    ACTION_HIERARCHY_FILTER, ACTION_MULTI_DELETE, ACTION_MULTI_DUPLICATE,
    ACTION_MULTI_SELECT_TOGGLE, ACTION_OPEN_ROOT, ACTION_REPARENT_MODE, ACTION_REPARENT_ROOT,
    ACTION_SAVE_PREFAB, ACTION_TOGGLE_ATTACH_MENU, COMP_HEADER_COLLAPSE, COMP_HEADER_REMOVE,
    SLOT_ATTR_ACTIVE, SLOT_ATTR_NAME, SLOT_ATTR_POS, SLOT_ATTR_READY, SLOT_ATTR_ROT,
    SLOT_ATTR_SCALE,
};
use super::super::property_schema::{decode_schema_edit_field, PropertyDescriptor, PropertyKind};
use crate::sync::epoch_view::EpochViewState;

/// Binding id layout: structured bit layout from [`super::super::binding`] (S3 · §7.2).
pub fn hierarchy_binding(row_id: u32) -> u32 {
    encode_hierarchy_binding(row_id)
}

pub fn decode_hierarchy_binding(binding: u32) -> Option<u32> {
    super::super::binding::decode_hierarchy_binding(binding)
}

/// Binding id for a Hierarchy node collapse chevron toggle (s-904).
pub fn hierarchy_collapse_binding(row_id: u32) -> u32 {
    encode_hierarchy_collapse_binding(row_id)
}

/// Decode a Hierarchy node collapse chevron toggle `binding_id` back to its `0`-based visible row index (s-904).
pub fn decode_hierarchy_collapse_binding(binding: u32) -> Option<u32> {
    super::super::binding::decode_hierarchy_collapse_binding(binding)
}

pub const INSPECT_FIELD_POS_X: u32 = slot_attr_binding(SLOT_ATTR_POS, 0);
pub const INSPECT_FIELD_POS_Y: u32 = slot_attr_binding(SLOT_ATTR_POS, 1);
pub const INSPECT_FIELD_POS_Z: u32 = slot_attr_binding(SLOT_ATTR_POS, 2);
pub const INSPECT_FIELD_READY: u32 = slot_attr_binding(SLOT_ATTR_READY, 0);

/// Basic slot property bindings (structured S3 · §7.2).
pub const INSPECT_FIELD_NAME: u32 = slot_attr_binding(SLOT_ATTR_NAME, 0);
pub const INSPECT_FIELD_ACTIVE: u32 = slot_attr_binding(SLOT_ATTR_ACTIVE, 0);
pub const INSPECT_FIELD_ROT_X: u32 = slot_attr_binding(SLOT_ATTR_ROT, 0);
#[allow(dead_code)] // P2-2: 未結線 — Inspector shows Rot X only; Y/Z axes reserved
pub const INSPECT_FIELD_ROT_Y: u32 = slot_attr_binding(SLOT_ATTR_ROT, 1);
#[allow(dead_code)] // P2-2: 未結線 — Inspector shows Rot X only; Y/Z axes reserved
pub const INSPECT_FIELD_ROT_Z: u32 = slot_attr_binding(SLOT_ATTR_ROT, 2);
pub const INSPECT_FIELD_SCALE_X: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 0);
#[allow(dead_code)] // P2-2: 未結線 — Inspector shows Scale X only; Y/Z axes reserved
pub const INSPECT_FIELD_SCALE_Y: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 1);
#[allow(dead_code)] // P2-2: 未結線 — Inspector shows Scale X only; Y/Z axes reserved
pub const INSPECT_FIELD_SCALE_Z: u32 = slot_attr_binding(SLOT_ATTR_SCALE, 2);

/// Panel / pane chrome action bindings (structured S3 · §7.2).
pub const INSPECT_ACTION_CLOSE_PANEL: u32 = action_binding(ACTION_CLOSE_PANEL);
pub const INSPECT_ACTION_CLEAR_HIERARCHY: u32 = action_binding(ACTION_CLEAR_HIERARCHY);
pub const INSPECT_ACTION_OPEN_ROOT: u32 = action_binding(ACTION_OPEN_ROOT);
pub const INSPECT_ACTION_HIERARCHY_FILTER: u32 = action_binding(ACTION_HIERARCHY_FILTER);
pub const INSPECT_ACTION_CLEAR_SELECTION: u32 = action_binding(ACTION_CLEAR_SELECTION);
pub const INSPECT_ACTION_TOGGLE_ATTACH_MENU: u32 = action_binding(ACTION_TOGGLE_ATTACH_MENU);
pub const INSPECT_ACTION_ATTACH_BROWSER_BACK: u32 = action_binding(ACTION_ATTACH_BROWSER_BACK);
/// Attach popup background (non-zero so clicks do not fall through to controls behind it).
pub const INSPECT_ACTION_ATTACH_MENU_BG: u32 = action_binding(ACTION_ATTACH_MENU_BG);

pub(super) fn attach_component_footer_label() -> Arc<str> {
    static LABEL: OnceLock<Arc<str>> = OnceLock::new();
    LABEL
        .get_or_init(|| Arc::from("コンポーネントを追加"))
        .clone()
}

pub(super) fn attach_browser_back_label() -> Arc<str> {
    static LABEL: OnceLock<Arc<str>> = OnceLock::new();
    LABEL.get_or_init(|| Arc::from("← 戻る")).clone()
}

pub(super) fn create_child_entity_label() -> Arc<str> {
    static LABEL: OnceLock<Arc<str>> = OnceLock::new();
    LABEL
        .get_or_init(|| Arc::from("子にエンティティを作成"))
        .clone()
}

pub(super) fn create_parent_entity_label() -> Arc<str> {
    static LABEL: OnceLock<Arc<str>> = OnceLock::new();
    LABEL
        .get_or_init(|| Arc::from("親にエンティティを作成"))
        .clone()
}

/// Format display-only breadcrumb string for the current `category_path` prefix (s-771).
///
/// Called only on path change (cached on `SpatialLensState` as `Arc<str>` to keep packing
/// allocation-free).
pub(super) fn attach_browser_breadcrumb_text(path: &[&str]) -> Arc<str> {
    if path.is_empty() {
        static EMPTY: OnceLock<Arc<str>> = OnceLock::new();
        return EMPTY.get_or_init(|| Arc::from("")).clone();
    }
    Arc::from(path.join(" > "))
}

/// Direct subcategories capped to the 4-bit `sub_slot` capacity
/// ([`MAX_CATEGORY_PATH_SUBCATEGORIES`] = 16 · s-771).
#[inline]
pub(super) fn attach_browser_subcategories_capped(
    entries: &CategoryPathChildren,
) -> &[&'static str] {
    let n = entries
        .subcategories
        .len()
        .min(MAX_CATEGORY_PATH_SUBCATEGORIES);
    &entries.subcategories[..n]
}

/// True when `binding` belongs to the open attach browser (keep menu open · s-716 / s-771).
pub(super) fn is_attach_browser_binding(binding: u32) -> bool {
    binding == INSPECT_ACTION_TOGGLE_ATTACH_MENU
        || binding == INSPECT_ACTION_ATTACH_MENU_BG
        || binding == INSPECT_ACTION_ATTACH_BROWSER_BACK
        || decode_attach_category_slot(binding).is_some()
        || decode_attach_kind_disc(binding).is_some()
}

/// Node CRUD & subtree Prefab action bindings (S13).
pub const INSPECT_ACTION_CREATE_EMPTY: u32 = action_binding(ACTION_CREATE_EMPTY);
pub const INSPECT_ACTION_CREATE_BOX: u32 = action_binding(ACTION_CREATE_BOX);
pub const INSPECT_ACTION_CREATE_SPHERE: u32 = action_binding(ACTION_CREATE_SPHERE);
pub const INSPECT_ACTION_CREATE_LIGHT: u32 = action_binding(ACTION_CREATE_LIGHT);
pub const INSPECT_ACTION_CREATE_CHILD_ENTITY: u32 = action_binding(ACTION_CREATE_CHILD_ENTITY);
pub const INSPECT_ACTION_CREATE_PARENT_ENTITY: u32 = action_binding(ACTION_CREATE_PARENT_ENTITY);
pub const INSPECT_ACTION_DELETE_NODE: u32 = action_binding(ACTION_DELETE_NODE);
pub const INSPECT_ACTION_REPARENT_MODE: u32 = action_binding(ACTION_REPARENT_MODE);
pub const INSPECT_ACTION_REPARENT_ROOT: u32 = action_binding(ACTION_REPARENT_ROOT);
pub const INSPECT_ACTION_SAVE_PREFAB: u32 = action_binding(ACTION_SAVE_PREFAB);
/// 3D Gizmo & multi-selection direct manipulation action bindings (S14).
pub const INSPECT_ACTION_GIZMO_TRANSLATE: u32 = action_binding(ACTION_GIZMO_TRANSLATE);
pub const INSPECT_ACTION_GIZMO_ROTATE: u32 = action_binding(ACTION_GIZMO_ROTATE);
pub const INSPECT_ACTION_GIZMO_SCALE: u32 = action_binding(ACTION_GIZMO_SCALE);
pub const INSPECT_ACTION_GIZMO_SPACE: u32 = action_binding(ACTION_GIZMO_SPACE);
pub const INSPECT_ACTION_GIZMO_SNAP: u32 = action_binding(ACTION_GIZMO_SNAP);
pub const INSPECT_ACTION_MULTI_SELECT_TOGGLE: u32 = action_binding(ACTION_MULTI_SELECT_TOGGLE);
pub const INSPECT_ACTION_MULTI_DUPLICATE: u32 = action_binding(ACTION_MULTI_DUPLICATE);
pub const INSPECT_ACTION_MULTI_DELETE: u32 = action_binding(ACTION_MULTI_DELETE);
/// Formula DSL text surface actions (s-912 / s-1061).
pub const INSPECT_ACTION_FORMULA_TEXT_FOCUS: u32 = action_binding(ACTION_FORMULA_TEXT_FOCUS);
pub const INSPECT_ACTION_FORMULA_APPLY: u32 = action_binding(ACTION_FORMULA_APPLY);
pub const INSPECT_ACTION_FORMULA_REVERT: u32 = action_binding(ACTION_FORMULA_REVERT);
pub const INSPECT_ACTION_FORMULA_TOGGLE_UNPACK: u32 = action_binding(ACTION_FORMULA_TOGGLE_UNPACK);
pub const INSPECT_ACTION_FORMULA_TOGGLE_DETACH: u32 = action_binding(ACTION_FORMULA_TOGGLE_DETACH);
pub const INSPECT_ACTION_FORMULA_SCROLL_UP: u32 = action_binding(ACTION_FORMULA_SCROLL_UP);
pub const INSPECT_ACTION_FORMULA_SCROLL_DOWN: u32 = action_binding(ACTION_FORMULA_SCROLL_DOWN);
pub const INSPECT_ACTION_FORMULA_SCROLL_LEFT: u32 = action_binding(ACTION_FORMULA_SCROLL_LEFT);
pub const INSPECT_ACTION_FORMULA_SCROLL_RIGHT: u32 = action_binding(ACTION_FORMULA_SCROLL_RIGHT);
pub const INSPECT_ACTION_FORMULA_COMPLETION_TRIGGER: u32 =
    action_binding(ACTION_FORMULA_COMPLETION_TRIGGER);

pub(super) const MAX_COMPONENT_BINDINGS: u32 = 4096;

#[inline]
pub fn comp_toggle_binding(idx: usize) -> u32 {
    comp_header_binding(
        (idx as u32).min(MAX_COMPONENT_BINDINGS - 1) as u16,
        COMP_HEADER_COLLAPSE,
    )
}

#[inline]
pub fn comp_remove_binding(idx: usize) -> u32 {
    comp_header_binding(
        (idx as u32).min(MAX_COMPONENT_BINDINGS - 1) as u16,
        COMP_HEADER_REMOVE,
    )
}

/// Meters of world translation per Lens UV pixel while scrubbing (x00f2).
pub const INSPECTOR_SCRUB_M_PER_PX: f64 = 0.01;

/// UV px dead-zone for secondary-axis (Δv) dirty; primary uses only `f64::EPSILON` (x00f4).
pub const INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX: f64 = 2.0;

/// Built-in Transform Position schema descriptor (R0-3).
pub(super) const TRANSFORM_POS_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_POS_X,
    label: "Position",
    kind: PropertyKind::Vec3 {
        decimals: 3,
        axis_labels: ["X", "Y", "Z"],
    },
    edit_field_ids: &[
        alchemy_protocol::edit_field_id::POS_X,
        alchemy_protocol::edit_field_id::POS_Y,
        alchemy_protocol::edit_field_id::POS_Z,
    ],
};

/// Built-in Transform Rotation schema descriptor (local in I-1).
pub(super) const TRANSFORM_ROT_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_ROT_X,
    label: "Rotation",
    kind: PropertyKind::Vec3 {
        decimals: 1,
        axis_labels: ["X", "Y", "Z"],
    },
    edit_field_ids: &[],
};

/// Built-in Transform Scale schema descriptor (local in I-1).
pub(super) const TRANSFORM_SCALE_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_SCALE_X,
    label: "Scale",
    kind: PropertyKind::Vec3 {
        decimals: 2,
        axis_labels: ["X", "Y", "Z"],
    },
    edit_field_ids: &[],
};

/// Built-in Active toggle schema descriptor (local in I-1).
pub(super) const SLOT_ACTIVE_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_ACTIVE,
    label: "Active",
    kind: PropertyKind::Bool,
    edit_field_ids: &[],
};

/// Built-in Transform Readiness schema descriptor (read-only; R0-3).
pub(super) const TRANSFORM_READY_DESC: PropertyDescriptor = PropertyDescriptor {
    binding_base: INSPECT_FIELD_READY,
    label: "Ready",
    kind: PropertyKind::Float {
        decimals: 0,
        min: 0.0,
        max: f64::MAX,
    },
    edit_field_ids: &[],
};

pub(super) const TRANSFORM_SCHEMA: &[PropertyDescriptor] =
    &[TRANSFORM_POS_DESC, TRANSFORM_READY_DESC];

/// Inspector binding IDs for Material component properties (R1-4; MSB `0x8000_0000` set).
pub const INSPECT_FIELD_MAT_SHADER: u32 = comp_field_binding(0, 0, 0);
pub const INSPECT_FIELD_MAT_METALLIC: u32 = comp_field_binding(0, 1, 0);
pub const INSPECT_FIELD_MAT_ROUGHNESS: u32 = comp_field_binding(0, 2, 0);
pub const INSPECT_FIELD_MAT_EMISSIVE: u32 = comp_field_binding(0, 3, 0);

/// Built-in Material component schema descriptors (R1-4).
pub const MATERIAL_SCHEMA: &[PropertyDescriptor] = &[
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_SHADER,
        label: "Shader",
        kind: PropertyKind::Enum {
            variants: &["PBS", "Toon"],
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_SHADER],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_METALLIC,
        label: "Metallic",
        kind: PropertyKind::Float {
            decimals: 2,
            min: 0.0,
            max: 1.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_METALLIC],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_ROUGHNESS,
        label: "Roughness",
        kind: PropertyKind::Float {
            decimals: 2,
            min: 0.04,
            max: 1.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::MATERIAL_ROUGHNESS],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_MAT_EMISSIVE,
        label: "Emissive",
        kind: PropertyKind::Color,
        edit_field_ids: &[
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
            alchemy_protocol::edit_field_id::MATERIAL_EMISSIVE_RGBA,
        ],
    },
];

/// Inspector binding IDs for Light component properties (R1-4; MSB `0x8000_0000` set).
pub const INSPECT_FIELD_LIGHT_KIND: u32 = comp_field_binding(1, 0, 0);
pub const INSPECT_FIELD_LIGHT_RANGE: u32 = comp_field_binding(1, 1, 0);
pub const INSPECT_FIELD_LIGHT_COLOR: u32 = comp_field_binding(1, 2, 0);

/// Built-in Light component schema descriptors (R1-4).
pub const LIGHT_SCHEMA: &[PropertyDescriptor] = &[
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_KIND,
        label: "Light",
        kind: PropertyKind::Enum {
            variants: &["None", "Dir", "Point", "Spot"],
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::LIGHT_KIND],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_RANGE,
        label: "Range",
        kind: PropertyKind::Float {
            decimals: 2,
            min: 0.1,
            max: 500.0,
        },
        edit_field_ids: &[alchemy_protocol::edit_field_id::LIGHT_RANGE],
    },
    PropertyDescriptor {
        binding_base: INSPECT_FIELD_LIGHT_COLOR,
        label: "Color",
        kind: PropertyKind::Color,
        edit_field_ids: &[
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
            alchemy_protocol::edit_field_id::LIGHT_COLOR_RGBA,
        ],
    },
];

/// Map Inspector binding → `edit_field_id::POS_*` (readiness is not editable).
pub fn decode_inspector_pos_binding(binding: u32) -> Option<u32> {
    decode_schema_edit_field(TRANSFORM_SCHEMA, binding)
}

/// Map any Inspector binding (Transform / Material / Light) → wire `edit_field_id::*` (R1-4).
#[allow(dead_code)] // P2-2: 公開API — schema decode helper; click path uses decode_inspector_binding
pub fn decode_inspector_field_binding(binding: u32) -> Option<u32> {
    decode_schema_edit_field(TRANSFORM_SCHEMA, binding)
        .or_else(|| decode_schema_edit_field(MATERIAL_SCHEMA, binding))
        .or_else(|| decode_schema_edit_field(LIGHT_SCHEMA, binding))
}

/// Axis index 0..2 for an Inspector POS binding.
pub fn inspector_pos_axis(binding: u32) -> Option<usize> {
    match binding {
        INSPECT_FIELD_POS_X => Some(0),
        INSPECT_FIELD_POS_Y => Some(1),
        INSPECT_FIELD_POS_Z => Some(2),
        _ => None,
    }
}

/// Cyclic next axis for 2D scrub secondary (Δv): X→Y, Y→Z, Z→X (x00f4).
#[inline]
pub fn inspector_secondary_axis(primary: usize) -> usize {
    (primary + 1) % 3
}

/// Wire `edit_field_id::POS_*` for axis 0..2.
#[inline]
pub fn pos_field_id_for_axis(axis: usize) -> Option<u32> {
    match axis {
        0 => Some(alchemy_protocol::edit_field_id::POS_X),
        1 => Some(alchemy_protocol::edit_field_id::POS_Y),
        2 => Some(alchemy_protocol::edit_field_id::POS_Z),
        _ => None,
    }
}

/// World XYZ on Curr for `row` (one Curr load; all finite).
pub fn world_pos_xyz(epoch: &EpochViewState, row: u32) -> Option<[f64; 3]> {
    let curr = epoch.snapshots.load_curr();
    let xf = curr.world_transforms.get(row as usize)?;
    let p = xf.position;
    (p[0].is_finite() && p[1].is_finite() && p[2].is_finite()).then_some(p)
}

/// World XYZ (`f64`) on Curr for live wire `entity_id` (skips tombstones; all finite · #565).
pub fn world_pos_xyz_for_entity(epoch: &EpochViewState, entity_id: u32) -> Option<[f64; 3]> {
    if entity_id == 0 {
        return None;
    }
    let curr = epoch.snapshots.load_curr();
    let row = curr
        .owner_scope
        .iter()
        .enumerate()
        .find(|&(idx, &eid)| {
            eid == entity_id
                && curr
                    .readiness
                    .get(idx)
                    .is_some_and(|r| !r.contains(alchemy_shared_sim::ReadinessMask::TOMBSTONE))
        })
        .map(|(idx, _)| idx)?;
    let xf = curr.world_transforms.get(row)?;
    let p = xf.position;
    (p[0].is_finite() && p[1].is_finite() && p[2].is_finite()).then_some(p)
}

/// World TRS (`pos`, `rot`, `scale`) on Curr for multiple live wire `entity_ids` in one snapshot pass (S14).
///
/// Preserves the caller's exact `entity_ids` order so the primary selection stays at index `0`
/// (determining the `GizmoSpace::Local` reference frame).
pub fn world_trs_for_entities(
    epoch: &EpochViewState,
    entity_ids: &[u32],
) -> Vec<alchemy_client_core::gizmo::GizmoTargetPose> {
    if entity_ids.is_empty() {
        return Vec::new();
    }
    let curr = epoch.snapshots.load_curr();
    let mut slots: Vec<Option<alchemy_client_core::gizmo::GizmoTargetPose>> =
        vec![None; entity_ids.len()];
    let mut remaining = entity_ids.len();
    for (idx, &eid) in curr.owner_scope.iter().enumerate() {
        if eid == 0 {
            continue;
        }
        let Some(pos) = entity_ids.iter().position(|&id| id == eid) else {
            continue;
        };
        if slots[pos].is_some() {
            continue;
        }
        if curr
            .readiness
            .get(idx)
            .is_none_or(|r| r.contains(alchemy_shared_sim::ReadinessMask::TOMBSTONE))
        {
            continue;
        }
        let Some(xf) = curr.world_transforms.get(idx) else {
            continue;
        };
        let p = xf.position;
        let q = xf.rotation;
        let s = xf.scale;
        if !p.iter().all(|v| v.is_finite())
            || !q.iter().all(|v| v.is_finite())
            || !s.iter().all(|v| v.is_finite() && *v > 0.0)
        {
            continue;
        }
        slots[pos] = Some(alchemy_client_core::gizmo::GizmoTargetPose {
            entity_id: eid,
            pos: p,
            rot: q,
            scale: s,
        });
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
    slots.into_iter().flatten().collect()
}

pub(super) fn multi_dup_label(count: usize) -> &'static str {
    const TABLE: [&str; 33] = [
        "Dup(0)", "Dup(1)", "Dup(2)", "Dup(3)", "Dup(4)", "Dup(5)", "Dup(6)", "Dup(7)", "Dup(8)",
        "Dup(9)", "Dup(10)", "Dup(11)", "Dup(12)", "Dup(13)", "Dup(14)", "Dup(15)", "Dup(16)",
        "Dup(17)", "Dup(18)", "Dup(19)", "Dup(20)", "Dup(21)", "Dup(22)", "Dup(23)", "Dup(24)",
        "Dup(25)", "Dup(26)", "Dup(27)", "Dup(28)", "Dup(29)", "Dup(30)", "Dup(31)", "Dup(32)",
    ];
    TABLE.get(count).copied().unwrap_or("Dup(32+)")
}

pub(super) fn multi_del_label(count: usize) -> &'static str {
    const TABLE: [&str; 33] = [
        "Del(0)", "Del(1)", "Del(2)", "Del(3)", "Del(4)", "Del(5)", "Del(6)", "Del(7)", "Del(8)",
        "Del(9)", "Del(10)", "Del(11)", "Del(12)", "Del(13)", "Del(14)", "Del(15)", "Del(16)",
        "Del(17)", "Del(18)", "Del(19)", "Del(20)", "Del(21)", "Del(22)", "Del(23)", "Del(24)",
        "Del(25)", "Del(26)", "Del(27)", "Del(28)", "Del(29)", "Del(30)", "Del(31)", "Del(32)",
    ];
    TABLE.get(count).copied().unwrap_or("Del(32+)")
}
