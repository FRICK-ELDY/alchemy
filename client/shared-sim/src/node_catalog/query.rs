//! Deterministic category hierarchy traversal and search queries over `NodeCatalog` (s-1056).
//!
//! Guarantees:
//! - [`node_category_children`] / [`node_category_children_from`] return unique, sorted direct
//!   subcategories and direct entries under a category prefix (empty segments fail closed).
//! - [`search_node_catalog`] performs deterministic ASCII case-insensitive matching over
//!   `display_name`, `dsl_symbol`, `key`, `aliases`, and `category_path`, ranked by match quality
//!   (exact > prefix > substring) with deterministic `(display_name, key)` tie-breaking.
//! - [`lookup_node_entry`] resolves any registered entry by its unique stable key.
//!
//! Non-guarantees:
//! - Fuzzy edit-distance scoring or locale-specific Unicode case folding.

#![forbid(unsafe_code)]

use super::entry::{NodeCatalogEntry, NodeDomain};
use super::formula::FORMULA_NODE_CATALOG;

/// Empty placeholder catalog for [`NodeDomain::Shader`] until s-1063 populates Shader nodes.
static SHADER_NODE_CATALOG: &[NodeCatalogEntry] = &[];

/// Deterministic listing of direct child categories and direct node entries under a
/// [`NodeCatalogEntry::category_path`] prefix.
#[derive(Clone, Default)]
pub struct NodeCategoryChildren {
    /// Unique non-empty direct child category names sorted lexicographically ascending.
    pub subcategories: Vec<&'static str>,
    /// Unique direct entries whose `category_path == prefix`, sorted by `(display_name, key)`.
    pub entries: Vec<&'static NodeCatalogEntry>,
}

impl std::fmt::Debug for NodeCategoryChildren {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeCategoryChildren")
            .field("subcategories", &self.subcategories)
            .field(
                "entries",
                &self
                    .entries
                    .iter()
                    .map(|e| (e.key, e.display_name))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl NodeCategoryChildren {
    /// True when neither direct subcategories nor direct entries exist under this prefix.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.subcategories.is_empty() && self.entries.is_empty()
    }
}

/// Return all registered static catalog entries for `domain`.
#[inline]
#[must_use]
pub const fn catalog_entries(domain: NodeDomain) -> &'static [NodeCatalogEntry] {
    match domain {
        NodeDomain::Formula => FORMULA_NODE_CATALOG,
        NodeDomain::Shader => SHADER_NODE_CATALOG,
    }
}

/// Look up a single catalog entry across all domains by its unique stable `key`.
#[must_use]
pub fn lookup_node_entry(key: &str) -> Option<&'static NodeCatalogEntry> {
    if key.is_empty() {
        return None;
    }
    FORMULA_NODE_CATALOG
        .iter()
        .chain(SHADER_NODE_CATALOG.iter())
        .find(|e| e.key == key)
}

/// Derive direct child categories and direct entries under `prefix` from an arbitrary entry slice.
///
/// Fail-closed: entries with empty `category_path` or empty segments are ignored, and a `prefix`
/// containing an empty segment yields an empty listing.
#[must_use]
pub fn node_category_children_from(
    entries: &'static [NodeCatalogEntry],
    prefix: &[&str],
) -> NodeCategoryChildren {
    if prefix.iter().any(|seg| seg.is_empty()) {
        return NodeCategoryChildren::default();
    }
    let mut subcategories = Vec::new();
    let mut direct = Vec::new();
    for entry in entries {
        let path = entry.category_path;
        if path.is_empty() || path.iter().any(|seg| seg.is_empty()) {
            continue;
        }
        if path.len() < prefix.len() || &path[..prefix.len()] != prefix {
            continue;
        }
        if path.len() == prefix.len() {
            direct.push(entry);
        } else {
            subcategories.push(path[prefix.len()]);
        }
    }
    subcategories.sort_unstable();
    subcategories.dedup();
    direct.sort_unstable_by(|a, b| {
        a.key
            .cmp(b.key)
            .then_with(|| a.display_name.cmp(b.display_name))
    });
    direct.dedup_by_key(|e| e.key);
    direct.sort_unstable_by(|a, b| {
        a.display_name
            .cmp(b.display_name)
            .then_with(|| a.key.cmp(b.key))
    });
    NodeCategoryChildren {
        subcategories,
        entries: direct,
    }
}

/// Derive direct child categories and direct entries under `prefix` for `domain`.
#[inline]
#[must_use]
pub fn node_category_children(domain: NodeDomain, prefix: &[&str]) -> NodeCategoryChildren {
    node_category_children_from(catalog_entries(domain), prefix)
}

/// Deterministic ASCII case-insensitive substring search over `entries`.
///
/// Empty/whitespace-only queries return all entries sorted by `(display_name, key)`.
#[must_use]
pub fn search_node_catalog_from(
    entries: &'static [NodeCatalogEntry],
    query: &str,
) -> Vec<&'static NodeCatalogEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut all: Vec<&'static NodeCatalogEntry> = entries.iter().collect();
        all.sort_unstable_by(|a, b| {
            a.display_name
                .cmp(b.display_name)
                .then_with(|| a.key.cmp(b.key))
        });
        return all;
    }

    let needle = trimmed.as_bytes();
    let mut ranked: Vec<(u8, &'static NodeCatalogEntry)> = entries
        .iter()
        .filter_map(|e| match_rank(e, needle).map(|rank| (rank, e)))
        .collect();

    ranked.sort_unstable_by(|(ra, a), (rb, b)| {
        ra.cmp(rb)
            .then_with(|| a.display_name.cmp(b.display_name))
            .then_with(|| a.key.cmp(b.key))
    });
    ranked.into_iter().map(|(_, e)| e).collect()
}

/// Deterministic ASCII case-insensitive substring search over `domain`.
#[inline]
#[must_use]
pub fn search_node_catalog(domain: NodeDomain, query: &str) -> Vec<&'static NodeCatalogEntry> {
    search_node_catalog_from(catalog_entries(domain), query)
}

fn match_rank(entry: &NodeCatalogEntry, needle: &[u8]) -> Option<u8> {
    let mut best: Option<u8> = None;
    let mut consider = |haystack: &str, exact_rank: u8, prefix_rank: u8, substr_rank: u8| {
        let h = haystack.as_bytes();
        if h.len() < needle.len() {
            return;
        }
        let rank = if h.len() == needle.len() && h.eq_ignore_ascii_case(needle) {
            exact_rank
        } else if h[..needle.len()].eq_ignore_ascii_case(needle) {
            prefix_rank
        } else if h
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
        {
            substr_rank
        } else {
            return;
        };
        best = Some(match best {
            Some(prev) => prev.min(rank),
            None => rank,
        });
    };

    consider(entry.display_name, 0, 2, 4);
    if let Some(sym) = entry.dsl_symbol {
        consider(sym, 0, 2, 4);
    }
    for &alias in entry.aliases {
        consider(alias, 1, 3, 5);
    }
    for &seg in entry.category_path {
        consider(seg, 6, 7, 8);
    }
    consider(entry.key, 9, 10, 11);
    best
}
