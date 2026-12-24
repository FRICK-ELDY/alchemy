//! Shared Formula / Shader hierarchical `NodeCatalog` foundation (s-1056).
//!
//! Guarantees:
//! - Pure Rust, `#![forbid(unsafe_code)]`, zero external crate dependencies.
//! - Single static catalog SSoT shared by 3D node editors, `NodeBrowser`, `FluxTool`, and DSL
//!   completion/formatting across [`NodeDomain::Formula`] and [`NodeDomain::Shader`].
//! - Compile-time and unit-tested 1:1 coverage of every [`crate::dual_ast::FormulaOp`] variant
//!   with unique keys, non-empty category paths, and port specs aligned with `formula_connect`.
//! - Deterministic category hierarchy listing and ASCII case-insensitive substring search.
//!
//! Non-guarantees:
//! - Spatial `NodeBrowser` UI or `FluxTool` prefab spawning (see `client/app/src/node_browser/`).

#![forbid(unsafe_code)]

mod completion;
mod entry;
mod formula;
mod formula_core;
mod formula_ext;
mod formula_ports;
mod query;
mod shader;
mod shader_ports;
mod shader_surface;

#[cfg(test)]
mod tests;

pub use completion::{
    complete_dsl_symbols, complete_dsl_symbols_from, dsl_templates, format_node_insert_text,
    format_node_signature, lookup_dsl_template, DslTemplate, NodeCompletionCandidate,
    FORMULA_DSL_TEMPLATES, SHADER_DSL_TEMPLATES,
};
pub use entry::{
    NodeCatalogEntry, NodeDomain, NodePayloadSpec, NodePortLane, NodePortSpec, NodePortType,
};
pub use formula::{formula_catalog_entry, FORMULA_NODE_CATALOG};
pub use query::{
    catalog_entries, lookup_node_entry, node_category_children, node_category_children_from,
    search_node_catalog, search_node_catalog_from, NodeCategoryChildren,
};
pub use shader::{shader_catalog_entry, SHADER_NODE_CATALOG};
