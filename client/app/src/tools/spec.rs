//! Common Tools catalog, per-tool specification, and live entity identification (s-933).
//!
//! Guarantees:
//! - Defines [`CommonToolKind`] (initial variant: `DevTool`) and immutable [`CommonToolSpec`]
//!   metadata without allocating or hardcoding tool identity across callers.
//! - Provides deterministic entity identification ([`identify_common_tool_entity`]) and
//!   lowest-ID live tool lookup ([`find_live_common_tool_entity`]) over `SceneStore`.
//!
//! Non-guarantees:
//! - Additional Common Tools beyond `DevTool` (Shape / Material / Color / ProtoFlux).
//! - Protocol wire markers or persisted tool-shelf schemas.

use alchemy_shared_sim::SceneStore;

use super::dev_tool::{
    find_live_dev_tool_entity, is_live_dev_tool_entity, DEV_TOOL_COLOR_YELLOW,
    DEV_TOOL_EMISSIVE_YELLOW, DEV_TOOL_SLOT_NAME,
};

/// Resonite-style Common Tool kinds supported by the client (s-933).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommonToolKind {
    /// Yellow-cone Dev Tool (tip selection, Open Inspector, root Empty create · s-701 / s-720).
    DevTool,
}

/// Tool-specific Context Radial actions offered while a [`CommonToolKind`] is equipped (s-935).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommonToolContextAction {
    /// Create a root Empty entity (`CreateNode` parent=0 · s-720).
    NewEntity,
    /// Open Spatial Lens for the tool's selected target or Root (s-701).
    OpenInspector,
    /// Cycle 3D Gizmo manipulation mode (`Translate -> Rotate -> Scale` · s-935).
    GizmoMode,
}

/// Static specification for a [`CommonToolKind`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CommonToolSpec {
    /// Tool kind identifier.
    pub kind: CommonToolKind,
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

const DEV_TOOL_SPEC: CommonToolSpec = CommonToolSpec {
    kind: CommonToolKind::DevTool,
    slot_name: DEV_TOOL_SLOT_NAME,
    display_name: "Dev Tool",
    color_rgba: DEV_TOOL_COLOR_YELLOW,
    emissive_rgba: DEV_TOOL_EMISSIVE_YELLOW,
    context_actions: DEV_TOOL_CONTEXT_ACTIONS,
};

impl CommonToolKind {
    /// Static specification for this Common Tool kind.
    #[inline]
    pub const fn spec(self) -> &'static CommonToolSpec {
        match self {
            Self::DevTool => &DEV_TOOL_SPEC,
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

/// Identify which [`CommonToolKind`] a live `SceneStore` entity represents, if any.
pub fn identify_common_tool_entity(scene: &SceneStore, entity_id: u32) -> Option<CommonToolKind> {
    if is_live_dev_tool_entity(scene, entity_id) {
        Some(CommonToolKind::DevTool)
    } else {
        None
    }
}

/// Find the lowest-ID live entity in `scene` matching `kind`.
pub fn find_live_common_tool_entity(scene: &SceneStore, kind: CommonToolKind) -> Option<u32> {
    match kind {
        CommonToolKind::DevTool => find_live_dev_tool_entity(scene),
    }
}
