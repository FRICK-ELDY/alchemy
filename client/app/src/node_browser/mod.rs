//! Spatial `NodeBrowser` panel and `FluxTool` node spawn module (s-1059).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Provides deterministic category navigation, search, domain switching, `AdaptedViewBuilder`
//!   panel layout, shared `NodeBrowser` Slot prefab spawning, and fail-closed `FormulaNode`
//!   spatial prefab generation.
//!
//! Non-guarantees:
//! - `Shader` node spawning (s-1063) or port auto-pull / wire cutting (s-1060).

#![forbid(unsafe_code)]

// 未結線 (s-1059): Desktop/XR 描画ループおよび FluxTool Primary 結線は後続スライスで接続
#[allow(dead_code)]
mod layout;
// 未結線 (s-1059): FluxTool Primary からの空間ノードスポーン結線は後続スライスで接続
#[allow(dead_code)]
mod prefab;
mod spawn;
// 未結線 (s-1059): パネル状態機械のライブ入力結線は後続スライスで接続
#[allow(dead_code)]
mod state;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use layout::{
    build_node_browser_view, hit_test_node_browser, NodeBrowserHitAction, NodeBrowserHitRegion,
    PANEL_H, PANEL_W,
};
#[allow(unused_imports)]
pub use prefab::{build_formula_node_spawn_prefab, NodeSpawnAuthContext};
#[allow(unused_imports)]
pub use spawn::{
    build_shared_node_browser_prefab, find_live_node_browser_slot,
    publish_spawn_shared_node_browser, spawn_shared_node_browser, NODE_BROWSER_DEFAULT_HEIGHT_M,
    NODE_BROWSER_DEFAULT_RES_X, NODE_BROWSER_DEFAULT_RES_Y, NODE_BROWSER_DEFAULT_WIDTH_M,
    NODE_BROWSER_SLOT_NAME,
};
#[allow(unused_imports)]
pub use state::{
    category_path_hash_slices, port_type_badge_color, NodeBrowserListing, NodeBrowserState,
};
