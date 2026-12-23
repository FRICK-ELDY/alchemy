//! Static `FormulaOp` catalog table covering all 51 Formula operations 1:1 (s-1056).
//!
//! Guarantees:
//! - [`FORMULA_NODE_CATALOG`] is indexed 1:1 by `FormulaOp as usize` (`0..=50`), verified at
//!   compile time by a `const` invariant block.
//! - Every entry declares non-empty `category_path`, unique `key`, and port specifications
//!   matching `dual_ast::op_data_input_count` / `op_has_data_out` / `op_has_impulse_*`.
//!
//! Non-guarantees:
//! - Flow-control (`If`/`Sequence`/`Delay`) or `Display` nodes (added in s-1057).

#![forbid(unsafe_code)]

use crate::dual_ast::FormulaOp;

use super::entry::{NodeCatalogEntry, NodePayloadSpec};
use super::formula_core::CORE_FORMULA_ENTRIES;
use super::formula_ext::EXT_FORMULA_ENTRIES;

const TOTAL_FORMULA_ENTRIES: usize = CORE_FORMULA_ENTRIES.len() + EXT_FORMULA_ENTRIES.len();

const fn concat_formula_entries() -> [NodeCatalogEntry; TOTAL_FORMULA_ENTRIES] {
    let mut out = [CORE_FORMULA_ENTRIES[0]; TOTAL_FORMULA_ENTRIES];
    let mut i = 0;
    while i < CORE_FORMULA_ENTRIES.len() {
        out[i] = CORE_FORMULA_ENTRIES[i];
        i += 1;
    }
    let mut j = 0;
    while j < EXT_FORMULA_ENTRIES.len() {
        out[CORE_FORMULA_ENTRIES.len() + j] = EXT_FORMULA_ENTRIES[j];
        j += 1;
    }
    out
}

const FORMULA_NODE_CATALOG_STORAGE: [NodeCatalogEntry; TOTAL_FORMULA_ENTRIES] =
    concat_formula_entries();

/// Complete static catalog of all [`FormulaOp`] variants, ordered by discriminant `0..=50`.
pub static FORMULA_NODE_CATALOG: &[NodeCatalogEntry] = &FORMULA_NODE_CATALOG_STORAGE;

/// Look up the static [`NodeCatalogEntry`] for a [`FormulaOp`] in O(1).
#[inline]
#[must_use]
pub const fn formula_catalog_entry(op: FormulaOp) -> &'static NodeCatalogEntry {
    &FORMULA_NODE_CATALOG[op as usize]
}

// Compile-time invariants:
// 1. `FORMULA_NODE_CATALOG.len()` matches `FormulaOp::LABELS.len()` (1:1 coverage).
// 2. Entry at index `i` carries `NodePayloadSpec::Formula { op, .. }` with `op as usize == i`.
const _: () = {
    assert!(
        FORMULA_NODE_CATALOG.len() == FormulaOp::LABELS.len(),
        "FORMULA_NODE_CATALOG must match FormulaOp::LABELS 1:1"
    );
    let mut i = 0;
    while i < FORMULA_NODE_CATALOG.len() {
        let entry = &FORMULA_NODE_CATALOG[i];
        match entry.payload {
            NodePayloadSpec::Formula { op, .. } => {
                assert!(
                    op as usize == i,
                    "FORMULA_NODE_CATALOG index must match FormulaOp discriminant"
                );
            }
            NodePayloadSpec::Shader { .. } => {
                panic!("FORMULA_NODE_CATALOG must not contain Shader entries");
            }
        }
        i += 1;
    }
};
