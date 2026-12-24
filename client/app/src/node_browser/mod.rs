//! Spatial `NodeBrowser` panel and `FluxTool` node spawn module (s-1059).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Provides deterministic category navigation, search, domain switching, `AdaptedViewBuilder`
//!   panel layout, shared `NodeBrowser` Slot prefab spawning, and fail-closed `FormulaNode`
//!   spatial prefab generation.
//!
//! Non-guarantees:
//! - Port auto-pull / wire cutting (see `dual_editor/interact/`).

#![forbid(unsafe_code)]

mod layout;
mod prefab;
mod runtime;
mod spawn;
mod state;

#[cfg(test)]
mod contact_gaze_tests;
#[cfg(test)]
mod runtime_tests;
#[cfg(test)]
mod shader_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub use layout::{build_node_browser_view, hit_test_node_browser, NodeBrowserHitAction};
pub use prefab::NodeSpawnAuthContext;
#[cfg(test)]
pub use prefab::{build_formula_node_spawn_prefab, build_node_spawn_prefab};
pub use runtime::{NodeBrowserClickOutcome, NodeBrowserController};
#[cfg(test)]
pub use spawn::{
    build_shared_node_browser_prefab, NODE_BROWSER_DEFAULT_HEIGHT_M, NODE_BROWSER_DEFAULT_RES_X,
    NODE_BROWSER_DEFAULT_RES_Y, NODE_BROWSER_DEFAULT_WIDTH_M,
};
pub use spawn::{publish_spawn_shared_node_browser, spawn_shared_node_browser};
#[cfg(test)]
pub use state::{NodeBrowserListing, NodeBrowserState};
