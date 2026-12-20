//! Virtual keyboard state, geometry cache, pointer hit-testing, and press event transitions.

use glam::{Mat4, Quat, Vec3};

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
pub(super) struct KeyHit {
    pub(super) id: KeyId,
    /// Canvas xywh.
    pub(super) rect: [f32; 4],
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
    pub(super) band: [f32; 4],
    /// Reused hit buffer — rebuilt only when layout inputs change.
    pub(super) hits: Vec<KeyHit>,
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
