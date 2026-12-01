//! Official virtual keyboard — Active Focus text producer (x0101 / x0102).
//!
//! Guarantees: QWERTY + digits emit [`KeyboardEvent`] only; no HomeField / auth knowledge;
//! hit rects match paint key faces; pointer/hit uses a reused geometry cache (no per-frame alloc);
//! XR presents this as a **separate** head-locked board (not Dash chrome);
//! [`KeyId::ImeToggle`] = open/close current OS IME profile; [`KeyId::ImeLang`] = cycle
//! installed input languages. Toggle labels come from Desktop snapshot (script-agnostic).
//! Non-guarantees: Desktop on-screen KB; OS/OpenXR system KB; CJK candidate chrome inside KB;
//! user-authored KB mount (Fc/U2); flick / thumb layouts; WidgetId registration (KeyId path).

#![forbid(unsafe_code)]

use glam::{Mat4, Quat, Vec3};

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};

/// Dedicated KB canvas (independent of Dash 960×540).
pub const KB_CANVAS_W: f32 = 960.0;
pub const KB_CANVAS_H: f32 = 280.0;
/// Board height in meters; width follows canvas aspect.
pub const KB_BOARD_H_M: f32 = 0.32;
/// Head-forward distance (m) — slightly closer than Dash (`QUAD_DISTANCE` 1.4).
pub const KB_BOARD_DIST_M: f32 = 1.22;
/// Offset down from head in head-local −Y (m), so the board sits under Dash.
pub const KB_BOARD_DOWN_M: f32 = 0.50;

/// World size matching [`KB_CANVAS_W`]×[`KB_CANVAS_H`].
pub fn keyboard_board_size() -> (f32, f32) {
    let h = KB_BOARD_H_M;
    let w = h * (KB_CANVAS_W / KB_CANVAS_H.max(1.0));
    (w, h)
}

/// Head-locked keyboard board pose (unscaled; meters in panel header dimensions).
pub fn keyboard_board_world_matrix(head_pos: Vec3, head_orient: Quat) -> Mat4 {
    let forward = head_orient * Vec3::NEG_Z;
    let down = head_orient * Vec3::NEG_Y;
    let center = head_pos + forward * KB_BOARD_DIST_M + down * KB_BOARD_DOWN_M;
    Mat4::from_rotation_translation(head_orient, center)
}

/// Logical key identity (stable for hit / hover).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyId {
    Char(char),
    Space,
    Backspace,
    Enter,
    Shift,
    /// Toggle open/close on the current OS IME profile.
    ImeToggle,
    /// Cycle installed OS input languages / layouts.
    ImeLang,
    Hide,
}

/// Events the keyboard produces for the Active Focus sink.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyboardEvent {
    /// UTF-8 text to append (already case-adjusted).
    Text(String),
    Backspace,
    Enter,
    /// Ask Desktop Companion to toggle IMM open status (current profile).
    ImeToggle,
    /// Ask Desktop Companion to activate the next installed input language.
    ImeCycleProfile,
    Hide,
}

/// Result of a pointer press against the keyboard board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PressResult {
    /// Outside the board UV — caller may route to Dash.
    Miss,
    /// Inside the board (key or backdrop). `None` = swallowed with no sink event.
    Consumed(Option<KeyboardEvent>),
}

/// Hit-only key geometry (no labels — paint builds strings on dirty rebuild only).
#[derive(Clone, Copy, Debug)]
struct KeyHit {
    id: KeyId,
    /// Canvas xywh.
    rect: [f32; 4],
}

/// Paint invalidation level (hover = color-only; full = rebuild labels/geometry paint).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintDirty {
    Clean,
    Hover,
    Full,
}

#[derive(Clone, Debug)]
pub struct VirtualKeyboardState {
    pub visible: bool,
    pub shift: bool,
    /// IMM open — drives ImeToggle highlight from Desktop snapshot.
    pub ime_on: bool,
    /// Toggle ON label from Desktop face (`あ` / `한` / `中` / …). KB stores text only.
    pub ime_on_label: &'static str,
    pub hover: Option<KeyId>,
    pub canvas_w: f32,
    pub canvas_h: f32,
    dirty: PaintDirty,
    /// Full-board band xywh (cached with hits).
    band: [f32; 4],
    /// Reused hit buffer — rebuilt only when layout inputs change.
    hits: Vec<KeyHit>,
    layout_valid: bool,
}

impl Default for VirtualKeyboardState {
    fn default() -> Self {
        Self {
            visible: false,
            shift: false,
            ime_on: false,
            // Neutral until Desktop publishes `ImeFace` (avoids Ja flash after Lang→Ko/Zh).
            ime_on_label: "IME",
            hover: None,
            canvas_w: KB_CANVAS_W,
            canvas_h: KB_CANVAS_H,
            dirty: PaintDirty::Clean,
            band: [0.0; 4],
            hits: Vec::with_capacity(48),
            layout_valid: false,
        }
    }
}

const KEY_GAP: f32 = 4.0;
const ROW_GAP: f32 = 4.0;
const SIDE_PAD: f32 = 8.0;

const ROW0: &[char] = &['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'];
const ROW1: &[char] = &['q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p'];
const ROW2: &[char] = &['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l'];
const ROW3: &[char] = &['z', 'x', 'c', 'v', 'b', 'n', 'm'];

impl VirtualKeyboardState {
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if !visible {
                self.hover = None;
                self.shift = false;
            }
            self.invalidate_layout();
            self.mark_full();
        }
    }

    /// Sync IME chrome from Desktop snapshot (x0102). Color/label only — no layout change.
    pub fn set_ime_chrome(&mut self, on: bool, on_label: &'static str) {
        if self.ime_on != on || self.ime_on_label != on_label {
            self.ime_on = on;
            self.ime_on_label = on_label;
            self.mark_full();
        }
    }

    pub fn set_canvas(&mut self, w: f32, h: f32) {
        let w = w.max(1.0);
        let h = h.max(1.0);
        if (self.canvas_w - w).abs() > f32::EPSILON || (self.canvas_h - h).abs() > f32::EPSILON {
            self.canvas_w = w;
            self.canvas_h = h;
            self.invalidate_layout();
            self.mark_full();
        }
    }

    fn mark_hover(&mut self) {
        if self.dirty != PaintDirty::Full {
            self.dirty = PaintDirty::Hover;
        }
    }

    fn mark_full(&mut self) {
        self.dirty = PaintDirty::Full;
    }

    pub fn needs_paint(&self) -> bool {
        self.dirty != PaintDirty::Clean
    }

    pub fn take_paint_dirty(&mut self) -> PaintDirty {
        let d = self.dirty;
        self.dirty = PaintDirty::Clean;
        d
    }

    fn invalidate_layout(&mut self) {
        self.layout_valid = false;
    }

    /// Rebuild hit cache if layout inputs changed. No-op when valid (hot path).
    pub fn ensure_layout(&mut self) {
        if self.layout_valid {
            return;
        }
        self.rebuild_hits();
        self.layout_valid = true;
    }

    fn rebuild_hits(&mut self) {
        self.hits.clear();
        if !self.visible {
            self.band = [0.0; 4];
            return;
        }
        let (ox, oy, w, kb_h) = (0.0, 0.0, self.canvas_w, self.canvas_h);
        self.band = [ox, oy, w, kb_h];
        let rows: &[&[char]] = &[ROW0, ROW1, ROW2, ROW3];
        let row_h = (kb_h - SIDE_PAD * 2.0 - ROW_GAP * 4.0) / 5.0;
        let mut y = oy + SIDE_PAD;
        for row in rows {
            push_char_row_hits(&mut self.hits, ox, y, w, row_h, row);
            y += row_h + ROW_GAP;
        }
        let inner_w = w - SIDE_PAD * 2.0;
        let gaps = KEY_GAP * 6.0;
        let shift_w = inner_w * 0.11;
        let ime_w = inner_w * 0.09;
        let lang_w = inner_w * 0.09;
        let bksp_w = inner_w * 0.11;
        let enter_w = inner_w * 0.11;
        let hide_w = inner_w * 0.09;
        let space_w = inner_w - shift_w - ime_w - lang_w - bksp_w - enter_w - hide_w - gaps;
        let mut x = ox + SIDE_PAD;
        let action = [
            (KeyId::Shift, shift_w),
            (KeyId::ImeToggle, ime_w),
            (KeyId::ImeLang, lang_w),
            (KeyId::Space, space_w),
            (KeyId::Backspace, bksp_w),
            (KeyId::Enter, enter_w),
            (KeyId::Hide, hide_w),
        ];
        for (id, kw) in action {
            self.hits.push(KeyHit {
                id,
                rect: [x, y, kw, row_h],
            });
            x += kw + KEY_GAP;
        }
    }

    pub fn set_pointer(&mut self, px: f32, py: f32) -> bool {
        if !self.visible {
            return false;
        }
        self.ensure_layout();
        let hit = hit_test_cached(&self.hits, px, py);
        if hit != self.hover {
            self.hover = hit;
            self.mark_hover();
            true
        } else {
            false
        }
    }

    pub fn clear_pointer(&mut self) -> bool {
        if self.hover.take().is_some() {
            self.mark_hover();
            true
        } else {
            false
        }
    }

    /// True when `(px,py)` is inside the keyboard board canvas.
    pub fn contains_pointer(&mut self, px: f32, py: f32) -> bool {
        if !self.visible {
            return false;
        }
        self.ensure_layout();
        let [ox, oy, w, h] = self.band;
        px >= ox && py >= oy && px < ox + w && py < oy + h
    }

    /// Press with explicit miss vs consumed (backdrop swallows without an event).
    pub fn press(&mut self, px: f32, py: f32) -> PressResult {
        if !self.visible {
            return PressResult::Miss;
        }
        if !self.contains_pointer(px, py) {
            return PressResult::Miss;
        }
        let Some(id) = hit_test_cached(&self.hits, px, py) else {
            return PressResult::Consumed(None);
        };
        let ev = match id {
            KeyId::Shift => {
                self.shift = !self.shift;
                self.mark_full();
                None
            }
            KeyId::ImeToggle => Some(KeyboardEvent::ImeToggle),
            KeyId::ImeLang => Some(KeyboardEvent::ImeCycleProfile),
            KeyId::Hide => {
                self.set_visible(false);
                Some(KeyboardEvent::Hide)
            }
            KeyId::Backspace => Some(KeyboardEvent::Backspace),
            KeyId::Enter => Some(KeyboardEvent::Enter),
            KeyId::Space => Some(KeyboardEvent::Text(" ".into())),
            KeyId::Char(c) => {
                let out = if self.shift {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                if self.shift {
                    self.shift = false;
                    self.mark_full();
                }
                Some(KeyboardEvent::Text(out.to_string()))
            }
        };
        PressResult::Consumed(ev)
    }

    /// Snap hit cache to the same pixel grid as paint (`snap_adapted_layout_pixels`).
    ///
    /// Test-only today: XR packs the KB as a separate board without Desktop pixel snap;
    /// production Desktop does not show this KB (OS/IME). Kept for hit=paint contract tests
    /// and a possible future Desktop on-screen board.
    #[cfg(test)]
    pub fn snap_hits_pixels(&mut self) {
        use crate::system_ui::paint::snap_xywh_pixels;
        if !self.visible {
            return;
        }
        self.ensure_layout();
        snap_xywh_pixels(&mut self.band);
        for hit in &mut self.hits {
            snap_xywh_pixels(&mut hit.rect);
        }
    }
}

fn push_char_row_hits(out: &mut Vec<KeyHit>, ox: f32, y: f32, w: f32, row_h: f32, chars: &[char]) {
    let n = chars.len().max(1) as f32;
    let inner_w = w - SIDE_PAD * 2.0;
    let gaps = KEY_GAP * (n - 1.0).max(0.0);
    let key_w = (inner_w - gaps) / n;
    let used = key_w * n + gaps;
    let mut x = ox + SIDE_PAD + (inner_w - used) * 0.5;
    for &c in chars {
        out.push(KeyHit {
            id: KeyId::Char(c),
            rect: [x, y, key_w, row_h],
        });
        x += key_w + KEY_GAP;
    }
}

fn hit_test_cached(hits: &[KeyHit], px: f32, py: f32) -> Option<KeyId> {
    hits.iter()
        .rev()
        .find(|k| {
            let [x, y, w, h] = k.rect;
            px >= x && py >= y && px < x + w && py < y + h
        })
        .map(|k| k.id)
}

fn key_label(id: KeyId, shift: bool, ime_on: bool, ime_on_label: &'static str) -> &'static str {
    match id {
        KeyId::Char(c) => char_label(c, shift),
        KeyId::Space => "Space",
        KeyId::Backspace => "Bksp",
        KeyId::Enter => "Enter",
        KeyId::Hide => "Hide",
        KeyId::ImeLang => "Lang",
        KeyId::ImeToggle if ime_on => ime_on_label,
        KeyId::ImeToggle => "A",
        KeyId::Shift if shift => "SHIFT",
        KeyId::Shift => "Shift",
    }
}

fn char_label(c: char, shift: bool) -> &'static str {
    if shift {
        match c {
            '0' => "0",
            '1' => "1",
            '2' => "2",
            '3' => "3",
            '4' => "4",
            '5' => "5",
            '6' => "6",
            '7' => "7",
            '8' => "8",
            '9' => "9",
            'a' => "A",
            'b' => "B",
            'c' => "C",
            'd' => "D",
            'e' => "E",
            'f' => "F",
            'g' => "G",
            'h' => "H",
            'i' => "I",
            'j' => "J",
            'k' => "K",
            'l' => "L",
            'm' => "M",
            'n' => "N",
            'o' => "O",
            'p' => "P",
            'q' => "Q",
            'r' => "R",
            's' => "S",
            't' => "T",
            'u' => "U",
            'v' => "V",
            'w' => "W",
            'x' => "X",
            'y' => "Y",
            'z' => "Z",
            _ => "?",
        }
    } else {
        match c {
            '0' => "0",
            '1' => "1",
            '2' => "2",
            '3' => "3",
            '4' => "4",
            '5' => "5",
            '6' => "6",
            '7' => "7",
            '8' => "8",
            '9' => "9",
            'a' => "a",
            'b' => "b",
            'c' => "c",
            'd' => "d",
            'e' => "e",
            'f' => "f",
            'g' => "g",
            'h' => "h",
            'i' => "i",
            'j' => "j",
            'k' => "k",
            'l' => "l",
            'm' => "m",
            'n' => "n",
            'o' => "o",
            'p' => "p",
            'q' => "q",
            'r' => "r",
            's' => "s",
            't' => "t",
            'u' => "u",
            'v' => "v",
            'w' => "w",
            'x' => "x",
            'y' => "y",
            'z' => "z",
            _ => "?",
        }
    }
}

fn key_face_color(id: KeyId, hover: Option<KeyId>, shift: bool, ime_on: bool) -> Color {
    let hovered = hover == Some(id);
    let shifted = matches!(id, KeyId::Shift) && shift;
    let ime_lit = matches!(id, KeyId::ImeToggle) && ime_on;
    if hovered || shifted || ime_lit {
        Color::rgba(0.28, 0.52, 0.82, 0.96)
    } else {
        Color::rgba(0.16, 0.18, 0.24, 0.96)
    }
}

/// Hover/shift color update without rebuilding label strings (pointer dirty path).
pub fn apply_keyboard_hover_colors(out: &mut AdaptedLayout, state: &VirtualKeyboardState) {
    // Paint order: backdrop rect, then (key face rect, label) pairs.
    let expected = 1 + state.hits.len() * 2;
    debug_assert_eq!(
        out.paint.prims.len(),
        expected,
        "keyboard paint order drifted from hit cache (prims={} hits={})",
        out.paint.prims.len(),
        state.hits.len()
    );
    if out.paint.prims.len() != expected {
        return;
    }
    for (i, key) in state.hits.iter().enumerate() {
        let prim_idx = 1 + i * 2;
        out.paint.prims[prim_idx].color = crate::system_ui::paint::to_ui_color(key_face_color(
            key.id,
            state.hover,
            state.shift,
            state.ime_on,
        ));
    }
}

/// Build docked keyboard paint (clears `out`). Hit via [`VirtualKeyboardState::press`].
pub fn build_keyboard_view(out: &mut AdaptedLayout, state: &mut VirtualKeyboardState) {
    out.clear();
    if !state.visible {
        state.ensure_layout();
        return;
    }
    state.ensure_layout();
    let mut view = AdaptedViewBuilder::new(out);
    let [ox, oy, w, kb_h] = state.band;
    view.push_rect(
        Rect::new(ox, oy, w, kb_h),
        Color::rgba(0.07, 0.08, 0.11, 0.94),
    );

    for key in &state.hits {
        let color = key_face_color(key.id, state.hover, state.shift, state.ime_on);
        let [x, y, kw, kh] = key.rect;
        view.push_rect(Rect::new(x, y, kw, kh), color);
        let text_h = (kh * 0.45).max(10.0);
        view.push_label(
            Rect::new(x + 2.0, y + (kh - text_h) * 0.5, kw - 4.0, text_h),
            key_label(key.id, state.shift, state.ime_on, state.ime_on_label),
            Color::rgba(0.95, 0.96, 0.98, 1.0),
            1.6,
        );
    }
}

/// Key-face rects from the hit cache (excludes backdrop) for hit=paint tests.
#[cfg(test)]
pub fn key_face_rects(state: &mut VirtualKeyboardState) -> Vec<([f32; 4], KeyId)> {
    state.ensure_layout();
    state.hits.iter().map(|k| (k.rect, k.id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focused_kb() -> VirtualKeyboardState {
        let mut kb = VirtualKeyboardState::default();
        kb.set_visible(true);
        kb.ensure_layout();
        kb
    }

    fn key_rect(kb: &VirtualKeyboardState, id: KeyId) -> [f32; 4] {
        kb.hits
            .iter()
            .find(|k| k.id == id)
            .map(|k| k.rect)
            .expect("key")
    }

    #[test]
    fn press_a_emits_lowercase() {
        let mut kb = focused_kb();
        let [x, y, w, h] = key_rect(&kb, KeyId::Char('a'));
        assert_eq!(
            kb.press(x + w * 0.5, y + h * 0.5),
            PressResult::Consumed(Some(KeyboardEvent::Text("a".into())))
        );
    }

    #[test]
    fn shift_then_a_emits_uppercase_and_clears_shift() {
        let mut kb = focused_kb();
        let shift = key_rect(&kb, KeyId::Shift);
        let a = key_rect(&kb, KeyId::Char('a'));
        assert_eq!(
            kb.press(shift[0] + 1.0, shift[1] + 1.0),
            PressResult::Consumed(None)
        );
        assert!(kb.shift);
        assert_eq!(
            kb.press(a[0] + 1.0, a[1] + 1.0),
            PressResult::Consumed(Some(KeyboardEvent::Text("A".into())))
        );
        assert!(!kb.shift);
    }

    #[test]
    fn set_pointer_stable_hover_does_not_rebuild_hits() {
        let mut kb = focused_kb();
        let hits_ptr = kb.hits.as_ptr();
        let len = kb.hits.len();
        let [x, y, w, h] = key_rect(&kb, KeyId::Char('a'));
        assert!(kb.set_pointer(x + w * 0.5, y + h * 0.5));
        assert!(!kb.set_pointer(x + w * 0.5, y + h * 0.5));
        assert_eq!(kb.hits.as_ptr(), hits_ptr);
        assert_eq!(kb.hits.len(), len);
    }

    #[test]
    fn hover_dirty_updates_colors_without_relabel() {
        let mut kb = focused_kb();
        let mut layout = AdaptedLayout::default();
        build_keyboard_view(&mut layout, &mut kb);
        let _ = kb.take_paint_dirty(); // bake consumed Full (as SystemUi sync does)
        let label_before = layout.meta[2]
            .label
            .as_ref()
            .map(|l| l.text.as_str().to_owned())
            .expect("first key label");
        let [x, y, w, h] = key_rect(&kb, KeyId::Char('a'));
        assert!(kb.set_pointer(x + w * 0.5, y + h * 0.5));
        assert_eq!(kb.take_paint_dirty(), PaintDirty::Hover);
        apply_keyboard_hover_colors(&mut layout, &kb);
        let label_after = layout.meta[2]
            .label
            .as_ref()
            .map(|l| l.text.as_str())
            .expect("first key label");
        assert_eq!(label_before, label_after);
        assert_eq!(layout.paint.prims.len(), 1 + kb.hits.len() * 2);
    }

    #[test]
    fn key_faces_match_paint_rects() {
        let mut kb = focused_kb();
        let mut layout = AdaptedLayout::default();
        build_keyboard_view(&mut layout, &mut kb);
        let faces = key_face_rects(&mut kb);
        assert!(!faces.is_empty());
        for (rect, _) in &faces {
            let matched = layout.paint.prims.iter().any(|p| p.rect == *rect);
            assert!(matched, "key face {:?} missing from paint", rect);
        }
    }

    #[test]
    fn snap_hits_match_snapped_paint() {
        let mut kb = focused_kb();
        let mut layout = AdaptedLayout::default();
        build_keyboard_view(&mut layout, &mut kb);
        crate::system_ui::paint::snap_adapted_layout_pixels(&mut layout);
        kb.snap_hits_pixels();
        for hit in &kb.hits {
            assert!(
                layout.paint.prims.iter().any(|p| p.rect == hit.rect),
                "snapped hit {:?} missing from snapped paint",
                hit.rect
            );
        }
    }

    #[test]
    fn hidden_builds_empty() {
        let mut kb = VirtualKeyboardState::default();
        let mut layout = AdaptedLayout::default();
        build_keyboard_view(&mut layout, &mut kb);
        assert!(layout.paint.prims.is_empty());
    }

    #[test]
    fn ime_toggle_emits_event_and_label_tracks_chrome() {
        let mut kb = focused_kb();
        let [x, y, w, h] = key_rect(&kb, KeyId::ImeToggle);
        assert_eq!(
            kb.press(x + w * 0.5, y + h * 0.5),
            PressResult::Consumed(Some(KeyboardEvent::ImeToggle))
        );
        assert!(!kb.ime_on);
        kb.set_ime_chrome(true, "한");
        let mut layout = AdaptedLayout::default();
        build_keyboard_view(&mut layout, &mut kb);
        let has_han = layout.meta.iter().any(|m| {
            m.label
                .as_ref()
                .map(|l| l.text.as_str() == "한")
                .unwrap_or(false)
        });
        assert!(has_han, "IME-on face should follow Desktop chrome label");
    }

    #[test]
    fn ime_lang_emits_cycle_profile() {
        let mut kb = focused_kb();
        let [x, y, w, h] = key_rect(&kb, KeyId::ImeLang);
        assert_eq!(
            kb.press(x + w * 0.5, y + h * 0.5),
            PressResult::Consumed(Some(KeyboardEvent::ImeCycleProfile))
        );
    }
}
