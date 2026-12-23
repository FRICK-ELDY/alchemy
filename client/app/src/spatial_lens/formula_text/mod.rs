//! Spatial Lens Formula text surface state machine and UI panel section (s-912 / s-1061).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Delegates multi-line editing, syntax highlighting, scrolling, and diagnostic jump to
//!   [`crate::code_editor::CodeEditorState`] (`CodeLanguage::Formula`).
//! - Local editing buffer is isolated from published `SceneStore` and is never overwritten
//!   when remote peers mutate the same `FormulaRoot` while the local buffer is dirty.
//! - Structured line/column parse & type diagnostics block Apply fail-closed (zero Ops emitted).
//! - Two-phase Apply state machine (`Idle` -> `AwaitingPhaseA` -> `AwaitingPhaseB` -> `Idle` / `Failed`)
//!   aborts cleanly on Phase A reject and surfaces recovery diagnostics on Phase B reject.
//! - Supports both Inspector-embedded and side-by-side Detached code editor panel display modes.
//!
//! Non-guarantees:
//! - Character-level text CRDT, external LSP/IDE bridges, or `NodeCatalog` completion popup (s-1062).

#![forbid(unsafe_code)]

mod commit;
mod state;
mod ui;

pub use commit::FormulaApplyDispatch;
pub use state::FormulaTextSurfaceState;
pub(crate) use ui::{pack_detached_code_editor_panel, push_formula_text_section};

#[cfg(test)]
mod tests;
