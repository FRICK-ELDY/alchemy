//! Common Tools catalog, per-tool specification, and live entity identification (s-933 / s-936 / s-1058).
//!
//! Guarantees:
//! - Defines [`CommonToolKind`] (`DevTool`, `FluxTool`) and immutable [`CommonToolSpec`]
//!   metadata without allocating or hardcoding tool identity across callers.
//! - Provides a single source of truth for entity identification ([`identify_common_tool_entity`],
//!   [`resolve_grabbed_common_tool`]) and lowest-ID live tool lookup
//!   ([`find_live_common_tool_entity`]) shared identically by Desktop and XR.
//! - Prefers explicit marker components (`ComponentKind::DevTool`, `ComponentKind::FluxTool`) so
//!   renamed tool Slots remain identifiable, fails closed when an attached marker is disabled, and
//!   preserves backward compatibility with legacy markerless `DevTool` prefabs.
//!
//! Non-guarantees:
//! - Additional Common Tools beyond `DevTool` and `FluxTool` (Shape / Material / Color).
//! - Protocol wire markers or persisted tool-shelf schemas.

use alchemy_shared_sim::{ComponentKind, SceneStore};

use super::dev_tool::{
    find_live_legacy_dev_tool_entity, is_legacy_dev_tool_entity, DEV_TOOL_COLOR_YELLOW,
    DEV_TOOL_EMISSIVE_YELLOW, DEV_TOOL_SLOT_NAME,
};
use super::flux_tool::{FLUX_TOOL_COLOR_CYAN, FLUX_TOOL_EMISSIVE_CYAN, FLUX_TOOL_SLOT_NAME};

/// Resonite-style Common Tool kinds supported by the client (s-933 / s-1058).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommonToolKind {
    /// Yellow-cone Dev Tool (tip selection, Open Inspector, root Empty create · s-701 / s-720).
    DevTool,
    /// Cyan-cone Flux Tool (spatial node selection, Node Browser, Pack/Unpack, Packing Root, Delete · s-1058).
    FluxTool,
}

/// Tool-specific Context Radial actions offered while a [`CommonToolKind`] is equipped (s-935 / s-1058).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommonToolContextAction {
    /// Create a root Empty entity (`CreateNode` parent=0 · s-720).
    NewEntity,
    /// Open Spatial Lens for the tool's selected target or Root (s-701).
    OpenInspector,
    /// Cycle 3D Gizmo manipulation mode (`Translate -> Rotate -> Scale` · s-935).
    GizmoMode,
    /// Open the Node Browser panel (Flux Tool · s-1058; panel UI in s-1059).
    OpenNodeBrowser,
    /// Toggle `FORMULA_ROOT_UNPACKED` on the active packing root or selected node's root (Flux Tool · s-1058).
    PackUnpack,
    /// Bind `packing_root_entity_id` to the selected node's `FormulaRoot` or entity (Flux Tool · s-1058).
    SetPackingRoot,
    /// Delete the selected spatial node via `DeleteNode` (Flux Tool · s-1058).
    DeleteNode,
}

/// Static specification for a [`CommonToolKind`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CommonToolSpec {
    /// Tool kind identifier.
    pub kind: CommonToolKind,
    /// Marker component kind attached to live Slots of this tool (s-936).
    pub marker_component: ComponentKind,
    /// Canonical `NODE_NAME` for the tool's live Slot in `SceneStore`.
    pub slot_name: &'static str,
    /// Human-readable label for logs, HUD, and Context Radial.
    pub display_name: &'static str,
    /// Primary albedo RGBA color for the tool visual.
    pub color_rgba: [f32; 4],
    /// Emissive RGBA tint for legibility in dark rooms.
    pub emissive_rgba: [f32; 4],
    /// Tool-specific Context Radial actions exposed while this tool is equipped (s-935).
    pub context_actions: &'static [CommonToolContextAction],
}

const DEV_TOOL_CONTEXT_ACTIONS: &[CommonToolContextAction] = &[
    CommonToolContextAction::NewEntity,
    CommonToolContextAction::OpenInspector,
    CommonToolContextAction::GizmoMode,
];

const FLUX_TOOL_CONTEXT_ACTIONS: &[CommonToolContextAction] = &[
    CommonToolContextAction::OpenNodeBrowser,
    CommonToolContextAction::PackUnpack,
    CommonToolContextAction::SetPackingRoot,
    CommonToolContextAction::DeleteNode,
];

const DEV_TOOL_SPEC: CommonToolSpec = CommonToolSpec {
    kind: CommonToolKind::DevTool,
    marker_component: ComponentKind::DevTool,
    slot_name: DEV_TOOL_SLOT_NAME,
    display_name: "Dev Tool",
    color_rgba: DEV_TOOL_COLOR_YELLOW,
    emissive_rgba: DEV_TOOL_EMISSIVE_YELLOW,
    context_actions: DEV_TOOL_CONTEXT_ACTIONS,
};

const FLUX_TOOL_SPEC: CommonToolSpec = CommonToolSpec {
    kind: CommonToolKind::FluxTool,
    marker_component: ComponentKind::FluxTool,
    slot_name: FLUX_TOOL_SLOT_NAME,
    display_name: "Flux Tool",
    color_rgba: FLUX_TOOL_COLOR_CYAN,
    emissive_rgba: FLUX_TOOL_EMISSIVE_CYAN,
    context_actions: FLUX_TOOL_CONTEXT_ACTIONS,
};

impl CommonToolKind {
    /// Static specification for this Common Tool kind.
    #[inline]
    pub const fn spec(self) -> &'static CommonToolSpec {
        match self {
            Self::DevTool => &DEV_TOOL_SPEC,
            Self::FluxTool => &FLUX_TOOL_SPEC,
        }
    }

    /// Human-readable tool name (shortcut for `self.spec().display_name`).
    #[inline]
    pub const fn display_name(self) -> &'static str {
        self.spec().display_name
    }

    /// Tool-specific Context Radial actions exposed while this tool is equipped (s-935).
    #[inline]
    pub const fn context_actions(self) -> &'static [CommonToolContextAction] {
        self.spec().context_actions
    }
}

/// Identify which [`CommonToolKind`] a live `SceneStore` entity represents, if any (s-936).
///
/// Resolution order (single helper shared by Desktop and XR):
/// 1. Non-live entities fail closed (`None`).
/// 2. If a Common Tool marker component (e.g. [`ComponentKind::DevTool`]) is attached to the
///    entity, its enabled state is authoritative: an enabled marker identifies the tool even when
///    the Slot has been renamed, whereas a disabled marker fails closed (`None`) without falling
///    back to legacy name matching.
/// 3. If no marker component is attached, falls back to legacy `DevTool` prefab identification
///    (`NODE_NAME == "DevTool"` + enabled `ConeMesh` / `ConeCollider` / `MeshRenderer`).
pub fn identify_common_tool_entity(scene: &SceneStore, entity_id: u32) -> Option<CommonToolKind> {
    if !scene.is_live(entity_id) {
        return None;
    }
    let mut saw_tool_marker = false;
    for comp in scene.entity_components(entity_id) {
        if !comp.attached {
            continue;
        }
        let marker_kind = match comp.kind {
            ComponentKind::DevTool => Some(CommonToolKind::DevTool),
            ComponentKind::FluxTool => Some(CommonToolKind::FluxTool),
            _ => None,
        };
        if let Some(kind) = marker_kind {
            saw_tool_marker = true;
            if comp.enabled {
                return Some(kind);
            }
        }
    }
    if saw_tool_marker {
        return None;
    }
    if is_legacy_dev_tool_entity(scene, entity_id) {
        Some(CommonToolKind::DevTool)
    } else {
        None
    }
}

/// Resolve the [`CommonToolKind`] of an optionally grabbed entity ID (single helper shared by
/// Desktop and XR Context Radial · s-935 / s-936).
#[inline]
pub fn resolve_grabbed_common_tool(
    scene: &SceneStore,
    held_entity_id: Option<u32>,
) -> Option<CommonToolKind> {
    let eid = held_entity_id?;
    identify_common_tool_entity(scene, eid)
}

/// Find the lowest-ID live entity in `scene` matching `kind` (marker-first + legacy fallback · s-936).
pub fn find_live_common_tool_entity(scene: &SceneStore, kind: CommonToolKind) -> Option<u32> {
    let mut best: Option<u32> = None;
    for &cid in scene.component_ids_of_kind(kind.spec().marker_component) {
        let Some(comp) = scene.component(cid) else {
            continue;
        };
        if !comp.attached || !comp.enabled {
            continue;
        }
        let eid = comp.owner;
        if best.is_some_and(|prev| eid >= prev) {
            continue;
        }
        if identify_common_tool_entity(scene, eid) == Some(kind) {
            best = Some(eid);
        }
    }
    let legacy = match kind {
        CommonToolKind::DevTool => find_live_legacy_dev_tool_entity(scene, best),
        CommonToolKind::FluxTool => None,
    };
    legacy.or(best)
}
