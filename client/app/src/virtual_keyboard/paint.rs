//! Paint view builder and hover-color fast path for [`VirtualKeyboardState`].

use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};
use crate::system_ui::{Color, Rect};

use super::state::{KeyId, VirtualKeyboardState};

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
