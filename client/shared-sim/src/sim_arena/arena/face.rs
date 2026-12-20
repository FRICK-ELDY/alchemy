//! Single SoA face buffer (`SimFace`) and logical role (`FaceRole`).

use super::super::{LocalSlotId, STATE_TELEPORT_THIS_TICK};

/// Which logical face a buffer currently plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaceRole {
    Prev,
    Published,
    Work,
}

/// One SoA face: cell-relative transforms + per-slot state bits.
///
/// Guarantees: all column lengths stay equal ([`Self::slot_count`]) via private
/// `Vec`s and [`Self::resize`]. Parent / attached / enabled / scale / procedural
/// box live on [`super::SimArena`] durable (non-rotated) columns — not on the face.
///
/// # Panics
///
/// Slot accessors panic if `slot as usize >= slot_count()` (debug builds also
/// `debug_assert`). Callers must use in-range [`LocalSlotId`]s.
#[derive(Clone, Debug, Default)]
pub struct SimFace {
    pub(super) pos_x: Vec<f32>,
    pub(super) pos_y: Vec<f32>,
    pub(super) pos_z: Vec<f32>,
    pub(super) rot_x: Vec<f32>,
    pub(super) rot_y: Vec<f32>,
    pub(super) rot_z: Vec<f32>,
    pub(super) rot_w: Vec<f32>,
    pub(super) state_bits: Vec<u64>,
}

impl SimFace {
    pub fn with_slots(slot_count: usize) -> Self {
        let mut face = Self::default();
        face.resize(slot_count);
        face
    }

    /// Resize every SoA column to the same logical slot count.
    pub fn resize(&mut self, slot_count: usize) {
        self.pos_x.resize(slot_count, 0.0);
        self.pos_y.resize(slot_count, 0.0);
        self.pos_z.resize(slot_count, 0.0);
        self.rot_x.resize(slot_count, 0.0);
        self.rot_y.resize(slot_count, 0.0);
        self.rot_z.resize(slot_count, 0.0);
        self.rot_w.resize(slot_count, 1.0);
        self.state_bits.resize(slot_count, 0);
    }

    /// Number of logical slots (equal column lengths). Not `Vec::capacity`.
    #[inline]
    pub fn slot_count(&self) -> usize {
        self.pos_x.len()
    }

    #[inline]
    pub fn pos_x(&self) -> &[f32] {
        &self.pos_x
    }

    #[inline]
    pub fn pos_y(&self) -> &[f32] {
        &self.pos_y
    }

    #[inline]
    pub fn pos_z(&self) -> &[f32] {
        &self.pos_z
    }

    #[inline]
    pub fn rot_x(&self) -> &[f32] {
        &self.rot_x
    }

    #[inline]
    pub fn rot_y(&self) -> &[f32] {
        &self.rot_y
    }

    #[inline]
    pub fn rot_z(&self) -> &[f32] {
        &self.rot_z
    }

    #[inline]
    pub fn rot_w(&self) -> &[f32] {
        &self.rot_w
    }

    #[inline]
    pub fn state_bits(&self) -> &[u64] {
        &self.state_bits
    }

    #[inline]
    fn index(&self, slot: LocalSlotId) -> usize {
        let i = slot as usize;
        debug_assert!(
            i < self.slot_count(),
            "LocalSlotId {slot} out of range (slot_count={})",
            self.slot_count()
        );
        i
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn set_pos(&mut self, slot: LocalSlotId, x: f32, y: f32, z: f32) {
        let i = self.index(slot);
        self.pos_x[i] = x;
        self.pos_y[i] = y;
        self.pos_z[i] = z;
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn pos(&self, slot: LocalSlotId) -> [f32; 3] {
        let i = self.index(slot);
        [self.pos_x[i], self.pos_y[i], self.pos_z[i]]
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn set_rot(&mut self, slot: LocalSlotId, x: f32, y: f32, z: f32, w: f32) {
        let i = self.index(slot);
        self.rot_x[i] = x;
        self.rot_y[i] = y;
        self.rot_z[i] = z;
        self.rot_w[i] = w;
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn rot(&self, slot: LocalSlotId) -> [f32; 4] {
        let i = self.index(slot);
        [self.rot_x[i], self.rot_y[i], self.rot_z[i], self.rot_w[i]]
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    ///
    /// Does not auto-clear on rotate — see [`crate::sim_arena`] module docs.
    #[inline]
    pub fn set_teleport(&mut self, slot: LocalSlotId, on: bool) {
        let i = self.index(slot);
        if on {
            self.state_bits[i] |= STATE_TELEPORT_THIS_TICK;
        } else {
            self.state_bits[i] &= !STATE_TELEPORT_THIS_TICK;
        }
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn is_teleport(&self, slot: LocalSlotId) -> bool {
        let i = self.index(slot);
        (self.state_bits[i] & STATE_TELEPORT_THIS_TICK) != 0
    }

    #[cfg(test)]
    pub(super) fn columns_aligned(&self) -> bool {
        let n = self.pos_x.len();
        self.pos_y.len() == n
            && self.pos_z.len() == n
            && self.rot_x.len() == n
            && self.rot_y.len() == n
            && self.rot_z.len() == n
            && self.rot_w.len() == n
            && self.state_bits.len() == n
    }
}
