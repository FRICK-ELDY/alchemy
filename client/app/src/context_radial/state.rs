//! Context radial menu state machine and polar hit-testing.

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
    /// Open Node Browser panel (Flux Tool · s-1058; panel UI in s-1059).
    OpenNodeBrowser,
    /// Toggle `FORMULA_ROOT_UNPACKED` on active packing root / selected node's root (Flux Tool · s-1058).
    PackUnpack,
    /// Bind Flux Tool `packing_root_entity_id` to selected entity/root (Flux Tool · s-1058).
    SetPackingRoot,
    /// Delete selected spatial node (Flux Tool · s-1058).
    DeleteNode,
    /// Wear the targeted summoned `AvatarRoot` entity (owner-only · s-1154).
    AvatarWear,
    /// Cancel summoned-avatar wear radial without mutating wear state (s-1154).
    AvatarCancel,
}

/// Active Context Radial mode (standard room actions vs. summoned-avatar wear · s-1154).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContextRadialMode {
    #[default]
    Standard,
    AvatarWear {
        target_entity_id: u32,
    },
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
    pub mode: ContextRadialMode,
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
            mode: ContextRadialMode::Standard,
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
        self.mode = ContextRadialMode::Standard;
        self.pointer = None;
        self.primary_down = false;
        self.was_primary_down = false;
        self.hover = None;
        self.status.clear();
    }

    /// Return the bound summoned `AvatarRoot` entity ID when in avatar-wear mode (s-1154).
    #[must_use]
    pub const fn avatar_wear_target(&self) -> Option<u32> {
        match self.mode {
            ContextRadialMode::AvatarWear { target_entity_id } => Some(target_entity_id),
            ContextRadialMode::Standard => None,
        }
    }

    /// Open the dedicated summoned-avatar wear radial from Desktop (s-1154).
    pub fn open_avatar_wear_desktop(&mut self, target_entity_id: u32) {
        self.open = true;
        self.owner = None;
        self.mode = ContextRadialMode::AvatarWear { target_entity_id };
        self.hover = None;
        self.status.clear();
    }

    /// Open the dedicated summoned-avatar wear radial from an XR hand trigger (s-1154).
    pub fn open_avatar_wear_xr(&mut self, hand: HandSide, target_entity_id: u32) {
        self.open = true;
        self.owner = Some(hand);
        self.mode = ContextRadialMode::AvatarWear { target_entity_id };
        self.pointer = None;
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
            self.mode = ContextRadialMode::Standard;
            self.status.clear();
        }
    }

    /// XR: Context edge on `hand`. Opposite hand while open → re-anchor (stay open).
    pub fn toggle_or_reanchor(&mut self, hand: HandSide) -> bool {
        if !self.open {
            self.open = true;
            self.owner = Some(hand);
            self.mode = ContextRadialMode::Standard;
            self.status.clear();
            return true;
        }
        if self.owner == Some(hand) {
            self.close();
            return false;
        }
        self.owner = Some(hand);
        self.mode = ContextRadialMode::Standard;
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
                        ContextItemId::OpenNodeBrowser => "Node Browser unavailable",
                        ContextItemId::PackUnpack => {
                            "Pack / Unpack needs Live edit permission and a FormulaRoot"
                        }
                        ContextItemId::SetPackingRoot => {
                            "Select an entity or FormulaRoot to set Packing Root"
                        }
                        ContextItemId::DeleteNode => {
                            "Delete Node needs Live edit permission and a selected node"
                        }
                        ContextItemId::AvatarWear => {
                            if self.status.is_empty() {
                                "Wear denied: only the avatar owner can wear this avatar"
                            } else {
                                return ContextEvent::None;
                            }
                        }
                        ContextItemId::AvatarCancel => "Cancel unavailable",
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
