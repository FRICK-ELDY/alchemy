//! Zero-dependency generational pools and lock-free read slabs (s-1092).
//!
//! # Guarantees
//! - External crate dependencies: none. `unsafe` stays inside this crate; the public
//!   API is a safe facade.
//! - [`CachePadded`] is 128-byte aligned (compile-time `const` assert).
//! - [`SlotPool`] uses non-zero 24-bit generations, a FIFO free queue, in-place
//!   `alloc_reused` / `remove_recycle`, `get_two_mut` (same-slot rejected), and
//!   fail-closed [`SlotPool::try_insert`] on OOM or capacity exhaustion.
//! - [`ConcurrentSlab`] publishes immutable chunk directories that never move until
//!   [`Drop`]. Reads are lock-free O(1) under an [`EpochPin`]; stale generations
//!   return `None`. Retired values are dropped only after every pin from the retire
//!   epoch has ended.
//! - [`SlotPool`] is single-threaded (`&mut self`). [`ConcurrentSlab`] serializes
//!   writers with an internal mutex; readers never take that mutex.
//!
//! # Non-guarantees
//! - `SlotPool` is consumed by `client/app` `MaterialTableCpu` Dual-AST CPU slots (s-1093).
//! - `ConcurrentSlab` is consumed by `client/app` `shared_state` pose / override tables (s-1094).
//! - `shared-sim` does not depend on this crate.
//! - `BoundedRing` / `MagazineIndexPool` (deferred until a parallel-worker consumer exists).
//! - General-purpose GC, unbounded auto-grow, or cross-process shared memory.
//! - Wasm / `client-core` / `web-guest` linkage.
//! - After ~2^24 recycles of the same slot, a 24-bit generation can wrap and an
//!   ancient handle may match again (ABA). FIFO reuse only delays that wrap.

#![deny(unsafe_op_in_unsafe_fn)]

mod cache_padded;
mod concurrent_slab;
mod epoch;
mod handle;
mod slot_pool;

#[cfg(test)]
mod tests;

pub use cache_padded::CachePadded;
pub use concurrent_slab::{ConcurrentSlab, EpochPin};
pub use handle::SlotHandle;
pub use slot_pool::SlotPool;
