//! UIX Phase B component field IDs (`TextField`, `ModalOverlay`, `GridLayout`, `ContentSizeFitter` · s-1119).
//!
//! Guarantees:
//! - Reserves disjoint `100`-slot bands for ComponentKind `42..=45` (`4200..=4599`).
//!
//! Non-guarantees:
//! - Wire encoding/decoding or validation (see [`crate::edit_field`]).

// --- TextField (ComponentKind = 42 → band 4200..=4299; s-1119) ---
/// TextField UTF-8 text content (`bytes`, ≤ 1024 B, sanitized single-line).
pub const TEXT_FIELD_TEXT: u32 = 4200;
/// TextField UTF-8 placeholder shown when empty (`bytes`, ≤ 256 B).
pub const TEXT_FIELD_PLACEHOLDER: u32 = 4201;
/// TextField maximum character count ceiling (`u32` LE, `1..=1024`; default `256`).
pub const TEXT_FIELD_MAX_CHARS: u32 = 4202;
/// TextField password mask toggle (`u8` bool; `true` renders `*` per char and bypasses IME preedit).
pub const TEXT_FIELD_IS_PASSWORD: u32 = 4203;
/// TextField read-only toggle (`u8` bool; default `false`).
pub const TEXT_FIELD_READ_ONLY: u32 = 4204;
/// TextField text RGBA color (`4×f32` LE in `0.0..=1.0`).
pub const TEXT_FIELD_TEXT_COLOR: u32 = 4205;
/// TextField caret RGBA color (`4×f32` LE in `0.0..=1.0`).
pub const TEXT_FIELD_CARET_COLOR: u32 = 4206;
/// TextField selection highlight RGBA color (`4×f32` LE in `0.0..=1.0`).
pub const TEXT_FIELD_SELECTION_COLOR: u32 = 4207;
/// TextField font size in virtual pixels (`f32` LE, `8.0..=160.0`; default `18.0`).
pub const TEXT_FIELD_FONT_SIZE: u32 = 4208;

// --- ModalOverlay (ComponentKind = 43 → band 4300..=4399; s-1119) ---
/// ModalOverlay active toggle (`u8` bool; when `true`, renders topmost and blocks background hits).
pub const MODAL_OVERLAY_ACTIVE: u32 = 4300;
/// ModalOverlay backdrop dim RGBA color (`4×f32` LE in `0.0..=1.0`).
pub const MODAL_OVERLAY_DIM_COLOR: u32 = 4301;
/// ModalOverlay backdrop click-to-close hint (`u8` bool; default `false`).
pub const MODAL_OVERLAY_CLOSE_ON_BACKDROP: u32 = 4302;
/// ModalOverlay stacking priority among concurrent active modals (`u32` LE, `0..=1000`; default `100`).
pub const MODAL_OVERLAY_Z_ORDER: u32 = 4303;

// --- GridLayout (ComponentKind = 44 → band 4400..=4499; s-1119) ---
/// GridLayout cell dimensions and gaps `[cell_w, cell_h, spacing_x, spacing_y]` (`4×f32` LE).
pub const GRID_LAYOUT_CELL_SIZE: u32 = 4400;
/// GridLayout inner padding `[top, right, bottom, left]` (`4×f32` LE, `0.0..=512.0`).
pub const GRID_LAYOUT_PADDING: u32 = 4401;
/// GridLayout fixed column count (`u32` LE, `0..=64`; `0` = auto-fit from container width).
pub const GRID_LAYOUT_COLUMNS: u32 = 4402;
/// GridLayout cell alignment (`u32` LE enum: `0 = Start`, `1 = Center`, `2 = End`, `3 = Stretch`).
pub const GRID_LAYOUT_ALIGN: u32 = 4403;

// --- ContentSizeFitter (ComponentKind = 45 → band 4500..=4599; s-1119) ---
/// ContentSizeFitter horizontal fit mode (`u32` LE enum: `0 = Unconstrained`, `1 = MinSize`, `2 = PreferredSize`).
pub const CONTENT_SIZE_FITTER_HORIZONTAL: u32 = 4500;
/// ContentSizeFitter vertical fit mode (`u32` LE enum: `0 = Unconstrained`, `1 = MinSize`, `2 = PreferredSize`).
pub const CONTENT_SIZE_FITTER_VERTICAL: u32 = 4501;
