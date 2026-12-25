//! Single SoA face buffer (`SimFace`) and logical role (`FaceRole`).

use super::super::{LocalSlotId, STATE_IS_GRABBED, STATE_TELEPORT_THIS_TICK};
use crate::tape::{vec_clone_from_tracked, EpochHotGrowCounter};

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
/// `Vec`s and [`Self::resize`]. Parent / attached / enabled / procedural box /
/// `holder_slot` live on [`super::SimArena`] durable (non-rotated) columns;
/// `scale_x/y/z` are mirrored on the face for interpolation and wire publish.
///
/// # Panics
///
/// Slot accessors panic if `slot as usize >= slot_count()` (debug builds also
/// `debug_assert`). Callers must use in-range [`LocalSlotId`]s.
#[derive(Clone, Debug, Default)]
pub struct SimFace {
    /// World `f64` cell origin for this face (2-tier coordinate contract).
    pub(super) cell_origin: [f64; 3],
    pub(super) pos_x: Vec<f32>,
    pub(super) pos_y: Vec<f32>,
    pub(super) pos_z: Vec<f32>,
    pub(super) rot_x: Vec<f32>,
    pub(super) rot_y: Vec<f32>,
    pub(super) rot_z: Vec<f32>,
    pub(super) rot_w: Vec<f32>,
    pub(super) scale_x: Vec<f32>,
    pub(super) scale_y: Vec<f32>,
    pub(super) scale_z: Vec<f32>,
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
        self.scale_x.resize(slot_count, 1.0);
        self.scale_y.resize(slot_count, 1.0);
        self.scale_z.resize(slot_count, 1.0);
        self.state_bits.resize(slot_count, 0);
    }

    /// Copy all SoA columns from `src` in-place, reusing existing `Vec` capacities.
    pub fn clone_columns_from(&mut self, src: &SimFace, grows: &mut EpochHotGrowCounter) {
        self.cell_origin = src.cell_origin;
        vec_clone_from_tracked(&mut self.pos_x, &src.pos_x, grows);
        vec_clone_from_tracked(&mut self.pos_y, &src.pos_y, grows);
        vec_clone_from_tracked(&mut self.pos_z, &src.pos_z, grows);
        vec_clone_from_tracked(&mut self.rot_x, &src.rot_x, grows);
        vec_clone_from_tracked(&mut self.rot_y, &src.rot_y, grows);
        vec_clone_from_tracked(&mut self.rot_z, &src.rot_z, grows);
        vec_clone_from_tracked(&mut self.rot_w, &src.rot_w, grows);
        vec_clone_from_tracked(&mut self.scale_x, &src.scale_x, grows);
        vec_clone_from_tracked(&mut self.scale_y, &src.scale_y, grows);
        vec_clone_from_tracked(&mut self.scale_z, &src.scale_z, grows);
        vec_clone_from_tracked(&mut self.state_bits, &src.state_bits, grows);
    }

    /// World `f64` cell origin for this face (2-tier coordinate contract).
    #[inline]
    pub fn cell_origin(&self) -> [f64; 3] {
        self.cell_origin
    }

    /// Set world `f64` cell origin for this face.
    #[inline]
    pub fn set_cell_origin(&mut self, origin: [f64; 3]) {
        self.cell_origin = origin;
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
    pub fn scale_x(&self) -> &[f32] {
        &self.scale_x
    }

    #[inline]
    pub fn scale_y(&self) -> &[f32] {
        &self.scale_y
    }

    #[inline]
    pub fn scale_z(&self) -> &[f32] {
        &self.scale_z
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

    /// Reconstruct world `f64` position from `cell_origin + f64::from(pos)`.
    ///
    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn world_pos_f64(&self, slot: LocalSlotId) -> [f64; 3] {
        let i = self.index(slot);
        [
            self.cell_origin[0] + f64::from(self.pos_x[i]),
            self.cell_origin[1] + f64::from(self.pos_y[i]),
            self.cell_origin[2] + f64::from(self.pos_z[i]),
        ]
    }

    /// Store world `f64` position as cell-relative `f32` (`pos - cell_origin`).
    ///
    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn set_world_pos_f64(&mut self, slot: LocalSlotId, pos: [f64; 3]) {
        let i = self.index(slot);
        self.pos_x[i] = (pos[0] - self.cell_origin[0]) as f32;
        self.pos_y[i] = (pos[1] - self.cell_origin[1]) as f32;
        self.pos_z[i] = (pos[2] - self.cell_origin[2]) as f32;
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
    #[inline]
    pub fn set_scale(&mut self, slot: LocalSlotId, sx: f32, sy: f32, sz: f32) {
        let i = self.index(slot);
        self.scale_x[i] = sx;
        self.scale_y[i] = sy;
        self.scale_z[i] = sz;
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn scale(&self, slot: LocalSlotId) -> [f32; 3] {
        let i = self.index(slot);
        [self.scale_x[i], self.scale_y[i], self.scale_z[i]]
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

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn set_grabbed(&mut self, slot: LocalSlotId, on: bool) {
        let i = self.index(slot);
        if on {
            self.state_bits[i] |= STATE_IS_GRABBED;
        } else {
            self.state_bits[i] &= !STATE_IS_GRABBED;
        }
    }

    /// # Panics
    /// If `slot` is out of range (see type docs).
    #[inline]
    pub fn is_grabbed(&self, slot: LocalSlotId) -> bool {
        let i = self.index(slot);
        (self.state_bits[i] & STATE_IS_GRABBED) != 0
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
            && self.scale_x.len() == n
            && self.scale_y.len() == n
            && self.scale_z.len() == n
            && self.state_bits.len() == n
    }
}
