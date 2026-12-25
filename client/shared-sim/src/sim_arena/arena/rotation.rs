//! 2-frame dirty Carry-Over (`Published → Work`) and end-of-tick face rotation (x00db).

use super::super::{LocalSlotId, NO_HOLDER, STATE_IS_GRABBED, STATE_TELEPORT_THIS_TICK};
use super::state::SimArena;

impl SimArena {
    /// Step 0: 2-frame dirty Carry-Over from Published → Work, then clear
    /// `STATE_TELEPORT_THIS_TICK` on those Work rows and keep `STATE_IS_GRABBED`
    /// synchronized with durable `holder_slot`.
    ///
    /// Copies **pos + rot + scale + state_bits** once per slot in
    /// `prev_dirty_slots ∪ prev2_dirty_slots` (deduped via [`Self::carry_seen`]).
    /// Stationary slots outside those lists are not touched (no full-face copy).
    pub fn carry_over(&mut self) {
        let n_prev = self.prev_dirty_slots.len();
        let n_prev2 = self.prev2_dirty_slots.len();
        for idx in 0..n_prev2 {
            let slot = self.prev2_dirty_slots[idx];
            self.carry_slot_once(slot);
        }
        for idx in 0..n_prev {
            let slot = self.prev_dirty_slots[idx];
            self.carry_slot_once(slot);
        }
        // Clear scratch marks for slots we visited (avoid O(n) full reset).
        for idx in 0..n_prev2 {
            let i = self.prev2_dirty_slots[idx] as usize;
            if i < self.carry_seen.len() {
                self.carry_seen[i] = false;
            }
        }
        for idx in 0..n_prev {
            let i = self.prev_dirty_slots[idx] as usize;
            if i < self.carry_seen.len() {
                self.carry_seen[i] = false;
            }
        }
    }

    fn carry_slot_once(&mut self, slot: LocalSlotId) {
        let i = slot as usize;
        debug_assert!(
            i < self.carry_seen.len(),
            "LocalSlotId {slot} out of range (slot_count={})",
            self.slot_count()
        );
        if self.carry_seen[i] {
            return;
        }
        self.carry_seen[i] = true;
        self.copy_published_row_to_work_clear_teleport(slot);
    }

    fn copy_published_row_to_work_clear_teleport(&mut self, slot: LocalSlotId) {
        let i = slot as usize;
        let pub_i = self.published_i as usize;
        let work_i = self.work_i as usize;
        debug_assert_ne!(pub_i, work_i);
        debug_assert!(
            i < self.slot_count(),
            "LocalSlotId {slot} out of range (slot_count={})",
            self.slot_count()
        );

        let pos_x = self.faces[pub_i].pos_x[i];
        let pos_y = self.faces[pub_i].pos_y[i];
        let pos_z = self.faces[pub_i].pos_z[i];
        let rot_x = self.faces[pub_i].rot_x[i];
        let rot_y = self.faces[pub_i].rot_y[i];
        let rot_z = self.faces[pub_i].rot_z[i];
        let rot_w = self.faces[pub_i].rot_w[i];
        let scale_x = self.faces[pub_i].scale_x[i];
        let scale_y = self.faces[pub_i].scale_y[i];
        let scale_z = self.faces[pub_i].scale_z[i];
        let mut bits = self.faces[pub_i].state_bits[i] & !STATE_TELEPORT_THIS_TICK;
        // Keep STATE_IS_GRABBED aligned with the durable holder_slot authority so
        // pre-tick grab/release transitions are never clobbered by stale Published bits.
        if self.holder_slot[i] != NO_HOLDER {
            bits |= STATE_IS_GRABBED;
        } else {
            bits &= !STATE_IS_GRABBED;
        }

        self.faces[work_i].pos_x[i] = pos_x;
        self.faces[work_i].pos_y[i] = pos_y;
        self.faces[work_i].pos_z[i] = pos_z;
        self.faces[work_i].rot_x[i] = rot_x;
        self.faces[work_i].rot_y[i] = rot_y;
        self.faces[work_i].rot_z[i] = rot_z;
        self.faces[work_i].rot_w[i] = rot_w;
        self.faces[work_i].scale_x[i] = scale_x;
        self.faces[work_i].scale_y[i] = scale_y;
        self.faces[work_i].scale_z[i] = scale_z;
        self.faces[work_i].state_bits[i] = bits;
    }

    /// End-of-tick role rotation: Work→Published, Published→Prev, Prev→Work.
    ///
    /// Shifts dirty rings: `prev2 ← prev ← this_tick`, then clears this-tick marks.
    /// Does **not** copy rows (use [`Self::carry_over`] at the next tick start).
    ///
    /// Clears [`STATE_TELEPORT_THIS_TICK`] on **dirty rows** of the face leaving
    /// Published (`prev_dirty_slots` = the write set that built that Published;
    /// same sparse window as pose Carry-Over — not a full `state_bits` scan).
    /// Work→Published keeps the bit. Work-row clear after pose copy remains
    /// [`Self::carry_over`]'s job.
    ///
    /// # x00dc publish ordering
    ///
    /// This clear mutates the leaving Published face **in place** as it becomes
    /// Prev. Ring3 must observe a snapshot taken **before** [`Self::rotate_faces`]
    /// (publish-then-rotate). Holding the same face buffer across rotate lets
    /// TELEPORT disappear under the reader.
    pub fn rotate_faces(&mut self) {
        // End TELEPORT lifetime on rows that could have been set when this
        // Published was built (`prev_dirty_slots` before the dirty-ring shift).
        let leaving_published = self.published_i as usize;
        for &slot in &self.prev_dirty_slots {
            let i = slot as usize;
            debug_assert!(
                i < self.faces[leaving_published].state_bits.len(),
                "LocalSlotId {slot} out of range (slot_count={})",
                self.slot_count()
            );
            self.faces[leaving_published].state_bits[i] &= !STATE_TELEPORT_THIS_TICK;
        }

        let old_prev = self.prev_i;
        self.prev_i = self.published_i;
        self.published_i = self.work_i;
        self.work_i = old_prev;
        self.epoch = self.epoch.wrapping_add(1);

        for &slot in &self.this_tick_dirty {
            let i = slot as usize;
            if i < self.this_tick_marked.len() {
                self.this_tick_marked[i] = false;
            }
        }
        self.prev2_dirty_slots = std::mem::take(&mut self.prev_dirty_slots);
        self.prev_dirty_slots = std::mem::take(&mut self.this_tick_dirty);
    }
}
