//! Triple-buffered `SimArena` state, face/durable accessors, and Work writers.

use super::super::{LocalSlotId, NO_HOLDER};
use super::face::{FaceRole, SimFace};

/// Sentinel in durable parent column: no parent (world root / free).
pub(super) const PARENT_ABSENT: u32 = u32::MAX;

/// Triple-buffered Sim Arena (Prev / Published / Work) with 2-frame dirty
/// Carry-Over and SimPatch Drain.
///
/// Tick contract:
/// 1. Step 0 — [`Self::carry_over`] then [`Self::apply_patches`] (or
///    [`Self::step0_carry_and_apply_patches`]): `Work[slot] = Published[slot]`
///    for `prev_dirty ∪ prev2_dirty`, clear TELEPORT on those Work rows, then
///    drain Ring 1 patches onto Work (no page swap).
/// 2. Writers mutate Work via [`Self::write_pos`] / [`Self::write_rot`] /
///    [`Self::write_teleport`] (or [`Self::work_mut`] + [`Self::mark_dirty`]).
/// 3. [`Self::rotate_faces`] — Work→Published→Prev; clear TELEPORT on the face
///    leaving Published; shift dirty rings; advance [`Self::epoch`].
///
/// Durable (non-rotated) columns hold parent / attached / enabled / scale /
/// procedural-box params / `holder_slot` updated by patches and grab APIs.
/// Face Carry-Over copies **pos + rot + scale + state_bits** while keeping
/// `STATE_IS_GRABBED` aligned with durable `holder_slot`.
///
/// Durable columns are **Arena-internal / Work-update-side**: reading them
/// mid-tick can mix Published face pose with newer parent/scale. Ring3 must not
/// treat them as co-published with Published until a later barrier slice.
#[derive(Debug)]
pub struct SimArena {
    pub(super) faces: [SimFace; 3],
    /// Index of the face currently playing Prev / Published / Work.
    pub(super) prev_i: u8,
    pub(super) published_i: u8,
    pub(super) work_i: u8,
    /// Monotonic epoch advanced only via [`Self::rotate_faces`].
    pub(super) epoch: u64,
    /// Slots written during the current Work tick (before rotate).
    pub(super) this_tick_dirty: Vec<LocalSlotId>,
    /// Dedup flags for [`Self::this_tick_dirty`] (index = slot).
    pub(super) this_tick_marked: Vec<bool>,
    /// Scratch marks for [`Self::carry_over`] union dedup (index = slot).
    pub(super) carry_seen: Vec<bool>,
    /// Slots written on the tick that produced current Published.
    pub(super) prev_dirty_slots: Vec<LocalSlotId>,
    /// Slots written on the tick that produced current Prev.
    pub(super) prev2_dirty_slots: Vec<LocalSlotId>,
    /// Last Work-generation (`epoch + 1` at write time) that touched pos/rot.
    pub(super) transform_dirty_epoch: u64,
    /// Last Work-generation that touched face `state_bits` (including teleport).
    pub(super) state_bits_dirty_epoch: u64,
    /// Last Work-generation that touched durable attached/enabled masks
    /// (SetAttached/SetEnabled **and** Allocate/Free reset clears).
    pub(super) masks_dirty_epoch: u64,
    /// Durable parent slot (`PARENT_ABSENT` = none). Not face-rotated.
    pub(super) parent_slot: Vec<u32>,
    /// Resonite-style attached mask (component presence). Not face-rotated.
    pub(super) attached_masks: Vec<u64>,
    /// Resonite-style enabled mask (60Hz execution). Not face-rotated.
    pub(super) enabled_masks: Vec<u64>,
    /// Previous-tick enabled masks for Step 1 edge Observer (x00f0 F0-3).
    pub(super) prev_enabled_masks: Vec<u64>,
    pub(super) scale_x: Vec<f32>,
    pub(super) scale_y: Vec<f32>,
    pub(super) scale_z: Vec<f32>,
    pub(super) bounds_half_x: Vec<f32>,
    pub(super) bounds_half_y: Vec<f32>,
    pub(super) bounds_half_z: Vec<f32>,
    pub(super) bounds_offset_x: Vec<f32>,
    pub(super) bounds_offset_y: Vec<f32>,
    pub(super) bounds_offset_z: Vec<f32>,
    pub(super) bounds_corner_radius: Vec<f32>,
    /// Single physical grab authority per slot (`NO_HOLDER` = unheld · s-1122).
    pub(super) holder_slot: Vec<u8>,
}

impl SimArena {
    pub fn with_slots(slot_count: usize) -> Self {
        Self {
            faces: [
                SimFace::with_slots(slot_count),
                SimFace::with_slots(slot_count),
                SimFace::with_slots(slot_count),
            ],
            prev_i: 0,
            published_i: 1,
            work_i: 2,
            epoch: 0,
            this_tick_dirty: Vec::new(),
            this_tick_marked: vec![false; slot_count],
            carry_seen: vec![false; slot_count],
            prev_dirty_slots: Vec::new(),
            prev2_dirty_slots: Vec::new(),
            transform_dirty_epoch: 0,
            state_bits_dirty_epoch: 0,
            masks_dirty_epoch: 0,
            parent_slot: vec![PARENT_ABSENT; slot_count],
            attached_masks: vec![0; slot_count],
            enabled_masks: vec![0; slot_count],
            prev_enabled_masks: vec![0; slot_count],
            scale_x: vec![1.0; slot_count],
            scale_y: vec![1.0; slot_count],
            scale_z: vec![1.0; slot_count],
            bounds_half_x: vec![0.0; slot_count],
            bounds_half_y: vec![0.0; slot_count],
            bounds_half_z: vec![0.0; slot_count],
            bounds_offset_x: vec![0.0; slot_count],
            bounds_offset_y: vec![0.0; slot_count],
            bounds_offset_z: vec![0.0; slot_count],
            bounds_corner_radius: vec![0.0; slot_count],
            holder_slot: vec![NO_HOLDER; slot_count],
        }
    }

    /// Logical slots per face (equal across columns). Not `Vec::capacity`.
    pub fn slot_count(&self) -> usize {
        self.faces[0].slot_count()
    }

    pub fn resize(&mut self, slot_count: usize) {
        for face in &mut self.faces {
            face.resize(slot_count);
        }
        self.this_tick_marked.resize(slot_count, false);
        self.carry_seen.resize(slot_count, false);
        self.parent_slot.resize(slot_count, PARENT_ABSENT);
        self.attached_masks.resize(slot_count, 0);
        self.enabled_masks.resize(slot_count, 0);
        self.prev_enabled_masks.resize(slot_count, 0);
        self.scale_x.resize(slot_count, 1.0);
        self.scale_y.resize(slot_count, 1.0);
        self.scale_z.resize(slot_count, 1.0);
        self.bounds_half_x.resize(slot_count, 0.0);
        self.bounds_half_y.resize(slot_count, 0.0);
        self.bounds_half_z.resize(slot_count, 0.0);
        self.bounds_offset_x.resize(slot_count, 0.0);
        self.bounds_offset_y.resize(slot_count, 0.0);
        self.bounds_offset_z.resize(slot_count, 0.0);
        self.bounds_corner_radius.resize(slot_count, 0.0);
        self.holder_slot.resize(slot_count, NO_HOLDER);
        self.this_tick_dirty.retain(|&s| (s as usize) < slot_count);
        self.prev_dirty_slots.retain(|&s| (s as usize) < slot_count);
        self.prev2_dirty_slots
            .retain(|&s| (s as usize) < slot_count);
        self.this_tick_marked.fill(false);
        for &s in &self.this_tick_dirty {
            self.this_tick_marked[s as usize] = true;
        }
    }

    /// Monotonic face-generation counter (advanced only by [`Self::rotate_faces`]).
    #[inline]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Work generation being built (`epoch + 1` until the next rotate).
    #[inline]
    pub fn work_epoch(&self) -> u64 {
        self.epoch.wrapping_add(1)
    }

    #[inline]
    pub fn transform_dirty_epoch(&self) -> u64 {
        self.transform_dirty_epoch
    }

    #[inline]
    pub fn state_bits_dirty_epoch(&self) -> u64 {
        self.state_bits_dirty_epoch
    }

    /// Last Work-generation that touched durable attached/enabled masks.
    /// Distinct from [`Self::state_bits_dirty_epoch`] (face TELEPORT / state_bits).
    #[inline]
    pub fn masks_dirty_epoch(&self) -> u64 {
        self.masks_dirty_epoch
    }

    #[inline]
    pub fn prev_dirty_slots(&self) -> &[LocalSlotId] {
        &self.prev_dirty_slots
    }

    #[inline]
    pub fn prev2_dirty_slots(&self) -> &[LocalSlotId] {
        &self.prev2_dirty_slots
    }

    #[inline]
    pub fn this_tick_dirty(&self) -> &[LocalSlotId] {
        &self.this_tick_dirty
    }

    #[inline]
    pub fn face_index(&self, role: FaceRole) -> usize {
        match role {
            FaceRole::Prev => self.prev_i as usize,
            FaceRole::Published => self.published_i as usize,
            FaceRole::Work => self.work_i as usize,
        }
    }

    #[inline]
    pub fn prev(&self) -> &SimFace {
        &self.faces[self.prev_i as usize]
    }

    #[inline]
    pub fn published(&self) -> &SimFace {
        &self.faces[self.published_i as usize]
    }

    #[inline]
    pub fn work(&self) -> &SimFace {
        &self.faces[self.work_i as usize]
    }

    /// Escape hatch for bulk Work mutation (x00dc host path should use `write_*`).
    ///
    /// **Must** call [`Self::mark_dirty`] for every touched slot; otherwise the
    /// row misses Carry-Over **and** Published-leave TELEPORT clear (ancestor
    /// regression / sticky snap). Prefer [`Self::write_pos`] /
    /// [`Self::write_rot`] / [`Self::write_teleport`].
    #[inline]
    pub fn work_mut(&mut self) -> &mut SimFace {
        &mut self.faces[self.work_i as usize]
    }

    /// Bootstrap helper: copy the same pose onto **all three** faces (no dirty mark).
    ///
    /// Used once when wiring an existing Epoch sheet into the Arena so all faces
    /// start aligned with sheet poses. Not a tick-path writer — prefer
    /// [`Self::write_pos`] / [`Self::write_rot`] after seed.
    ///
    /// # Panics
    /// If `slot` is out of range (same contract as [`Self::mark_dirty`]).
    pub fn seed_slot(&mut self, slot: LocalSlotId, x: f32, y: f32, z: f32, rot: [f32; 4]) {
        let i = slot as usize;
        assert!(
            i < self.slot_count(),
            "LocalSlotId {slot} out of range (slot_count={})",
            self.slot_count()
        );
        for face in &mut self.faces {
            face.set_pos(slot, x, y, z);
            face.set_rot(slot, rot[0], rot[1], rot[2], rot[3]);
        }
    }

    /// Bootstrap helper: seed world `f64` position + rotation + scale onto all three faces.
    pub fn seed_slot_full(
        &mut self,
        slot: LocalSlotId,
        pos: [f64; 3],
        rot: [f32; 4],
        scale: [f32; 3],
    ) {
        let i = slot as usize;
        assert!(
            i < self.slot_count(),
            "LocalSlotId {slot} out of range (slot_count={})",
            self.slot_count()
        );
        self.scale_x[i] = scale[0];
        self.scale_y[i] = scale[1];
        self.scale_z[i] = scale[2];
        for face in &mut self.faces {
            face.set_world_pos_f64(slot, pos);
            face.set_rot(slot, rot[0], rot[1], rot[2], rot[3]);
            face.set_scale(slot, scale[0], scale[1], scale[2]);
        }
    }

    /// Set world `f64` cell origin on all three faces (2-tier coordinate contract).
    ///
    /// Bootstrap-only: updates the origin metadata without rebasing already-stored
    /// cell-relative `pos_x/y/z` coordinates. Call before seeding slots.
    pub fn set_cell_origin(&mut self, origin: [f64; 3]) {
        for face in &mut self.faces {
            face.set_cell_origin(origin);
        }
    }

    /// Record `slot` as written this Work tick (idempotent per tick).
    ///
    /// Prefer [`Self::write_pos`] / [`Self::write_rot`] / [`Self::write_teleport`],
    /// which call this automatically. Raw [`Self::work_mut`] writers must call it.
    ///
    /// # Panics
    /// If `slot` is out of range (same contract as [`SimFace`] accessors).
    pub fn mark_dirty(&mut self, slot: LocalSlotId) {
        let i = slot as usize;
        assert!(
            i < self.slot_count(),
            "LocalSlotId {slot} out of range (slot_count={})",
            self.slot_count()
        );
        if self.this_tick_marked[i] {
            return;
        }
        self.this_tick_marked[i] = true;
        self.this_tick_dirty.push(slot);
    }

    /// Clear `this_tick_dirty` marks without rotating faces (idle tick cleanup).
    pub fn clear_this_tick_dirty(&mut self) {
        for &slot in &self.this_tick_dirty {
            let i = slot as usize;
            if i < self.this_tick_marked.len() {
                self.this_tick_marked[i] = false;
            }
        }
        self.this_tick_dirty.clear();
    }

    /// Write Work position, mark dirty, bump [`Self::transform_dirty_epoch`].
    pub fn write_pos(&mut self, slot: LocalSlotId, x: f32, y: f32, z: f32) {
        self.work_mut().set_pos(slot, x, y, z);
        self.mark_dirty(slot);
        self.transform_dirty_epoch = self.work_epoch();
    }

    /// Write Work position from world `f64` (2-tier cell-relative `f32`), mark dirty.
    pub fn write_world_pos_f64(&mut self, slot: LocalSlotId, pos: [f64; 3]) {
        self.work_mut().set_world_pos_f64(slot, pos);
        self.mark_dirty(slot);
        self.transform_dirty_epoch = self.work_epoch();
    }

    /// Write Work rotation, mark dirty, bump [`Self::transform_dirty_epoch`].
    pub fn write_rot(&mut self, slot: LocalSlotId, x: f32, y: f32, z: f32, w: f32) {
        self.work_mut().set_rot(slot, x, y, z, w);
        self.mark_dirty(slot);
        self.transform_dirty_epoch = self.work_epoch();
    }

    /// Write Work scale (face + durable column), mark dirty, bump [`Self::transform_dirty_epoch`].
    pub fn write_scale(&mut self, slot: LocalSlotId, sx: f32, sy: f32, sz: f32) {
        let i = slot as usize;
        self.work_mut().set_scale(slot, sx, sy, sz);
        self.scale_x[i] = sx;
        self.scale_y[i] = sy;
        self.scale_z[i] = sz;
        self.mark_dirty(slot);
        self.transform_dirty_epoch = self.work_epoch();
    }

    /// Write Work teleport bit, mark dirty, bump [`Self::state_bits_dirty_epoch`].
    pub fn write_teleport(&mut self, slot: LocalSlotId, on: bool) {
        self.work_mut().set_teleport(slot, on);
        self.mark_dirty(slot);
        self.state_bits_dirty_epoch = self.work_epoch();
    }
}
