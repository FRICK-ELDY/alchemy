//! XR OS IME candidate strip (x0102).
//!
//! Guarantees: AdaptedLayout cells with hit=paint; head-locked board pose above
//! the official KB; click yields candidate index only (no HomeField knowledge).
//! Non-guarantees: TSF chrome parity; hover partial prim update; Desktop on-screen strip.

#![forbid(unsafe_code)]

use glam::{Mat4, Quat, Vec3};

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};
use crate::virtual_keyboard::{keyboard_board_size, keyboard_board_world_matrix};

/// Candidate strip canvas (independent of Dash / KB).
pub const CAND_CANVAS_W: f32 = 960.0;
pub const CAND_CANVAS_H: f32 = 72.0;
/// Board height in meters; width follows canvas aspect.
pub const CAND_BOARD_H_M: f32 = 0.10;

const BG: Color = Color::rgba(0.08, 0.10, 0.14, 0.94);
const CELL: Color = Color::rgba(0.16, 0.20, 0.28, 0.96);
const CELL_SEL: Color = Color::rgba(0.28, 0.42, 0.62, 0.98);
const TEXT: Color = Color::rgba(0.92, 0.94, 0.96, 1.0);

/// World size matching [`CAND_CANVAS_W`]×[`CAND_CANVAS_H`].
pub fn candidates_board_size() -> (f32, f32) {
    let h = CAND_BOARD_H_M;
    let w = h * (CAND_CANVAS_W / CAND_CANVAS_H.max(1.0));
    (w, h)
}

/// Head-locked candidate strip just above the official KB board.
pub fn candidates_board_world_matrix(head_pos: Vec3, head_orient: Quat) -> Mat4 {
    let kb = keyboard_board_world_matrix(head_pos, head_orient);
    let (_, kb_h) = keyboard_board_size();
    let (_, cand_h) = candidates_board_size();
    // Lift center from KB center by half KB + gap + half cand.
    let up = head_orient * Vec3::Y;
    let gap = 0.03;
    let lift = kb_h * 0.5 + gap + cand_h * 0.5;
    let kb_center = kb.transform_point3(Vec3::ZERO);
    let center = kb_center + up * lift;
    Mat4::from_rotation_translation(head_orient, center)
}

#[derive(Clone, Copy, Debug)]
struct CandHit {
    index: u32,
    rect: [f32; 4],
}

/// Retained candidate strip geometry + hover.
#[derive(Clone, Debug, Default)]
pub struct CandidatesState {
    pub visible: bool,
    pub hover: Option<u32>,
    hits: Vec<CandHit>,
    labels: Vec<String>,
    selected: Option<u32>,
    dirty: bool,
}

impl CandidatesState {
    pub fn set_candidates(&mut self, labels: &[String], selected: Option<u32>) {
        let same = self.labels == labels && self.selected == selected;
        if same {
            return;
        }
        self.labels = labels.to_vec();
        self.selected = selected;
        // Empty decode placeholders do not count as a visible strip.
        self.visible = self.labels.iter().any(|s| !s.is_empty());
        if !self.visible {
            self.hover = None;
            self.hits.clear();
        }
        self.dirty = true;
    }

    pub fn clear(&mut self) {
        if !self.visible && self.labels.is_empty() && self.hits.is_empty() {
            return;
        }
        self.visible = false;
        self.hover = None;
        self.labels.clear();
        self.selected = None;
        self.hits.clear();
        self.dirty = true;
    }

    pub fn needs_paint(&self) -> bool {
        self.dirty
    }

    pub fn take_dirty(&mut self) -> bool {
        let d = self.dirty;
        self.dirty = false;
        d
    }

    pub fn set_pointer(&mut self, px: f32, py: f32) -> bool {
        if !self.visible {
            return false;
        }
        let hit = self.hit_index(px, py);
        if hit != self.hover {
            self.hover = hit;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn clear_pointer(&mut self) -> bool {
        if self.hover.take().is_some() {
            self.dirty = true;
            true
        } else {
            false
        }
    }

    /// `Some(index)` when a cell was clicked.
    pub fn press(&self, px: f32, py: f32) -> Option<u32> {
        self.hit_index(px, py)
    }

    fn hit_index(&self, px: f32, py: f32) -> Option<u32> {
        self.hits.iter().find_map(|h| {
            let [x, y, w, hh] = h.rect;
            (px >= x && px < x + w && py >= y && py < y + hh).then_some(h.index)
        })
    }

    fn rebuild_hits(&mut self) {
        self.hits.clear();
        // Skip empty decode placeholders in layout/hit; keep OS index on each cell.
        let visible: Vec<u32> = self
            .labels
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .take(8)
            .map(|(i, _)| i as u32)
            .collect();
        if visible.is_empty() {
            return;
        }
        let n = visible.len();
        let pad = 8.0;
        let gap = 6.0;
        let cell_w = (CAND_CANVAS_W - pad * 2.0 - gap * (n.saturating_sub(1) as f32)) / n as f32;
        let cell_h = CAND_CANVAS_H - pad * 2.0;
        for (slot, &os_index) in visible.iter().enumerate() {
            let x = pad + slot as f32 * (cell_w + gap);
            self.hits.push(CandHit {
                index: os_index,
                rect: [x, pad, cell_w, cell_h],
            });
        }
    }
}

/// Build paint+hit for the candidate strip. Call after [`CandidatesState::set_candidates`].
pub fn build_candidates_view(out: &mut AdaptedLayout, state: &mut CandidatesState) {
    out.clear();
    if !state.visible || state.labels.is_empty() {
        state.hits.clear();
        state.dirty = false;
        return;
    }
    state.rebuild_hits();
    if state.hits.is_empty() {
        // All labels were empty placeholders — no strip to show.
        state.visible = false;
        state.dirty = false;
        return;
    }
    let mut b = AdaptedViewBuilder::new(out);
    b.push_rect(Rect::new(0.0, 0.0, CAND_CANVAS_W, CAND_CANVAS_H), BG);
    for (slot, h) in state.hits.iter().enumerate() {
        let label = state
            .labels
            .get(h.index as usize)
            .map(String::as_str)
            .unwrap_or("");
        let selected = state.selected == Some(h.index) || state.hover == Some(h.index);
        let color = if selected { CELL_SEL } else { CELL };
        let [x, y, w, hh] = h.rect;
        let r = Rect::new(x, y, w, hh);
        b.push_rect(r, color);
        // Display 1-based packed slot number; `h.index` remains the OS candidate index for select.
        let caption = format!("{}. {label}", slot + 1);
        b.push_label(
            Rect::new(x + 6.0, y + hh * 0.28, w - 12.0, hh * 0.5),
            &caption,
            TEXT,
            1.2,
        );
        // Hits live on CandidatesState (KeyId-style); no WidgetId (x0101 pattern).
    }
    state.dirty = false;
}

/// Face rects for hit=paint contract tests.
#[cfg(test)]
pub fn candidate_face_rects(state: &CandidatesState) -> Vec<([f32; 4], u32)> {
    state.hits.iter().map(|h| (h.rect, h.index)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_equals_paint_rects() {
        let mut state = CandidatesState::default();
        state.set_candidates(&["亜".into(), "阿".into(), "哇".into()], Some(0));
        let mut view = AdaptedLayout::default();
        build_candidates_view(&mut view, &mut state);
        let faces = candidate_face_rects(&state);
        let paint: Vec<[f32; 4]> = view.paint.prims.iter().map(|p| p.rect).collect();
        assert!(!faces.is_empty());
        for (rect, _) in &faces {
            assert!(
                paint.iter().any(|p| p == rect),
                "candidate face {rect:?} missing from paint"
            );
        }
        assert_eq!(
            state.press(faces[1].0[0] + 1.0, faces[1].0[1] + 1.0),
            Some(1)
        );
    }

    #[test]
    fn empty_placeholders_skipped_but_os_index_preserved() {
        let mut state = CandidatesState::default();
        // OS indices 0=empty, 1=阿, 2=empty, 3=哇
        state.set_candidates(
            &[String::new(), "阿".into(), String::new(), "哇".into()],
            Some(1),
        );
        let mut view = AdaptedLayout::default();
        build_candidates_view(&mut view, &mut state);
        let faces = candidate_face_rects(&state);
        assert_eq!(faces.len(), 2);
        assert_eq!(faces[0].1, 1);
        assert_eq!(faces[1].1, 3);
        assert_eq!(
            state.press(faces[0].0[0] + 1.0, faces[0].0[1] + 1.0),
            Some(1)
        );
    }
}
