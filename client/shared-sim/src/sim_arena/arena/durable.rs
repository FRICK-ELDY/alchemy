//! Durable per-slot metadata & physical grab holder authority on [`SimArena`].
//!
//! Guarantees:
//! - `holder_slot` is the single physical grab authority; [`SimArena::set_holder`] /
//!   [`SimArena::clear_holder`] keep `STATE_IS_GRABBED` on the Work face in sync and
//!   mark the slot dirty so Carry-Over / wire dirty see the transition.
//! - Durable columns (`parent_slot`, `attached_masks`, `enabled_masks`, `scale_*`,
//!   `bounds_*`) remain aligned with `slot_count()`.
//!
//! Non-guarantees:
//! - Durable columns are Work-update-side only and are not co-published with face
//!   Published pose (except `scale_*`, which is mirrored onto `SimFace`).

use super::super::{LocalSlotId, NO_HOLDER};
use super::state::{SimArena, PARENT_ABSENT};

impl SimArena {
    /// Set physical grab holder slot (`NO_HOLDER` = unheld) and sync `STATE_IS_GRABBED` on Work.
    ///
    /// Grows the arena if `slot` was newly spawned before the next tick resize.
    pub fn set_holder(&mut self, slot: LocalSlotId, holder: u8) {
        let i = slot as usize;
        if i >= self.slot_count() {
            if holder == NO_HOLDER {
                return;
            }
            self.resize(i + 1);
        }
        self.holder_slot[i] = holder;
        self.work_mut().set_grabbed(slot, holder != NO_HOLDER);
        self.mark_dirty(slot);
        self.state_bits_dirty_epoch = self.work_epoch();
    }

    /// Clear physical grab holder slot (`NO_HOLDER`) and clear `STATE_IS_GRABBED` on Work.
    pub fn clear_holder(&mut self, slot: LocalSlotId) {
        self.set_holder(slot, NO_HOLDER);
    }

    /// Read physical grab holder slot (`NO_HOLDER` = unheld).
    #[inline]
    pub fn holder_at(&self, slot: LocalSlotId) -> u8 {
        self.holder_slot
            .get(slot as usize)
            .copied()
            .unwrap_or(NO_HOLDER)
    }

    /// Durable parent for `slot` (`None` = world root / free / absent).
    ///
    /// Work-update-side only — not co-published with face Published pose (x00df).
    #[inline]
    pub fn parent(&self, slot: LocalSlotId) -> Option<LocalSlotId> {
        let i = slot as usize;
        if i >= self.parent_slot.len() {
            return None;
        }
        let p = self.parent_slot[i];
        if p == PARENT_ABSENT {
            None
        } else {
            Some(p)
        }
    }

    /// Durable attached mask. Work-update-side only (see [`Self::parent`]).
    #[inline]
    pub fn attached_bits(&self, slot: LocalSlotId) -> u64 {
        let i = slot as usize;
        if i >= self.attached_masks.len() {
            0
        } else {
            self.attached_masks[i]
        }
    }

    /// Durable enabled mask. Work-update-side only (see [`Self::parent`]).
    #[inline]
    pub fn enabled_bits(&self, slot: LocalSlotId) -> u64 {
        let i = slot as usize;
        if i >= self.enabled_masks.len() {
            0
        } else {
            self.enabled_masks[i]
        }
    }

    /// Step 1 bitmask edge Observer (x00f0 F0-3): detect enabled `0 → 1` rising edges.
    ///
    /// Clears and fills `out` (caller-owned reuse buffer — 60Hz hot path). Updates
    /// the internal prev snapshot. Does **not** set [`super::super::STATE_TELEPORT_THIS_TICK`] —
    /// caller must `write_teleport` **after** [`Self::carry_over`]. Physical grab
    /// SSoT remains `holder_slot` / Epoch (SoftLease is unrelated).
    pub fn take_enabled_rising_edges_into(&mut self, out: &mut Vec<LocalSlotId>) {
        out.clear();
        let n = self.slot_count();
        if self.prev_enabled_masks.len() < n {
            self.prev_enabled_masks.resize(n, 0);
        } else if self.prev_enabled_masks.len() > n {
            self.prev_enabled_masks.truncate(n);
        }
        for i in 0..n {
            let curr = self.enabled_masks[i];
            let prev = self.prev_enabled_masks[i];
            let just_on = (curr ^ prev) & curr;
            if just_on != 0 {
                out.push(i as LocalSlotId);
            }
            self.prev_enabled_masks[i] = curr;
        }
    }

    /// Durable scale. Work-update-side only (see [`Self::parent`]).
    #[inline]
    pub fn scale(&self, slot: LocalSlotId) -> [f32; 3] {
        let i = slot as usize;
        if i >= self.scale_x.len() {
            [1.0, 1.0, 1.0]
        } else {
            [self.scale_x[i], self.scale_y[i], self.scale_z[i]]
        }
    }

    /// Durable role-projected procedural bounds (`half_extents`, `corner_radius`).
    ///
    /// Work-update-side only (see [`Self::parent`]).
    #[inline]
    pub fn procedural_bounds(&self, slot: LocalSlotId) -> ([f32; 3], f32) {
        let i = slot as usize;
        if i >= self.bounds_half_x.len() {
            ([0.0, 0.0, 0.0], 0.0)
        } else {
            (
                [
                    self.bounds_half_x[i],
                    self.bounds_half_y[i],
                    self.bounds_half_z[i],
                ],
                self.bounds_corner_radius[i],
            )
        }
    }

    /// Durable role-projected procedural bounds local center offset `[ox, oy, oz]` (s-883).
    ///
    /// Work-update-side only (see [`Self::parent`]).
    #[inline]
    pub fn procedural_bounds_offset(&self, slot: LocalSlotId) -> [f32; 3] {
        let i = slot as usize;
        if i >= self.bounds_offset_x.len() {
            [0.0, 0.0, 0.0]
        } else {
            [
                self.bounds_offset_x[i],
                self.bounds_offset_y[i],
                self.bounds_offset_z[i],
            ]
        }
    }

    #[cfg(test)]
    pub(super) fn durable_columns_aligned(&self) -> bool {
        let n = self.slot_count();
        self.parent_slot.len() == n
            && self.attached_masks.len() == n
            && self.enabled_masks.len() == n
            && self.prev_enabled_masks.len() == n
            && self.scale_x.len() == n
            && self.scale_y.len() == n
            && self.scale_z.len() == n
            && self.bounds_half_x.len() == n
            && self.bounds_half_y.len() == n
            && self.bounds_half_z.len() == n
            && self.bounds_offset_x.len() == n
            && self.bounds_offset_y.len() == n
            && self.bounds_offset_z.len() == n
            && self.bounds_corner_radius.len() == n
            && self.holder_slot.len() == n
            && self.this_tick_marked.len() == n
            && self.carry_seen.len() == n
    }
}
