//! Official virtual keyboard — Active Focus text producer (x0101 / x0102).
//!
//! Guarantees: QWERTY + digits emit [`KeyboardEvent`] only; no HomeField / auth knowledge;
//! hit rects match paint key faces; pointer/hit uses a reused geometry cache (no per-frame alloc);
//! XR presents this as a **separate** head-locked board (not Dash chrome);
//! `KeyId::ImeToggle` = open/close current OS IME profile; `KeyId::ImeLang` = cycle
//! installed input languages. Toggle labels come from Desktop snapshot (script-agnostic).
//! Non-guarantees: Desktop on-screen KB; OS/OpenXR system KB; CJK candidate chrome inside KB;
//! user-authored KB mount (Fc/U2); flick / thumb layouts; WidgetId registration (KeyId path).

#![forbid(unsafe_code)]

mod paint;
mod state;
#[cfg(test)]
mod tests;

pub use paint::{apply_keyboard_hover_colors, build_keyboard_view};
pub use state::{
    keyboard_board_size, keyboard_board_world_matrix, KeyboardEvent, PaintDirty, PressResult,
    VirtualKeyboardState, KB_CANVAS_H, KB_CANVAS_W,
};

#[cfg(test)]
pub use paint::key_face_rects;
#[cfg(test)]
pub use state::KeyId;
