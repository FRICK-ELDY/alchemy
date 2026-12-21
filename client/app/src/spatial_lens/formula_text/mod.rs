//! Spatial Lens Formula text surface state machine and UI panel section (s-912).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Local editing buffer is isolated from published `SceneStore` and is never overwritten
//!   when remote peers mutate the same `FormulaRoot` while the local buffer is dirty.
//! - Structured line/column parse & type diagnostics block Apply fail-closed (zero Ops emitted).
//! - Two-phase Apply state machine (`Idle` -> `AwaitingPhaseA` -> `AwaitingPhaseB` -> `Idle` / `Failed`)
//!   aborts cleanly on Phase A reject and surfaces recovery diagnostics on Phase B reject.
//!
//! Non-guarantees:
//! - Character-level text CRDT, syntax highlighting, code completion, or external IDE/IME bridges.

#![forbid(unsafe_code)]

mod commit;
mod state;
mod ui;

pub use commit::FormulaApplyDispatch;
pub use state::FormulaTextSurfaceState;
pub(crate) use ui::push_formula_text_section;

#[cfg(test)]
mod tests;
