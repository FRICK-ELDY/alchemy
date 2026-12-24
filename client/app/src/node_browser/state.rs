//! Deterministic state machine for the `NodeBrowser` spatial panel (s-1059).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`) with deterministic category drill-down, breadcrumb
//!   navigation, incremental ASCII case-insensitive search, domain switching (`Formula` / `Shader`),
//!   and selected node key retention.
//! - Rejects empty category segments and non-existent category/node keys fail-closed.
//! - Produces stable FNV-1a 32-bit `NODE_BROWSER_CATEGORY_HASH` (`0` for root).
//!
//! Non-guarantees:
//! - GPU rendering or hit-test layout (see `layout.rs`).
//! - Prefab construction or Zenoh network publishing (see `spawn.rs` / `prefab.rs`).

use alchemy_shared_sim::{
    lookup_node_entry, node_category_children, search_node_catalog, FormulaValueType,
    NodeCatalogEntry, NodeDomain, NodePortType, ShaderValueType,
};

/// Visible contents of the `NodeBrowser` panel for the current domain, category path, and query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeBrowserListing {
    /// Hierarchical browse view (when search query is empty).
    Browse {
        /// Direct child category names under the current path (sorted ascending).
        subcategories: Vec<&'static str>,
        /// Nodes directly inside the current category path.
        entries: Vec<&'static NodeCatalogEntry>,
    },
    /// Flat ranked search results (when search query is non-empty).
    Search {
        /// Matching entries ordered by exact > prefix > substring rank.
        entries: Vec<&'static NodeCatalogEntry>,
    },
}

/// Interactive state for one `NodeBrowser` panel instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeBrowserState {
    domain: NodeDomain,
    category_path: Vec<&'static str>,
    search_query: String,
    selected_key: Option<&'static str>,
    is_open: bool,
}

impl Default for NodeBrowserState {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeBrowserState {
    /// Construct a fresh `NodeBrowserState` rooted at `NodeDomain::Formula`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            domain: NodeDomain::Formula,
            category_path: Vec::new(),
            search_query: String::new(),
            selected_key: None,
            is_open: false,
        }
    }

    /// Whether the panel is currently open.
    #[cfg(test)]
    #[inline]
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// Open or close the panel.
    pub fn set_open(&mut self, open: bool) {
        self.is_open = open;
    }

    /// Active catalog domain (`Formula` or `Shader`).
    #[inline]
    #[must_use]
    pub fn domain(&self) -> NodeDomain {
        self.domain
    }

    /// Current category breadcrumb segments (empty slice = root).
    #[inline]
    #[must_use]
    pub fn category_path(&self) -> &[&'static str] {
        &self.category_path
    }

    /// Current incremental search query.
    #[inline]
    #[must_use]
    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    /// Currently selected catalog node key, if any.
    #[inline]
    #[must_use]
    pub fn selected_key(&self) -> Option<&'static str> {
        self.selected_key
    }

    /// Resolve the currently selected [`NodeCatalogEntry`] from the static catalog.
    #[must_use]
    pub fn selected_entry(&self) -> Option<&'static NodeCatalogEntry> {
        self.selected_key.and_then(lookup_node_entry)
    }

    /// Switch active domain (`Formula` / `Shader`).
    ///
    /// Resets category navigation and search query; clears `selected_key` if it belongs to another
    /// domain.
    pub fn set_domain(&mut self, domain: NodeDomain) {
        if self.domain == domain {
            return;
        }
        self.domain = domain;
        self.category_path.clear();
        self.search_query.clear();
        if let Some(entry) = self.selected_entry() {
            if entry.domain != domain {
                self.selected_key = None;
            }
        }
    }

    /// Drill down into a direct child category segment.
    ///
    /// Returns `false` fail-closed when `segment` is empty or does not exist under the current
    /// category path in the active domain.
    pub fn enter_category(&mut self, segment: &str) -> bool {
        if segment.is_empty() {
            return false;
        }
        let children = node_category_children(self.domain, &self.category_path);
        let Some(&static_seg) = children.subcategories.iter().find(|&&s| s == segment) else {
            return false;
        };
        self.category_path.push(static_seg);
        self.search_query.clear();
        true
    }

    /// Navigate up one breadcrumb level. Returns `false` when already at root.
    #[cfg(test)]
    pub fn navigate_up(&mut self) -> bool {
        self.category_path.pop().is_some()
    }

    /// Jump directly to breadcrumb `depth` (`0` = root).
    pub fn navigate_to_depth(&mut self, depth: usize) {
        self.category_path.truncate(depth);
    }

    /// Return to the root category of the active domain.
    #[cfg(test)]
    pub fn navigate_root(&mut self) {
        self.category_path.clear();
    }

    /// Update the incremental search query (trimmed of control characters).
    #[cfg(test)]
    pub fn set_search_query(&mut self, query: impl Into<String>) {
        let raw = query.into();
        self.search_query = raw.chars().filter(|c| !c.is_control()).take(64).collect();
    }

    /// Clear the incremental search query.
    pub fn clear_search(&mut self) {
        self.search_query.clear();
    }

    /// Select a node by its canonical catalog key.
    ///
    /// Returns `false` fail-closed if `key` does not exist in the active domain.
    pub fn select_node(&mut self, key: &str) -> bool {
        let Some(entry) = lookup_node_entry(key) else {
            return false;
        };
        if entry.domain != self.domain {
            return false;
        }
        self.selected_key = Some(entry.key);
        true
    }

    /// Clear the currently selected node.
    pub fn clear_selection(&mut self) {
        self.selected_key = None;
    }

    /// Compute the deterministic visible listing for the current state.
    #[must_use]
    pub fn visible_listing(&self) -> NodeBrowserListing {
        let q = self.search_query.trim();
        if !q.is_empty() {
            return NodeBrowserListing::Search {
                entries: search_node_catalog(self.domain, q),
            };
        }
        let children = node_category_children(self.domain, &self.category_path);
        NodeBrowserListing::Browse {
            subcategories: children.subcategories,
            entries: children.entries,
        }
    }

    /// Stable FNV-1a 32-bit hash of the current category path (`0` = root) for
    /// `edit_field_id::NODE_BROWSER_CATEGORY_HASH`.
    #[must_use]
    pub fn category_path_hash(&self) -> u32 {
        category_path_hash_slices(&self.category_path)
    }
}

/// Compute a deterministic FNV-1a 32-bit hash for a category path (`0` for root, non-zero for
/// non-empty paths).
#[must_use]
pub fn category_path_hash_slices(path: &[&str]) -> u32 {
    if path.is_empty() {
        return 0;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for (idx, seg) in path.iter().enumerate() {
        if idx > 0 {
            hash ^= b'/' as u32;
            hash = hash.wrapping_mul(0x0100_0193);
        }
        for &b in seg.as_bytes() {
            hash ^= b as u32;
            hash = hash.wrapping_mul(0x0100_0193);
        }
    }
    if hash == 0 {
        1
    } else {
        hash
    }
}

/// Distinct RGBA color badge for each [`NodePortType`] shown on `NodeBrowser` node cards.
#[must_use]
pub const fn port_type_badge_color(port_type: NodePortType) -> [f32; 4] {
    match port_type {
        NodePortType::Impulse => [0.95, 0.78, 0.20, 1.0],
        NodePortType::AnyData => [0.78, 0.80, 0.85, 1.0],
        NodePortType::Formula(FormulaValueType::Bool) => [0.90, 0.30, 0.35, 1.0],
        NodePortType::Formula(FormulaValueType::I32) => [0.30, 0.75, 0.45, 1.0],
        NodePortType::Formula(FormulaValueType::F32) => [0.28, 0.72, 0.95, 1.0],
        NodePortType::Formula(FormulaValueType::Vec3) => [0.55, 0.62, 0.98, 1.0],
        NodePortType::Formula(FormulaValueType::Quat) => [0.76, 0.48, 0.96, 1.0],
        NodePortType::Formula(FormulaValueType::EntityRef) => [0.40, 0.85, 0.78, 1.0],
        NodePortType::Formula(FormulaValueType::ComponentRef) => [0.96, 0.52, 0.74, 1.0],
        NodePortType::Shader(ShaderValueType::Float) => [0.28, 0.72, 0.95, 1.0],
        NodePortType::Shader(ShaderValueType::Vec2) => [0.34, 0.84, 0.76, 1.0],
        NodePortType::Shader(ShaderValueType::Vec3) => [0.55, 0.62, 0.98, 1.0],
        NodePortType::Shader(ShaderValueType::Vec4) => [0.76, 0.48, 0.96, 1.0],
        NodePortType::Shader(ShaderValueType::Color) => [0.98, 0.64, 0.30, 1.0],
        NodePortType::Shader(ShaderValueType::Texture2D) => [0.96, 0.40, 0.68, 1.0],
        NodePortType::Shader(ShaderValueType::SurfaceOutput) => [0.38, 0.90, 0.48, 1.0],
    }
}
