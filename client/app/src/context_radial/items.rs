//! Context radial item list composition and Gizmo mode helpers (s-935 / s-1058).
//!
//! Guarantees:
//! - Deterministically composes radial sectors from grab state, Undo/Redo availability,
//!   Common Tools equip/grab state (`DevTool` / `FluxTool`), and 3D Gizmo mode.
//! - Avoids duplicate Inspector sectors when an equipped tool provides `OpenInspector`.
//! - Exposes `FluxTool` actions (`OpenNodeBrowser`, `PackUnpack`, `SetPackingRoot`, `DeleteNode`)
//!   exclusively while `CommonToolKind::FluxTool` is equipped.
//!
//! Non-guarantees:
//! - Polar hit-testing or board lifecycle (owned by [`super::state`]).

use alchemy_client_core::gizmo::GizmoMode;

use crate::tools::{CommonToolContextAction, CommonToolKind};

use super::state::{ContextItem, ContextItemId};

/// Advance the 3D Gizmo manipulation mode in Resonite order (`Translate -> Rotate -> Scale`).
#[must_use]
pub const fn cycle_gizmo_mode(mode: GizmoMode) -> GizmoMode {
    match mode {
        GizmoMode::Translate => GizmoMode::Rotate,
        GizmoMode::Rotate => GizmoMode::Scale,
        GizmoMode::Scale => GizmoMode::Translate,
    }
}

/// ASCII Tier-1 Context Radial label showing the active 3D Gizmo manipulation mode (s-935).
#[must_use]
pub const fn gizmo_mode_radial_label(mode: GizmoMode) -> &'static str {
    match mode {
        GizmoMode::Translate => "Gizmo: Move",
        GizmoMode::Rotate => "Gizmo: Rotate",
        GizmoMode::Scale => "Gizmo: Scale",
    }
}

/// Inputs for building the Context Radial item list (s-935 / s-1058).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextRadialItemsInput {
    /// `Some(enabled)` while grabbing an entity; `None` hides `Save`.
    pub grab_save_enabled: Option<bool>,
    /// `Some(enabled)` while grabbing an entity; `None` hides `Duplicate`.
    pub grab_duplicate_enabled: Option<bool>,
    /// Whether collaborative Undo is available.
    pub can_undo: bool,
    /// Whether collaborative Redo is available.
    pub can_redo: bool,
    /// Whether Resonite-style user-scale mode is currently active.
    pub scale_mode: bool,
    /// Whether Dev Tool `New Entity` is allowed (Live + Zenoh + edit permission).
    pub create_entity_enabled: bool,
    /// Currently equipped Common Tool, if any.
    pub equipped_tool: Option<CommonToolKind>,
    /// Common Tool kind identified on the currently grabbed entity, if any.
    pub grabbed_tool: Option<CommonToolKind>,
    /// Active 3D Gizmo mode on `SpatialLensState`.
    pub gizmo_mode: GizmoMode,
    /// Whether Flux Tool scene-editing actions (`PackUnpack` / `DeleteNode`) are permitted
    /// (Live + edit permission · s-1058).
    pub flux_can_edit: bool,
    /// Whether a live `FormulaRoot` target is available for `PackUnpack` (s-1058).
    pub flux_has_pack_target: bool,
    /// Whether a candidate entity/node is selected to bind as Packing Root (s-1058).
    pub flux_can_set_packing_root: bool,
    /// Whether a live spatial node is currently selected for `DeleteNode` (s-1058).
    pub flux_has_selected_node: bool,
}

/// Build context radial items from grab state, collaborative Undo / Redo, and Common Tools state (s-935 / s-1058).
///
/// - **Unequipped (normal)**: `Undo`, `Redo`, `Inspector`, `Scale` (+ `Save` / `Duplicate` if grabbing).
/// - **Unequipped + grabbing a Common Tool entity**: adds `ToolEquip` (`"Equip"`).
/// - **Common Tool equipped**: adds `ToolUnequip` (`"Unequip"`) plus each tool-specific action from
///   [`CommonToolKind::context_actions`] (for `DevTool`: `New Entity`, `Open Inspector`, `GizmoMode`;
///   for `FluxTool`: `Node Browser`, `Pack / Unpack`, `Set Pack Root`, `Delete Node`).
///   When the equipped tool provides `OpenInspector`, the generic `Inspector` entry is omitted to
///   avoid duplicate inspector sectors.
pub fn build_items_with_history(input: ContextRadialItemsInput) -> Vec<ContextItem> {
    let mut items = Vec::with_capacity(12);
    if let Some(save_enabled) = input.grab_save_enabled {
        items.push(ContextItem {
            id: ContextItemId::Save,
            label: "Save",
            enabled: save_enabled,
            close_on_press: false,
        });
    }
    if let Some(dup_enabled) = input.grab_duplicate_enabled {
        items.push(ContextItem {
            id: ContextItemId::Duplicate,
            label: "Duplicate",
            enabled: dup_enabled,
            close_on_press: true,
        });
    }

    let mut has_tool_inspector = false;
    if let Some(tool_kind) = input.equipped_tool {
        items.push(ContextItem {
            id: ContextItemId::ToolUnequip,
            label: "Unequip",
            enabled: true,
            close_on_press: true,
        });
        for &action in tool_kind.context_actions() {
            match action {
                CommonToolContextAction::NewEntity => items.push(ContextItem {
                    id: ContextItemId::CreateEntity,
                    // ASCII radial Tier-1; Japanese copy lives on Inspector Shared labels (s-717 / s-720).
                    label: "New Entity",
                    enabled: input.create_entity_enabled,
                    close_on_press: true,
                }),
                CommonToolContextAction::OpenInspector => {
                    has_tool_inspector = true;
                    items.push(ContextItem {
                        id: ContextItemId::Inspector,
                        label: "Open Inspector",
                        enabled: true,
                        close_on_press: true,
                    });
                }
                CommonToolContextAction::GizmoMode => items.push(ContextItem {
                    id: ContextItemId::GizmoMode,
                    label: gizmo_mode_radial_label(input.gizmo_mode),
                    enabled: true,
                    close_on_press: false,
                }),
                CommonToolContextAction::OpenNodeBrowser => items.push(ContextItem {
                    id: ContextItemId::OpenNodeBrowser,
                    label: "Node Browser",
                    enabled: true,
                    close_on_press: true,
                }),
                CommonToolContextAction::PackUnpack => items.push(ContextItem {
                    id: ContextItemId::PackUnpack,
                    label: "Pack / Unpack",
                    enabled: input.flux_can_edit && input.flux_has_pack_target,
                    close_on_press: false,
                }),
                CommonToolContextAction::SetPackingRoot => items.push(ContextItem {
                    id: ContextItemId::SetPackingRoot,
                    label: "Set Pack Root",
                    enabled: input.flux_can_set_packing_root,
                    close_on_press: false,
                }),
                CommonToolContextAction::DeleteNode => items.push(ContextItem {
                    id: ContextItemId::DeleteNode,
                    label: "Delete Node",
                    enabled: input.flux_can_edit && input.flux_has_selected_node,
                    close_on_press: true,
                }),
            }
        }
    } else if input.grabbed_tool.is_some() {
        items.push(ContextItem {
            id: ContextItemId::ToolEquip,
            label: "Equip",
            enabled: true,
            close_on_press: true,
        });
    }

    items.push(ContextItem {
        id: ContextItemId::Undo,
        label: "Undo",
        enabled: input.can_undo,
        close_on_press: false,
    });
    items.push(ContextItem {
        id: ContextItemId::Redo,
        label: "Redo",
        enabled: input.can_redo,
        close_on_press: false,
    });
    if !has_tool_inspector {
        items.push(ContextItem {
            id: ContextItemId::Inspector,
            label: "Inspector",
            enabled: true,
            close_on_press: true,
        });
    }
    items.push(ContextItem {
        id: ContextItemId::Scale,
        label: if input.scale_mode {
            "Scale ON"
        } else {
            "Scale OFF"
        },
        enabled: true,
        close_on_press: false,
    });
    items
}

/// Build the 2-sector dedicated Context Radial item list for summoned-avatar wear (s-1154).
///
/// - Sector 0: `Wear / 着る` — enabled only when the caller owns the summoned `AvatarRoot`
///   (`AVATAR_OWNER_SUB == local_sub`) and live room edit preconditions hold.
/// - Sector 1: `Cancel / キャンセル` — always enabled and closes the radial with zero side effects.
pub fn build_avatar_wear_items(can_wear: bool) -> Vec<ContextItem> {
    vec![
        ContextItem {
            id: ContextItemId::AvatarWear,
            label: "Wear / 着る",
            enabled: can_wear,
            close_on_press: true,
        },
        ContextItem {
            id: ContextItemId::AvatarCancel,
            label: "Cancel / キャンセル",
            enabled: true,
            close_on_press: true,
        },
    ]
}

/// Build context radial items from the grab state.
///
/// - `None` (not grabbing): no items, so `Save` is hidden (#408).
/// - `Some(save_enabled)` (grabbing): `Save` with `enabled` = whether the held target is
///   Drive-saveable (`close_on_press: false` so HTTP failures stay visible on the ring).
#[cfg(test)]
pub fn build_items(grab_save_enabled: Option<bool>) -> Vec<ContextItem> {
    let Some(save_enabled) = grab_save_enabled else {
        return Vec::new();
    };
    vec![ContextItem {
        id: ContextItemId::Save,
        label: "Save",
        enabled: save_enabled,
        close_on_press: false,
    }]
}
