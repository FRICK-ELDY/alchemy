//! Host-Sequenced apply engine: Property-level LWW + cycle MoveNode Reject (x00de)
//! + SimPatch queue generation (x00df) + FreeSlot on remove (x00e1)
//! + TRASH MoveNode logical delete (x00e3).
//!
//! Guarantees:
//! - Property-level LWW on [`super::CrdtOp::SetProperty`] and parent LWW on
//!   Spawn/Move, with cyclic [`super::CrdtOp::MoveNode`] rejected as a No-op.
//! - Lamport drift gate (`max_lamport + MAX_LAMPORT_DRIFT`) rejects far-future
//!   ops without clamping.
//! - Incrementally maintained `children_by_parent` and `components_by_kind` CoW
//!   indices stay consistent with node and component tables across mutations.
//! - [`super::SimPatch`] queue captures Arena-bound mutations on `apply` /
//!   `remove_node`, while `*_sparse` entry points mutate sparse state only.
//!
//! Non-guarantees:
//! - Edit wire framing, Zenoh I/O, Save I/O, SoftLease acquisition, Dual-auth
//!   JWT validation, and SlotUndo Intent wire (handled by host facade / client).

mod apply;
mod component_ops;
mod lifecycle;
mod query;
mod state;

#[cfg(test)]
mod tests;

pub use state::{ApplyOutcome, ComponentRecord, SceneStore, MAX_PARENT_HOPS};
