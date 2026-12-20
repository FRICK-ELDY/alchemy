//! Optimistic CRDT edit operations, node/prefab/duplicate preparation, and batch rollback snapshots
//! (x00e0 / S11 / S12 / S13 / S26).
//!
//! Guarantees: structural mutations validate liveness/trash guards before mutating `SceneStore`;
//! component ops enqueue `SimPatch` via `SceneStore::apply`; batch rollback restores ledger state.
//! Non-guarantees: `tip` advancement (only bumped after physics barrier confirmation).
//!
//! ## Submodules
//!
//! - `node`: single-node / component mutations, entity ID allocation, create-node, and trash restore
//! - `subtree`: prefab spawn, subtree duplicate, and atomic multi-op batch rollback snapshots

mod node;
mod subtree;
