//! Spawn/Despawn mirrors, per-operator Undo/Redo stacks, overlay/save-pending tracking,
//! and barrier-failure mirror rollback (x00b9 / x00e1 / x00e2 / x0110).
//!
//! Guarantees: `preflight_live_despawn` and `note_live_despawn` preserve SceneStore <->
//! Save-body projection invariants; `rollback_mirrors` reverts optimistic sparse mutations
//! in LIFO order on barrier failure.
//! Non-guarantees: crash durability of unsaved pending sets or production Undo Intent wiring.
//!
//! ## Submodules
//!
//! - `spawn`: spawn seeding, overlay/pending tracking, and Save completion clearing
//! - `despawn`: trash logical delete, preflight, overlay/duplicate despawn, and world-absent cleanup
//! - `undo`: per-operator Undo/Redo stacks and test sparse peel
//! - `rollback`: LIFO mirror rollback on physics queue/barrier failure

mod despawn;
mod rollback;
mod spawn;
mod undo;
