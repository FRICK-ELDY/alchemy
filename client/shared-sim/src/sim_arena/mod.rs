//! Sim Arena — 3-face SoA buffer + 2-frame dirty Carry-Over + SimPatch Drain
//! (x00da / x00db / x00df / s-1122).
//!
//! Guarantees: `Prev` / `Published` / `Work` face roles rotate at tick end;
//! [`LocalSlotId`]; [`STATE_TELEPORT_THIS_TICK`]; [`STATE_IS_GRABBED`] +
//! [`SimArena::holder_at`] single physical grab authority; 2-tier coordinates
//! (`f64` [`SimFace::cell_origin`] + cell-relative `f32` SoA poses);
//! minimal transform SoA columns with equal lengths enforced by private columns +
//! `resize`; [`SimArena::carry_over`] copies **pos + rot + scale + state_bits**
//! for `prev_dirty ∪ prev2_dirty` only (no full-face copy); column
//! [`SimArena::transform_dirty_epoch`] / [`SimArena::state_bits_dirty_epoch`];
//! Carry-Over clears `STATE_TELEPORT_THIS_TICK` on those **Work** rows;
//! [`SimArena::rotate_faces`] clears it on the face **leaving Published**
//! (lifetime = one Published epoch; prevents 3rd-face sticky snap);
//! [`SimArena::apply_patches`] / [`SimArena::step0_carry_and_apply_patches`]
//! drain [`crate::scene_store::SimPatch`] onto Work after Carry-Over (no page
//! swap; pos/rot/scale/parent/masks/box → last write wins; **teleport is sticky
//! OR** — `false` does not clear).
//! Non-guarantees: scene_store CRDT apply; physics; Depth Bucket **rebuild inside
//! Arena** on SetParent (host `FlatTopology` + Step 3 propagate is x00ef — not this
//! module); SoftLease / drag volatile stream; per-column dirty_epoch for
//! procedural-box (roadmap §4.1 low-freq columns — deferred). Bitmask edge Observer:
//! [`SimArena::take_enabled_rising_edges_into`] (x00f0); TELEPORT write stays after
//! Carry-Over on the host path.
//!
//! Ring3 readers must not touch Work — publish via
//! [`crate::bridge::publish_arena_faces_then_rotate`] /
//! [`crate::bridge::publish_arena_faces_then_rotate_recycle`] into
//! [`crate::bridge::ArenaSnapshotPair`] (and optional `EpochSnapshotPair` projection).
//!
//! # Tick order
//!
//! 1. Step 0: [`SimArena::carry_over`]
//! 2. Work writers ([`SimArena::write_pos`] / [`SimArena::write_world_pos_f64`] /
//!    [`SimArena::write_rot`] / [`SimArena::write_scale`] /
//!    [`SimArena::write_teleport`]; raw [`SimArena::work_mut`] **must**
//!    [`SimArena::mark_dirty`] — without it the slot misses Carry-Over **and**
//!    Published-leave TELEPORT clear)
//! 3. **host Step 3 (x00ef):** [`crate::topology::propagate_world_transforms`] via
//!    host `FlatTopology` + `local_transforms` (not Arena-internal buckets)
//! 4. [`SimArena::apply_patches`] (Ring 1 `SimPatch` wins on overlapping Work columns)
//! 5. **host/bridge (s-1122):** publish `Published`/`Work` faces into
//!    [`crate::bridge::ArenaSnapshotPair`], then [`SimArena::rotate_faces`]
//!
//! # `STATE_TELEPORT_THIS_TICK` clear ownership
//!
//! - **Set**: Work writer / `SimPatch` apply (Spawn, SetParent, warp, enabled ON).
//! - **Observe / Ring3 (x00eb / s-1122)**: Arena Published face carries
//!   [`STATE_TELEPORT_THIS_TICK`] directly in `state_bits` (and stamps
//!   [`crate::tape::WorldTransformf64::FLAG_TELEPORT`] on Epoch projections) → GPU snap.
//! - **Work→Published**: bit **survives** rotate for one Arena Published epoch.
//! - **Published→Prev (rotate)**: [`SimArena::rotate_faces`] **clears** the bit on
//!   `prev_dirty_slots` of the face leaving Published (sparse, not O(n) full
//!   scan). Lifetime ends here — a later recycle must not republish TELEPORT
//!   without a new writer.
//! - **Clear on Work (carry_over)**: after pose/rot/scale/bits row copy from Published,
//!   [`SimArena::carry_over`] clears TELEPORT on those **Work** rows so only this
//!   tick's writers can set it again. Published still holds the bit until the
//!   rotate that ends its epoch.

#![forbid(unsafe_code)]

mod arena;

pub use arena::{FaceRole, SimArena, SimFace};

/// Internal Sim Arena row index (definition owned by [`crate::ids`]; x00e4).
pub use crate::ids::LocalSlotId;

/// Unheld physical grab sentinel for [`SimArena::holder_at`] (s-1122).
pub const NO_HOLDER: u8 = u8::MAX;

/// Physical grab active flag in `SimFace::state_bits` (aligned with [`SimArena::holder_at`]; roadmap §6).
pub const STATE_IS_GRABBED: u64 = 1 << 10;

/// Spawn / SetParent / warp: GPU lerp must snap to Published (roadmap §6).
///
/// Lifetime: set on Work; survives into Published for one epoch; cleared when
/// that face leaves Published ([`SimArena::rotate_faces`]); [`SimArena::carry_over`]
/// also clears it on Work after the row copy (not Observer). See module docs.
pub const STATE_TELEPORT_THIS_TICK: u64 = 1 << 11;

/// Ring 2 summary bitmask bits for 60Hz hot-path queries / bitmask edge Observer (S4 · §5.3).
///
/// Each bit is the logical OR over all live components of the mapped [`crate::ComponentKind`]
/// attached to an entity (`attached_masks`: ≥1 attached; `enabled_masks`: ≥1 attached & enabled).
pub const COMP_MESH_RENDER: u64 = 1 << 0;
pub const COMP_COLLIDER: u64 = 1 << 1;
pub const COMP_GRABBABLE: u64 = 1 << 2;
pub const COMP_RIGID_BODY: u64 = 1 << 3;
pub const COMP_LIGHT: u64 = 1 << 4;
/// Dual-AST reactive Logic component summary bit (S15).
pub const COMP_LOGIC: u64 = 1 << 8;
