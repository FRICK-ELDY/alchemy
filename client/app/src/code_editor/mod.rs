//! Shared Pure-Rust multi-line code editor foundation for Formula DSL and Shader DSL (s-1061).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Pure Rust (`#![forbid(unsafe_code)]`), zero external crates.
//! - Multi-line UTF-8 safe editing buffer (`CodeBuffer`) with caret movement, range selection,
//!   bounded local Undo/Redo, clipboard paste, and fail-closed `MAX_DSL_TEXT_BYTES` enforcement.
//! - Deterministic syntax highlighting (`HighlightCache`) for Formula and Shader DSL with
//!   dirty-line / revision caching that skips re-tokenization and heap allocation on steady frames.
//! - Scrollable viewport, clickable structured diagnostic jump (`L{line}:C{col}`), and
//!   `AdaptedViewBuilder` layout emission shared across Embedded and Detached panel modes.
//!
//! Non-guarantees:
//! - Real-time character-level text CRDT across peers (edits remain local until AST Diff Apply).
//! - External LSP integration, debugger breakpoints, multi-cursor editing, or `Shader` DSL
//!   completion entries (populated in s-1063).

#![forbid(unsafe_code)]

mod buffer;
mod completion;
mod highlight;
mod input;
mod layout;
mod popup_layout;
mod utf8;

pub use highlight::CodeLanguage;
#[cfg(test)]
pub use input::CodeDiagnostic;
pub use input::{CodeEditorKey, CodeEditorModifiers, CodeEditorState};
pub use layout::{push_code_editor_view, CodeEditorBindings, CodeEditorLayoutParams};

#[cfg(test)]
mod tests;
