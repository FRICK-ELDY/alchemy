//! Context radial menu state machine, polar hit-testing, and item composition.

use alchemy_client_core::gizmo::GizmoMode;

use crate::tools::{CommonToolContextAction, CommonToolKind};

/// Meters along aim forward from laser origin (XR).
pub const CONTEXT_FORWARD_M: f32 = 0.30;
/// Board height in meters; width follows canvas aspect so the ring stays circular on-board.
pub const CONTEXT_BOARD_H: f32 = 0.42;

/// World board size matching `canvas_w`×`canvas_h` aspect (avoids oval hit/draw on XR).
pub fn context_board_size(canvas_w: f32, canvas_h: f32) -> (f32, f32) {
    let h = CONTEXT_BOARD_H;
    let w = h * (canvas_w / canvas_h.max(1.0));
    (w, h)
}

/// Logical ring diameter in canvas pixels (centered on the 960×540 board).
pub const RING_DIAMETER: f32 = 420.0;

pub(super) const INNER_RATIO: f32 = 0.28;
pub(super) const OUTER_RATIO: f32 = 0.92;
/// Soft leave radius vs outer ring (Desktop) / board half-extents (XR input pad).
pub const MENU_LEAVE_PAD: f32 = 1.25;
/// Consecutive outside frames before leave-close (Desktop + XR).
pub const LEAVE_MISS_FRAMES: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextItemId {
    Save,
    Duplicate,
    Undo,
    Redo,
    Inspector,
    /// User-scale mode toggle (Resonite-style · s-698). Not object Scale.
    Scale,
    /// Root Empty create (`CreateNode` parent=0 · s-717, handed off to Dev Tool · s-720).
    CreateEntity,
    /// Equip the currently grabbed Common Tool entity while unequipped (s-935).
    ToolEquip,
    /// Unequip the currently equipped Common Tool (s-935).
    ToolUnequip,
    /// Cycle 3D Gizmo manipulation mode (`Translate -> Rotate -> Scale` · Dev Tool · s-935).
    GizmoMode,
}

#[derive(Clone, Debug)]
pub struct ContextItem {
    pub id: ContextItemId,
    pub label: &'static str,
    pub enabled: bool,
    pub close_on_press: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextEvent {
    None,
    Fired(ContextItemId),
}

#[derive(Clone, Debug)]
pub struct ContextRadialState {
    pub open: bool,
    pub owner: Option<HandSide>,
    /// Pointer in canvas pixels (origin top-left).
    pub pointer: Option<(f32, f32)>,
    pub primary_down: bool,
    /// Previous frame `primary_down` (falling-edge / release click on Arc).
    pub(super) was_primary_down: bool,
    pub items: Vec<ContextItem>,
    pub hover: Option<usize>,
    pub status: String,
    /// Layout / hit canvas size (fixed board px · Desktop + XR).
    pub canvas_w: f32,
    pub canvas_h: f32,
}

impl Default for ContextRadialState {
    fn default() -> Self {
        Self {
            open: false,
            owner: None,
            pointer: None,
            primary_down: false,
            was_primary_down: false,
            items: Vec::new(),
            hover: None,
            status: String::new(),
            canvas_w: 1280.0,
            canvas_h: 720.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Zone {
    Inner,
    Arc(usize),
    Outside,
}

impl ContextRadialState {
    pub fn close(&mut self) {
        self.open = false;
        self.owner = None;
        self.pointer = None;
        self.primary_down = false;
        self.was_primary_down = false;
        self.hover = None;
        self.status.clear();
    }

    /// Toggle from Desktop (no hand) or open/close for same hand.
    pub fn toggle_desktop(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open = true;
            self.owner = None;
            self.status.clear();
        }
    }

    /// XR: Context edge on `hand`. Opposite hand while open → re-anchor (stay open).
    pub fn toggle_or_reanchor(&mut self, hand: HandSide) -> bool {
        if !self.open {
            self.open = true;
            self.owner = Some(hand);
            self.status.clear();
            return true;
        }
        if self.owner == Some(hand) {
            self.close();
            return false;
        }
        self.owner = Some(hand);
        self.pointer = None;
        self.status.clear();
        true
    }

    pub fn set_items(&mut self, items: Vec<ContextItem>) {
        if self.items.len() != items.len()
            || self
                .items
                .iter()
                .zip(items.iter())
                .any(|(a, b)| a.id != b.id || a.enabled != b.enabled || a.label != b.label)
        {
            self.items = items;
            // hover must always point at an enabled item (tick_interaction only sets enabled).
            self.hover = self
                .hover
                .filter(|&i| self.items.get(i).is_some_and(|it| it.enabled));
        }
    }

    pub fn set_pointer(&mut self, px: f32, py: f32) {
        let next = (px, py);
        if self.pointer != Some(next) {
            self.pointer = Some(next);
        }
    }

    /// Clear laser/cursor hit + hover (board-ray Miss — no crosshair, no Arc highlight, no fire).
    pub fn clear_pointer(&mut self) {
        self.pointer = None;
        self.hover = None;
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if self.status != msg {
            self.status = msg;
        }
    }

    /// Returns `(binding_id, [x, y, w, h])` for the enabled radial item under `(px, py)` (#556).
    ///
    /// Uses the same polar Arc-band hit test as [`Self::tick_interaction`] and anchors the
    /// stickiness rect around `(px, py)` itself so the laser tip stays smoothly at the aimed
    /// annulus point instead of jumping across the ring to the label box.
    pub fn hit_item_with_rect(&self, px: f32, py: f32) -> Option<(u32, [f32; 4])> {
        let Zone::Arc(idx) = hit_zone(px, py, self.canvas_w, self.canvas_h, self.items.len())
        else {
            return None;
        };
        let item = self.items.get(idx)?;
        if !item.enabled {
            return None;
        }
        Some(((idx as u32) + 1, [px - 0.5, py - 0.5, 1.0, 1.0]))
    }

    /// Arc button click on primary **release** (mouseup / trigger up).
    ///
    /// Release-to-click so Grab held with LMB/trigger can aim Save then let go (x00ce).
    pub fn tick_interaction(&mut self) -> ContextEvent {
        if !self.open {
            self.was_primary_down = self.primary_down;
            return ContextEvent::None;
        }
        let falling = !self.primary_down && self.was_primary_down;
        self.was_primary_down = self.primary_down;

        let Some((px, py)) = self.pointer else {
            // Miss / no aim: was_primary_down still advances so a later re-hit
            // does not see a stale falling edge from off-board release.
            return ContextEvent::None;
        };
        let zone = hit_zone(px, py, self.canvas_w, self.canvas_h, self.items.len());
        let new_hover = match zone {
            Zone::Arc(i) if self.items.get(i).is_some_and(|it| it.enabled) => Some(i),
            _ => None,
        };
        if new_hover != self.hover {
            self.hover = new_hover;
        }

        if falling {
            if let Zone::Arc(i) = zone {
                if let Some(ev) = self.fire_item(i) {
                    return ev;
                }
                // Disabled Arc: still tell the user why the action did nothing.
                if let Some(it) = self.items.get(i).filter(|it| !it.enabled) {
                    let msg = match it.id {
                        ContextItemId::Save => "Save needs Live + held mesh (blake3)",
                        ContextItemId::Duplicate => "Duplicate needs Live session",
                        ContextItemId::Undo => "Nothing to Undo",
                        ContextItemId::Redo => "Nothing to Redo",
                        ContextItemId::Inspector => "Inspector unavailable",
                        ContextItemId::Scale => "Scale mode unavailable",
                        ContextItemId::CreateEntity => {
                            "New Entity needs Live session with edit permission"
                        }
                        ContextItemId::ToolEquip => "Grab a Common Tool entity to Equip",
                        ContextItemId::ToolUnequip => "No Common Tool equipped",
                        ContextItemId::GizmoMode => "Gizmo mode requires Dev Tool equipped",
                    };
                    self.set_status(msg);
                }
            }
        }
        ContextEvent::None
    }

    fn fire_item(&mut self, i: usize) -> Option<ContextEvent> {
        let item = self.items.get(i)?;
        if !item.enabled {
            return None;
        }
        let id = item.id;
        let close = item.close_on_press;
        self.primary_down = false;
        if close {
            self.close();
        }
        Some(ContextEvent::Fired(id))
    }
}

/// True when pointer is beyond the soft leave radius around the ring.
///
/// Spatial-board leave (Desktop + XR · x00f8 S3) uses board-ray `Miss` instead;
/// this helper remains for ring-geometry unit tests.
#[cfg(test)]
pub fn pointer_left_menu(px: f32, py: f32, canvas_w: f32, canvas_h: f32) -> bool {
    let cx = canvas_w * 0.5;
    let cy = canvas_h * 0.5;
    let dx = px - cx;
    let dy = py - cy;
    let r = (dx * dx + dy * dy).sqrt();
    let outer = RING_DIAMETER * 0.5 * OUTER_RATIO;
    r > outer * MENU_LEAVE_PAD
}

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

/// Inputs for building the Context Radial item list (s-935).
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
}

/// Build context radial items from grab state, collaborative Undo / Redo, and Common Tools state (s-935).
///
/// - **Unequipped (normal)**: `Undo`, `Redo`, `Inspector`, `Scale` (+ `Save` / `Duplicate` if grabbing).
/// - **Unequipped + grabbing a Common Tool entity**: adds `ToolEquip` (`"Equip"`).
/// - **Common Tool equipped**: adds `ToolUnequip` (`"Unequip"`) plus each tool-specific action from
///   [`CommonToolKind::context_actions`] (for `DevTool`: `New Entity`, `Open Inspector`, `GizmoMode`).
///   When the equipped tool provides `OpenInspector`, the generic `Inspector` entry is omitted to
///   avoid duplicate inspector sectors.
pub fn build_items_with_history(input: ContextRadialItemsInput) -> Vec<ContextItem> {
    let mut items = Vec::with_capacity(10);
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

/// Polar Arc-band hit (inner..outer radius × equal sectors), aligned with `ArcLayout` sector
/// wedges in [`super::ContextRadialUix`].
pub(super) fn hit_zone(px: f32, py: f32, w: f32, h: f32, n_items: usize) -> Zone {
    let cx = w * 0.5;
    let cy = h * 0.5;
    let dx = px - cx;
    let dy = py - cy;
    let r = (dx * dx + dy * dy).sqrt();
    let max_r = RING_DIAMETER * 0.5;
    let inner = max_r * INNER_RATIO;
    let outer = max_r * OUTER_RATIO;
    if r < inner {
        return Zone::Inner;
    }
    if r > outer || n_items == 0 {
        return Zone::Outside;
    }
    // Screen Y down: angle from +X, clockwise-ish via atan2(dy, dx).
    let mut theta = dy.atan2(dx);
    if theta < 0.0 {
        theta += std::f32::consts::TAU;
    }
    let sector = std::f32::consts::TAU / n_items as f32;
    // Start Save at top (−Y): shift by −π/2.
    let adjusted = (theta + std::f32::consts::FRAC_PI_2) % std::f32::consts::TAU;
    let idx = ((adjusted / sector) as usize).min(n_items - 1);
    Zone::Arc(idx)
}
