//! Step 0 `SimPatch` drain onto `SimArena` Work face and durable columns (x00df).

use super::super::{LocalSlotId, NO_HOLDER};
use super::state::{SimArena, PARENT_ABSENT};
use crate::scene_store::SimPatch;

impl SimArena {
    /// Step 0 barrier: Carry-Over then drain `patches` onto Work (queue order).
    ///
    /// Pos / rot / scale / parent / masks / box: last write wins. Teleport bit:
    /// sticky OR (`SetLocalTransform { teleport: false }` does not clear).
    /// Prefer passing `&store.drain_patches()` (or any `&[SimPatch]`) — no second
    /// `Vec` collect inside Drain.
    pub fn step0_carry_and_apply_patches(&mut self, patches: &[SimPatch]) {
        self.carry_over();
        self.apply_patches(patches);
    }

    /// Drain SimPatch queue onto Work in iterator order (call after Carry-Over).
    ///
    /// Takes `&[SimPatch]` so a `SceneStore::drain_patches()` `Vec` can be passed
    /// without a second Tick-boundary allocation.
    ///
    /// - Pre-grows once to the max [`SimPatch::AllocateSlot`] index only
    ///   (Allocate-first contract from Scene Store). Free / Set* on a slot that
    ///   was never Allocated remain **no-ops** (high-id Set* alone does not grow).
    /// - [`SimPatch::AllocateSlot`] resets durable defaults + identity pose then
    ///   sets parent / TELEPORT (re-Allocate without Free must not keep stale
    ///   scale/masks/box — Free auto-enqueue arrives in x00e1).
    /// - `SetLocalTransform.teleport`: sticky OR (false does not clear).
    /// - `Some(parent)` with `parent == u32::MAX` coerces to root (illegal id).
    /// - Depth Bucket rebuild on SetParent is **not** performed (→ later slice).
    /// - Procedural-box has no dedicated column dirty_epoch yet (deferred).
    pub fn apply_patches(&mut self, patches: &[SimPatch]) {
        let mut max_need = self.slot_count();
        for patch in patches {
            if let SimPatch::AllocateSlot { slot, .. } = patch {
                max_need = max_need.max((*slot as usize).saturating_add(1));
            }
        }
        if max_need > self.slot_count() {
            self.resize(max_need);
        }
        for patch in patches {
            self.apply_one_patch(patch);
        }
    }

    fn apply_one_patch(&mut self, patch: &SimPatch) {
        match *patch {
            SimPatch::AllocateSlot { slot, parent } => {
                self.ensure_slot_capacity(slot);
                self.reset_slot_defaults(slot);
                self.set_parent_column(slot, parent);
                self.write_teleport(slot, true);
            }
            SimPatch::FreeSlot { slot } => {
                if !self.slot_in_range(slot) {
                    return;
                }
                self.reset_slot_defaults(slot);
                self.write_teleport(slot, false);
            }
            SimPatch::SetParent { slot, parent } => {
                if !self.slot_in_range(slot) {
                    return;
                }
                self.set_parent_column(slot, parent);
                // Hierarchy change → GPU snap (Depth Bucket rebuild deferred).
                self.write_teleport(slot, true);
            }
            SimPatch::SetLocalTransform {
                slot,
                pos,
                rot,
                scale,
                teleport,
            } => {
                if !self.slot_in_range(slot) {
                    return;
                }
                self.write_scale(slot, scale[0], scale[1], scale[2]);
                self.write_pos(slot, pos[0], pos[1], pos[2]);
                self.write_rot(slot, rot[0], rot[1], rot[2], rot[3]);
                // Sticky OR: false leaves an earlier Allocate/SetParent/true bit.
                if teleport {
                    self.write_teleport(slot, true);
                }
            }
            SimPatch::SetAttachedBits { slot, add, remove } => {
                if !self.slot_in_range(slot) {
                    return;
                }
                let i = slot as usize;
                self.attached_masks[i] = (self.attached_masks[i] | add) & !remove;
                self.mark_dirty(slot);
                self.masks_dirty_epoch = self.work_epoch();
            }
            SimPatch::SetEnabledBits { slot, add, remove } => {
                if !self.slot_in_range(slot) {
                    return;
                }
                let i = slot as usize;
                self.enabled_masks[i] = (self.enabled_masks[i] | add) & !remove;
                self.mark_dirty(slot);
                self.masks_dirty_epoch = self.work_epoch();
            }
            SimPatch::SetProceduralBounds {
                slot,
                half_extents,
                offset,
                corner_radius,
            } => {
                if !self.slot_in_range(slot) {
                    return;
                }
                let i = slot as usize;
                self.bounds_half_x[i] = half_extents[0];
                self.bounds_half_y[i] = half_extents[1];
                self.bounds_half_z[i] = half_extents[2];
                self.bounds_offset_x[i] = offset[0];
                self.bounds_offset_y[i] = offset[1];
                self.bounds_offset_z[i] = offset[2];
                self.bounds_corner_radius[i] = corner_radius;
                // No dedicated bounds dirty_epoch yet (roadmap §4.1 low-freq defer).
                self.mark_dirty(slot);
            }
        }
    }

    #[inline]
    fn slot_in_range(&self, slot: LocalSlotId) -> bool {
        (slot as usize) < self.slot_count()
    }

    fn ensure_slot_capacity(&mut self, slot: LocalSlotId) {
        let need = (slot as usize).saturating_add(1);
        if need > self.slot_count() {
            self.resize(need);
        }
    }

    /// Reset durable columns + identity Work pose (Allocate / Free shared path).
    ///
    /// Clears attached/enabled and bumps [`Self::masks_dirty_epoch`] so epoch
    /// skippers cannot miss a Free / re-Allocate mask clear (not Set*-only).
    fn reset_slot_defaults(&mut self, slot: LocalSlotId) {
        let i = slot as usize;
        debug_assert!(i < self.parent_slot.len());
        self.parent_slot[i] = PARENT_ABSENT;
        self.attached_masks[i] = 0;
        self.enabled_masks[i] = 0;
        self.masks_dirty_epoch = self.work_epoch();
        self.scale_x[i] = 1.0;
        self.scale_y[i] = 1.0;
        self.scale_z[i] = 1.0;
        self.bounds_half_x[i] = 0.0;
        self.bounds_half_y[i] = 0.0;
        self.bounds_half_z[i] = 0.0;
        self.bounds_offset_x[i] = 0.0;
        self.bounds_offset_y[i] = 0.0;
        self.bounds_offset_z[i] = 0.0;
        self.bounds_corner_radius[i] = 0.0;
        self.holder_slot[i] = NO_HOLDER;
        self.work_mut().set_grabbed(slot, false);
        self.write_scale(slot, 1.0, 1.0, 1.0);
        self.write_pos(slot, 0.0, 0.0, 0.0);
        self.write_rot(slot, 0.0, 0.0, 0.0, 1.0);
    }

    /// `Some(u32::MAX)` is illegal (sentinel = absent) and coerces to root.
    fn set_parent_column(&mut self, slot: LocalSlotId, parent: Option<LocalSlotId>) {
        let i = slot as usize;
        debug_assert!(i < self.parent_slot.len());
        self.parent_slot[i] = match parent {
            Some(p) if p != PARENT_ABSENT => p,
            _ => PARENT_ABSENT,
        };
    }
}
