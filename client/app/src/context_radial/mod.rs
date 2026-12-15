//! Context radial menu (x00ce / x0100).
//!
//! Guarantees: Arc button click on primary **release** (falling edge); Desktop MMB/T toggle;
//! leave-pad exit via board-ray Miss (XR + Desktop spatial plate · x00f8 S3);
//! pointer crosshair as AdaptedLayout paint (look-capture / XR have no OS cursor);
//! world-anchored board (pose frozen at open/re-anchor); Save enabled when grab+blake3 ready.
//! Non-guarantees: flick-through; submenu hierarchy; shared multi-user visibility;
//! simple_controller Context; hit AABB matching the drawn Save rect (polar Arc band).

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};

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

const INNER_RATIO: f32 = 0.28;
const OUTER_RATIO: f32 = 0.92;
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
    /// Root Empty create (`CreateNode` parent=0 · s-717). Future Dev Tool handoff keeps this id.
    CreateEntity,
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
    was_primary_down: bool,
    pub items: Vec<ContextItem>,
    pub hover: Option<usize>,
    pub status: String,
    pub dirty: bool,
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
            dirty: false,
            canvas_w: 1280.0,
            canvas_h: 720.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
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
        self.dirty = true;
    }

    /// Toggle from Desktop (no hand) or open/close for same hand.
    pub fn toggle_desktop(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open = true;
            self.owner = None;
            self.status.clear();
            self.dirty = true;
        }
    }

    /// XR: Context edge on `hand`. Opposite hand while open → re-anchor (stay open).
    pub fn toggle_or_reanchor(&mut self, hand: HandSide) -> bool {
        if !self.open {
            self.open = true;
            self.owner = Some(hand);
            self.status.clear();
            self.dirty = true;
            return true;
        }
        if self.owner == Some(hand) {
            self.close();
            return false;
        }
        self.owner = Some(hand);
        self.pointer = None;
        self.status.clear();
        self.dirty = true;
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
            self.dirty = true;
        }
    }

    pub fn set_pointer(&mut self, px: f32, py: f32) {
        // Crosshair lives in the AdaptedLayout paint (x00f8 S3 / x0100). GPU upload
        // skips unchanged prim bytes (S4); CPU still rebuilds the ring while pointer moves.
        let next = (px, py);
        if self.pointer != Some(next) {
            self.pointer = Some(next);
            self.dirty = true;
        }
    }

    /// Clear laser/cursor hit + hover (board-ray Miss — no crosshair, no Arc highlight, no fire).
    pub fn clear_pointer(&mut self) {
        let cleared_ptr = self.pointer.take().is_some();
        let cleared_hover = self.hover.take().is_some();
        if cleared_ptr || cleared_hover {
            self.dirty = true;
        }
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        if self.status != msg {
            self.status = msg;
            self.dirty = true;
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
            self.dirty = true;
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
                        ContextItemId::CreateEntity => "New Entity needs Live session",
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
        } else {
            self.dirty = true;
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

/// Build context radial items from grab state + collaborative Undo / Redo + Inspector toggle (S9 / S10 / S11 / s-717).
///
/// - `Undo` / `Redo` are always present on the ring (`close_on_press: false` for repeated steps).
/// - `Inspector` toggles the device-agnostic Spatial Lens (`close_on_press: true` so the user
///   immediately interacts with the floating Inspector board without an extra close click).
/// - `CreateEntity` is always present; `enabled` follows Live (`create_entity_enabled` · s-717).
/// - `Save` is included only while grabbing (`Some(save_enabled)` · #408).
/// - `Duplicate` is included only while grabbing (`Some(dup_enabled)` · S11), hidden when not grabbing.
pub fn build_items_with_history(
    grab_save_enabled: Option<bool>,
    grab_duplicate_enabled: Option<bool>,
    can_undo: bool,
    can_redo: bool,
    scale_mode: bool,
    create_entity_enabled: bool,
) -> Vec<ContextItem> {
    let mut items = Vec::with_capacity(7);
    if let Some(save_enabled) = grab_save_enabled {
        items.push(ContextItem {
            id: ContextItemId::Save,
            label: "Save",
            enabled: save_enabled,
            close_on_press: false,
        });
    }
    if let Some(dup_enabled) = grab_duplicate_enabled {
        items.push(ContextItem {
            id: ContextItemId::Duplicate,
            label: "Duplicate",
            enabled: dup_enabled,
            close_on_press: true,
        });
    }
    items.push(ContextItem {
        id: ContextItemId::CreateEntity,
        // ASCII radial Tier-1; Japanese copy lives on Inspector Shared labels (s-717).
        label: "New Entity",
        enabled: create_entity_enabled,
        close_on_press: true,
    });
    items.push(ContextItem {
        id: ContextItemId::Undo,
        label: "Undo",
        enabled: can_undo,
        close_on_press: false,
    });
    items.push(ContextItem {
        id: ContextItemId::Redo,
        label: "Redo",
        enabled: can_redo,
        close_on_press: false,
    });
    items.push(ContextItem {
        id: ContextItemId::Inspector,
        label: "Inspector",
        enabled: true,
        close_on_press: true,
    });
    items.push(ContextItem {
        id: ContextItemId::Scale,
        label: if scale_mode { "Scale ON" } else { "Scale OFF" },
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

/// Polar Arc-band hit (inner..outer radius × equal sectors). Intentional vs the
/// drawn label rect: hover/fire uses the sector wedge so multi-item rings stay
/// usable; with one item that means the whole annulus maps to Save (not just the
/// 110×44 button AABB in [`build_context_view`]).
fn hit_zone(px: f32, py: f32, w: f32, h: f32, n_items: usize) -> Zone {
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

fn item_button_rect(idx: usize, n_items: usize, w: f32, h: f32) -> Rect {
    let cx = w * 0.5;
    let cy = h * 0.5;
    let max_r = RING_DIAMETER * 0.5;
    let inner = max_r * INNER_RATIO;
    let outer = max_r * OUTER_RATIO;
    let n = n_items.max(1);
    let sector = std::f32::consts::TAU / n as f32;
    let mid = -std::f32::consts::FRAC_PI_2 + (idx as f32 + 0.5) * sector;
    let rr = (inner + outer) * 0.5;
    let bx = cx + mid.cos() * rr;
    let by = cy + mid.sin() * rr;
    let bw = 110.0;
    let bh = 44.0;
    Rect::new(bx - bw * 0.5, by - bh * 0.5, bw, bh)
}

/// Fill an [`AdaptedLayout`] with radial visuals centered in `state.canvas_*` (x0100).
pub fn build_context_view(out: &mut AdaptedLayout, state: &ContextRadialState) {
    let mut view = AdaptedViewBuilder::new(out);
    let w = state.canvas_w;
    let h = state.canvas_h;
    let cx = w * 0.5;
    let cy = h * 0.5;
    let max_r = RING_DIAMETER * 0.5;
    let inner = max_r * INNER_RATIO;
    let outer = max_r * OUTER_RATIO;

    // Dim backdrop disk (approx square).
    view.push_rect(
        Rect::new(cx - outer, cy - outer, outer * 2.0, outer * 2.0),
        Color::rgba(0.08, 0.09, 0.12, 0.85),
    );

    let n = state.items.len().max(1);
    for (i, item) in state.items.iter().enumerate() {
        let hovered = state.hover == Some(i);
        let color = if !item.enabled {
            Color::rgba(0.25, 0.25, 0.28, 0.9)
        } else if hovered {
            Color::rgba(0.25, 0.55, 0.85, 0.95)
        } else {
            Color::rgba(0.18, 0.32, 0.48, 0.95)
        };
        let rect = item_button_rect(i, n, w, h);
        view.push_rect(rect, color);
        view.push_label(
            Rect::new(rect.x + 8.0, rect.y + 10.0, rect.w - 16.0, rect.h - 12.0),
            item.label,
            Color::rgba(0.95, 0.95, 0.98, 1.0),
            2.0,
        );
    }

    view.push_rect(
        Rect::new(cx - inner, cy - inner, inner * 2.0, inner * 2.0),
        Color::rgba(0.35, 0.38, 0.45, 0.95),
    );

    if !state.status.is_empty() {
        view.push_label(
            Rect::new(24.0, h - 48.0, w - 48.0, 32.0),
            state.status.clone(),
            Color::rgba(0.9, 0.85, 0.6, 1.0),
            2.0,
        );
    }

    if let Some((px, py)) = state.pointer {
        push_pointer_cross(&mut view, px, py);
    }
}

/// Resonite-style crosshair (white arms + cyan tip) for look-capture / XR.
fn push_pointer_cross(view: &mut AdaptedViewBuilder<'_>, px: f32, py: f32) {
    let arm = 10.0;
    let thick = 3.0;
    let tip = 6.0;
    let white = Color::rgba(1.0, 1.0, 1.0, 0.95);
    let tip_c = Color::rgba(89.0 / 255.0, 217.0 / 255.0, 1.0, 1.0);
    view.push_rect(
        Rect::new(px - arm, py - thick * 0.5, arm * 2.0, thick),
        white,
    );
    view.push_rect(
        Rect::new(px - thick * 0.5, py - arm, thick, arm * 2.0),
        white,
    );
    view.push_rect(Rect::new(px - tip * 0.5, py - tip * 0.5, tip, tip), tip_c);
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_ui_core::PaintKind;

    #[test]
    fn inner_zone_at_center() {
        assert_eq!(hit_zone(640.0, 360.0, 1280.0, 720.0, 1), Zone::Inner);
    }

    #[test]
    fn save_arc_near_top() {
        let z = hit_zone(640.0, 360.0 - 120.0, 1280.0, 720.0, 1);
        assert_eq!(z, Zone::Arc(0));
    }

    #[test]
    fn click_fires_on_arc_release() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 1280.0;
        s.canvas_h = 720.0;
        s.open = true;
        s.set_items(build_items(Some(true)));
        s.set_pointer(640.0, 360.0 - 120.0);
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(
            s.tick_interaction(),
            ContextEvent::Fired(ContextItemId::Save)
        );
        assert!(s.open);
    }

    #[test]
    fn click_disabled_sets_status() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 1280.0;
        s.canvas_h = 720.0;
        s.open = true;
        s.set_items(build_items(Some(false)));
        s.set_pointer(640.0, 360.0 - 120.0);
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        assert!(s.status.contains("blake3"));
        assert!(s.open);
    }

    #[test]
    fn grab_hold_then_release_on_save_fires() {
        // LMB already down (Grab) when menu opens — only release over Save fires.
        let mut s = ContextRadialState::default();
        s.canvas_w = 1280.0;
        s.canvas_h = 720.0;
        s.open = true;
        s.set_items(build_items(Some(true)));
        s.primary_down = true;
        s.was_primary_down = true;
        s.set_pointer(640.0, 360.0);
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.set_pointer(640.0, 360.0 - 120.0);
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(
            s.tick_interaction(),
            ContextEvent::Fired(ContextItemId::Save)
        );
    }

    #[test]
    fn pointer_left_menu_beyond_leave_pad() {
        assert!(!pointer_left_menu(640.0, 360.0, 1280.0, 720.0));
        assert!(!pointer_left_menu(640.0, 360.0 - 180.0, 1280.0, 720.0));
        assert!(pointer_left_menu(640.0, 360.0 - 280.0, 1280.0, 720.0));
    }

    #[test]
    fn hand_reanchor_keeps_open() {
        let mut s = ContextRadialState::default();
        assert!(s.toggle_or_reanchor(HandSide::Right));
        assert_eq!(s.owner, Some(HandSide::Right));
        assert!(s.toggle_or_reanchor(HandSide::Left));
        assert!(s.open);
        assert_eq!(s.owner, Some(HandSide::Left));
        assert!(!s.toggle_or_reanchor(HandSide::Left));
        assert!(!s.open);
    }

    #[test]
    fn hand_reanchor_clears_status() {
        let mut s = ContextRadialState::default();
        assert!(s.toggle_or_reanchor(HandSide::Right));
        s.set_status("put_back failed");
        assert!(s.toggle_or_reanchor(HandSide::Left));
        assert!(s.status.is_empty());
        assert!(s.open);
    }

    #[test]
    fn desktop_toggle() {
        let mut s = ContextRadialState::default();
        s.toggle_desktop();
        assert!(s.open);
        s.toggle_desktop();
        assert!(!s.open);
    }

    #[test]
    fn close_clears_status() {
        let mut s = ContextRadialState::default();
        s.toggle_desktop();
        s.set_status("put-back ok");
        s.close();
        assert!(s.status.is_empty());
    }

    #[test]
    fn miss_clear_pointer_suppresses_release_fire_and_hover() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        s.set_items(build_items(Some(true)));
        s.set_pointer(480.0, 270.0 - 120.0);
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        assert_eq!(s.hover, Some(0));
        // Board Miss: clear UV + hover, then release must not fire.
        s.clear_pointer();
        assert!(s.pointer.is_none());
        assert!(s.hover.is_none());
        s.primary_down = false;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        assert!(s.hover.is_none());
    }

    #[test]
    fn build_context_view_snapshot_shapes_and_labels() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        s.set_items(build_items(Some(false)));
        s.set_status("Saving…");
        s.set_pointer(480.0, 270.0);
        let mut view = AdaptedLayout::default();
        build_context_view(&mut view, &s);

        // backdrop + Save rect/label + hub + status + 3 crosshair rects
        assert_eq!(view.paint.prims.len(), 8);
        assert_eq!(view.meta.len(), 8);
        assert_eq!(view.paint.ranges.len(), 8);
        assert!(
            view.hits.is_empty(),
            "radial keeps polar hit, not AdaptedHit"
        );

        let kinds: Vec<_> = view.paint.prims.iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            vec![
                PaintKind::Rect,
                PaintKind::Rect,
                PaintKind::GlyphRun,
                PaintKind::Rect,
                PaintKind::GlyphRun,
                PaintKind::Rect,
                PaintKind::Rect,
                PaintKind::Rect,
            ]
        );
        assert_eq!(
            view.meta[2].label.as_ref().map(|l| l.text.as_str()),
            Some("Save")
        );
        assert_eq!(
            view.meta[4].label.as_ref().map(|l| l.text.as_str()),
            Some("Saving…")
        );
        let tip = &view.paint.prims[7];
        assert!((tip.rect[0] - (480.0 - 3.0)).abs() < 0.1);
        assert!((tip.color.rgba[2] - 1.0).abs() < 0.01, "cyan tip");
    }

    #[test]
    fn save_button_hidden_when_not_grabbing() {
        assert!(build_items(None).is_empty());

        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        s.set_items(build_items(None));
        s.set_pointer(480.0, 270.0 - 120.0);
        assert!(s.hit_item_with_rect(480.0, 270.0 - 120.0).is_none());
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        assert!(s.hover.is_none());
        assert!(s.status.is_empty());

        let mut view = AdaptedLayout::default();
        build_context_view(&mut view, &s);
        // backdrop + hub + 3 crosshair rects (no Save rect/label)
        assert_eq!(view.paint.prims.len(), 5);
        assert!(view
            .meta
            .iter()
            .all(|m| m.label.as_ref().map(|l| l.text.as_str()) != Some("Save")));
    }

    #[test]
    fn hover_cleared_when_items_removed_while_hovering() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        s.set_items(build_items(Some(true)));
        s.set_pointer(480.0, 270.0 - 120.0);
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        assert_eq!(s.hover, Some(0));

        // Grab released while hovering Save: items become empty, hover must not dangle.
        s.set_items(build_items(None));
        assert!(s.hover.is_none());
        s.primary_down = false;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        assert!(s.hover.is_none());
    }

    #[test]
    fn hover_cleared_when_item_becomes_disabled_while_hovering() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        s.set_items(build_items(Some(true)));
        s.set_pointer(480.0, 270.0 - 120.0);
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        assert_eq!(s.hover, Some(0));

        // Same item count, but Save becomes disabled: hover must not point at a disabled item.
        s.set_items(build_items(Some(false)));
        assert!(s.hover.is_none());
    }

    #[test]
    fn radial_menu_exposes_undo_and_redo_items_and_fires_when_enabled() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        // Not grabbing: 5 sectors (Save/Duplicate hidden; New Entity, Undo, Redo, Inspector, Scale).
        s.set_items(build_items_with_history(
            None, None, true, false, false, true,
        ));
        assert_eq!(s.items.len(), 5);
        assert!(s.items.iter().all(|it| it.id != ContextItemId::Save));
        assert!(s.items.iter().all(|it| it.id != ContextItemId::Duplicate));
        assert_eq!(s.items[0].id, ContextItemId::CreateEntity);
        assert!(s.items[0].enabled);
        assert_eq!(s.items[1].id, ContextItemId::Undo);
        assert!(s.items[1].enabled);
        assert_eq!(s.items[2].id, ContextItemId::Redo);
        assert!(!s.items[2].enabled);
        assert_eq!(s.items[3].id, ContextItemId::Inspector);
        assert!(s.items[3].enabled);
        assert_eq!(s.items[4].id, ContextItemId::Scale);
        assert_eq!(s.items[4].label, "Scale OFF");

        // Press & release on sector 1 (Undo) fires Undo and keeps radial open for repeated steps.
        // With 5 items: sector i center ≈ -90° + i*72° + 36°.
        let undo_angle = (-90.0_f32 + 1.0 * 72.0 + 36.0).to_radians();
        s.set_pointer(
            480.0 + 120.0 * undo_angle.cos(),
            270.0 + 120.0 * undo_angle.sin(),
        );
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(
            s.tick_interaction(),
            ContextEvent::Fired(ContextItemId::Undo)
        );
        assert!(s.open, "Undo must keep context radial open");

        // Press & release on sector 3 (Inspector) fires Inspector and closes radial.
        let angle = (-90.0_f32 + 3.0 * 72.0 + 36.0).to_radians();
        s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(
            s.tick_interaction(),
            ContextEvent::Fired(ContextItemId::Inspector)
        );
        assert!(!s.open, "Inspector toggle must close context radial");
    }

    #[test]
    fn radial_menu_scale_toggle_label_reflects_mode() {
        let off = build_items_with_history(None, None, false, false, false, true);
        let on = build_items_with_history(None, None, false, false, true, true);
        let scale_off = off.iter().find(|it| it.id == ContextItemId::Scale).unwrap();
        let scale_on = on.iter().find(|it| it.id == ContextItemId::Scale).unwrap();
        assert_eq!(scale_off.label, "Scale OFF");
        assert_eq!(scale_on.label, "Scale ON");
        assert!(!scale_off.close_on_press);
    }

    #[test]
    fn radial_menu_create_entity_fires_when_enabled() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        s.set_items(build_items_with_history(
            None, None, false, false, false, true,
        ));
        assert_eq!(s.items[0].id, ContextItemId::CreateEntity);
        // Sector 0 of 5: center ≈ -54°.
        let angle = (-90.0_f32 + 36.0).to_radians();
        s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(
            s.tick_interaction(),
            ContextEvent::Fired(ContextItemId::CreateEntity)
        );
        assert!(!s.open, "CreateEntity closes radial (close_on_press)");
    }

    #[test]
    fn radial_menu_create_entity_disabled_when_not_live() {
        let items = build_items_with_history(None, None, false, false, false, false);
        let create = items
            .iter()
            .find(|it| it.id == ContextItemId::CreateEntity)
            .expect("CreateEntity always listed");
        assert!(!create.enabled);
    }

    #[test]
    fn radial_menu_scale_fires_toggle_and_stays_open() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;
        s.set_items(build_items_with_history(
            None, None, false, false, false, true,
        ));
        assert_eq!(s.items[4].id, ContextItemId::Scale);
        // Sector 4 of 5: center ≈ -90 + 4*72 + 36 = 234°.
        let angle = (-90.0_f32 + 4.0 * 72.0 + 36.0).to_radians();
        s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(
            s.tick_interaction(),
            ContextEvent::Fired(ContextItemId::Scale)
        );
        assert!(s.open, "Scale toggle must keep context radial open");
    }

    #[test]
    fn radial_menu_shows_duplicate_only_while_grabbing_and_fires_when_enabled() {
        let mut s = ContextRadialState::default();
        s.canvas_w = 960.0;
        s.canvas_h = 540.0;
        s.open = true;

        // While grabbing a box in Live: Save disabled, Duplicate enabled (+ New Entity · 7 sectors).
        s.set_items(build_items_with_history(
            Some(false),
            Some(true),
            false,
            false,
            false,
            true,
        ));
        assert_eq!(s.items.len(), 7);
        assert_eq!(s.items[0].id, ContextItemId::Save);
        assert!(!s.items[0].enabled);
        assert_eq!(s.items[1].id, ContextItemId::Duplicate);
        assert!(s.items[1].enabled);
        assert_eq!(s.items[2].id, ContextItemId::CreateEntity);

        // Sector 1 of 7: center ≈ -90 + step + half_step.
        let step = 360.0_f32 / 7.0;
        let angle = (-90.0 + step + step * 0.5).to_radians();
        s.set_pointer(480.0 + 120.0 * angle.cos(), 270.0 + 120.0 * angle.sin());
        s.primary_down = true;
        assert_eq!(s.tick_interaction(), ContextEvent::None);
        s.primary_down = false;
        assert_eq!(
            s.tick_interaction(),
            ContextEvent::Fired(ContextItemId::Duplicate)
        );
        assert!(!s.open, "Duplicate must close context radial after firing");
    }
}
