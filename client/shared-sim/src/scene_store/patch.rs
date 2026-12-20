//! Ring 1 → Ring 2 dense patch queue (x00df).
//!
//! Scene Store owns the sparse SSoT; dense execution diffs cross the barrier only
//! as [`SimPatch`] (no page swap). Arena drains the queue at Step 0 after
//! Carry-Over so same-slot consecutive patches resolve to the **last** write for
//! pos / rot / scale / parent / masks / box (Lost Update prevention).
//! [`SimPatch::SetLocalTransform::teleport`] is **sticky OR** on Drain (see field).
//!
//! # Module placement
//!
//! [`LocalSlotId`] is owned by [`crate::ids`] (x00e4); Arena Drain imports
//! [`SimPatch`] here. Live edit still uses numeric identity with [`super::EntityId`].

use crate::ids::LocalSlotId;

/// Dense diff from Scene Store (Ring 1) to Sim Arena Work (Ring 2).
///
/// Phase 1b / x00e4 coexistence: [`LocalSlotId`] equals Scene Store
/// [`super::EntityId`] numerically unless a [`crate::ids::WireToLocal`] remap
/// is applied at the host/bridge boundary (not yet on the live edit path).
///
/// Guarantees: variants cover Allocate / Free / SetParent / transform / bit
/// masks / role-projected procedural bounds (roadmap §6 / s-770). Non-guarantees:
/// SoftLease; drag volatile stream; Depth Bucket rebuild on SetParent (optional later).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SimPatch {
    AllocateSlot {
        slot: LocalSlotId,
        /// `None` = world root. `Some(u32::MAX)` is illegal (Arena coerces to root).
        parent: Option<LocalSlotId>,
    },
    FreeSlot {
        slot: LocalSlotId,
    },
    SetParent {
        slot: LocalSlotId,
        /// `None` = world root. `Some(u32::MAX)` is illegal (Arena coerces to root).
        parent: Option<LocalSlotId>,
    },
    SetLocalTransform {
        slot: LocalSlotId,
        pos: [f32; 3],
        rot: [f32; 4],
        scale: [f32; 3],
        /// Sticky OR on Drain: `true` sets [`crate::sim_arena::STATE_TELEPORT_THIS_TICK`];
        /// `false` does **not** clear a bit already set this tick (e.g. by
        /// Allocate / SetParent). Pose fields still last-write-wins.
        teleport: bool,
    },
    SetAttachedBits {
        slot: LocalSlotId,
        add: u64,
        remove: u64,
    },
    SetEnabledBits {
        slot: LocalSlotId,
        add: u64,
        remove: u64,
    },
    /// Role-projected local AABB half-extents + local center offset + optional corner radius
    /// from enabled `ComponentRole::Collider` / `ComponentRole::Mesh` components (s-715 / s-770 / s-883).
    SetProceduralBounds {
        slot: LocalSlotId,
        half_extents: [f32; 3],
        offset: [f32; 3],
        corner_radius: f32,
    },
}
