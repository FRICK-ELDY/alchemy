//! Alchemy UI core — Dash-agnostic layout / interaction / paint (foundation F1 / x00f7).
//!
//! # Guarantees
//! - Same **view** inputs (host state, [`Theme`], [`PanelSize`], `now_ms`) → same
//!   structure in [`PaintList`] + [`HitList`] (deterministic; no wall clock / RNG / I/O).
//! - After `view`, interactive fills are a pure function of [`InteractionState`] via
//!   [`UiFrame::resolve_interactive_colors`] (pointer does not re-run `view`).
//! - No knowledge of Dash pages, GPU, files, threads, or OS time.
//! - `wasm32-unknown-unknown` builds without host glue.
//!
//! # Non-guarantees
//! - Glyph atlas quality / MSDF (→ `ui-text`).
//! - Instanced GPU draw (→ `ui-wgpu` / F2).
//! - Full flex layout engine (no approved layout crate yet; stack only).
//! - `Scroll` [`UiEventKind`] (F1 omitted; see `event` module).
//! - CSS-style backdrop blur / frosted glass sampling (G0 = smoke + SDF radius + edge glow).

#![forbid(unsafe_code)]

mod builder;
mod color;
mod event;
mod interaction;
mod node;
mod paint;
mod resp;
mod style;
mod text;
mod theme;
mod tween;

pub use builder::{BarCall, FieldSize, StackCall, TextCall, UiBuilder, UiFrame};
pub use color::{linear_to_srgb_channel, pack_rgba8, srgb_to_linear_channel, Color};
pub use event::{UiEvent, UiEventKind};
pub use interaction::{InteractionState, PointerButtons, PointerInput};
pub use node::NodeKey;
pub use paint::{
    ControlRole, HitList, HitRect, PaintExtra, PaintIcon, PaintKind, PaintLabel, PaintList,
    PaintPrim, PrimRange,
};
pub use resp::{Breakpoint, Density, PanelSize, Resp};
pub use style::{
    Align, BadgeTone, ButtonVariant, FieldAction, FieldActionButton, Justify, ListRowSpec,
    StatusChipKind, TabItem, TabState, TextColor, TextSize,
};
pub use text::{FixedAdvanceShaper, FontId, LineMetrics, ShapedRun, TextShaper};
pub use theme::{legacy, ColorRoles, MotionTokens, RadiusScale, SpacingScale, TextScale, Theme};
pub use tween::{Ease, TweenProp, TweenSpec, TweenTable, MAX_TWEENS_PER_PANEL};
