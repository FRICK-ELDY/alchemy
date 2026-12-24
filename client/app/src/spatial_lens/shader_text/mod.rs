//! Spatial Lens Shader text surface state machine and UI panel section (s-1051).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Delegates multi-line editing, syntax highlighting, scrolling, and diagnostic jump to
//!   [`crate::code_editor::CodeEditorState`] (`CodeLanguage::Shader`).
//! - Local editing buffer is isolated from published `SceneStore` and is never overwritten
//!   when remote peers mutate the same `ShaderRoot` while the local buffer is dirty.
//! - Structured 1-based `(line, col)` parse/type/budget diagnostics block Apply fail-closed
//!   (zero Ops emitted).
//! - Two-phase Apply state machine (`Idle` -> `AwaitingPhaseA` -> `AwaitingPhaseB` -> `Idle` / `Failed`)
//!   aborts cleanly on Phase A reject and surfaces recovery diagnostics on Phase B reject.
//! - Provides one-click built-in standard lilToon / PBS Shader DSL template expansion.
//!
//! Non-guarantees:
//! - Character-level text CRDT, 3D spatial Shader node wire editing (see s-1052),
//!   or `NodeCatalog` Shader completion popup (see s-1063).

#![forbid(unsafe_code)]

mod commit;
mod state;
mod ui;

pub use commit::ShaderApplyDispatch;
pub use state::ShaderTextSurfaceState;
pub(crate) use ui::{pack_detached_shader_code_editor_panel, push_shader_text_section};

#[cfg(test)]
mod tests;
