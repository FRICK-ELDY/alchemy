//! `EpochSheet` SoA container, row lifecycle, bitset summaries, and `ActiveRowIter`.

use super::columns::{
    vec_clone_from_tracked, ColliderShape, EpochHotGrowCounter, NodeHandle, ReadinessMask,
    TapeError, WorldTransformf64,
};

/// One epoch of SoA columns. `row_id` is stable from alloc until freelist reuse.
#[derive(Clone, Debug, Default)]
pub struct EpochSheet {
    pub epoch_id: u64,
    pub active_summary_words: Vec<u64>,
    pub readiness: Vec<ReadinessMask>,
    pub world_transforms: Vec<WorldTransformf64>,
    pub colliders: Vec<ColliderShape>,
    /// Per-row gravity multiplier (`1.0` default, `[-10.0, 10.0]`; s-789).
    pub gravity_scale: Vec<f32>,
    /// Per-row linear velocity damping in `[1/s]` (`0.0` default, `[0.0, 1.0]`; s-789).
    pub linear_damping: Vec<f32>,
    pub asset_atoms: Vec<[u8; 32]>,
    pub owner_scope: Vec<u32>,
    pub dirty_summary_words: Vec<u64>,
    /// Per-row generation for ABA-safe handles (not in wire snapshot).
    generations: Vec<u32>,
    pub(super) free_list: Vec<u32>,
}

impl EpochSheet {
    pub fn with_capacity(cap: usize) -> Self {
        let words = summary_word_count(cap);
        Self {
            epoch_id: 0,
            active_summary_words: vec![0; words],
            readiness: Vec::with_capacity(cap),
            world_transforms: Vec::with_capacity(cap),
            colliders: Vec::with_capacity(cap),
            gravity_scale: Vec::with_capacity(cap),
            linear_damping: Vec::with_capacity(cap),
            asset_atoms: Vec::with_capacity(cap),
            owner_scope: Vec::with_capacity(cap),
            dirty_summary_words: vec![0; words],
            generations: Vec::with_capacity(cap),
            free_list: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.readiness.len()
    }

    pub fn is_empty(&self) -> bool {
        self.readiness.is_empty()
    }

    /// Allocate a stable row. Freed rows reuse `row_id` with bumped generation.
    pub fn alloc_row(&mut self) -> NodeHandle {
        if let Some(row_id) = self.free_list.pop() {
            let idx = row_id as usize;
            let generation = self.generations[idx].wrapping_add(1);
            self.generations[idx] = generation;
            self.readiness[idx] = ReadinessMask(ReadinessMask::ALLOCATED);
            self.world_transforms[idx] = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
            self.colliders[idx] = ColliderShape::default();
            self.gravity_scale[idx] = crate::scene_store::RIGID_BODY_DEFAULT_GRAVITY_SCALE;
            self.linear_damping[idx] = crate::scene_store::RIGID_BODY_DEFAULT_LINEAR_DAMPING;
            self.asset_atoms[idx] = [0; 32];
            self.owner_scope[idx] = 0;
            self.set_active(row_id, true);
            self.mark_dirty(row_id);
            return NodeHandle { row_id, generation };
        }

        let row_id = self.readiness.len() as u32;
        self.readiness.push(ReadinessMask(ReadinessMask::ALLOCATED));
        self.world_transforms
            .push(WorldTransformf64::identity_at([0.0, 0.0, 0.0]));
        self.colliders.push(ColliderShape::default());
        self.gravity_scale
            .push(crate::scene_store::RIGID_BODY_DEFAULT_GRAVITY_SCALE);
        self.linear_damping
            .push(crate::scene_store::RIGID_BODY_DEFAULT_LINEAR_DAMPING);
        self.asset_atoms.push([0; 32]);
        self.owner_scope.push(0);
        self.generations.push(0);
        self.ensure_summary_capacity(self.readiness.len());
        self.set_active(row_id, true);
        self.mark_dirty(row_id);
        NodeHandle {
            row_id,
            generation: 0,
        }
    }

    /// Soft-delete: row stays in place; handle generation must match to reuse later.
    pub fn tombstone(&mut self, handle: NodeHandle) -> Result<(), TapeError> {
        self.validate_handle(handle)?;
        self.mark_tombstone_slot(handle.row_id);
        Ok(())
    }

    pub fn generation(&self, row_id: u32) -> Option<u32> {
        self.generations.get(row_id as usize).copied()
    }

    /// Grow SoA length by appending slots (never pops `free_list` — safe for Prev mirror sync).
    pub fn ensure_len_append(&mut self, len: usize) {
        while self.readiness.len() < len {
            let row_id = self.readiness.len() as u32;
            self.readiness.push(ReadinessMask(ReadinessMask::TOMBSTONE));
            self.world_transforms
                .push(WorldTransformf64::identity_at([0.0, 0.0, 0.0]));
            self.colliders.push(ColliderShape::default());
            self.gravity_scale
                .push(crate::scene_store::RIGID_BODY_DEFAULT_GRAVITY_SCALE);
            self.linear_damping
                .push(crate::scene_store::RIGID_BODY_DEFAULT_LINEAR_DAMPING);
            self.asset_atoms.push([0; 32]);
            self.owner_scope.push(0);
            self.generations.push(0);
            self.ensure_summary_capacity(self.readiness.len());
            self.set_active(row_id, false);
        }
    }

    /// Full-sheet copy that reuses this sheet's Vec capacities (x0106).
    ///
    /// Records one grow per column whose capacity cannot hold `src`'s length.
    /// Prefer this over `Clone` on the hot path (`commit_prev_from_curr`, tick-start,
    /// publish scratch).
    pub fn clone_columns_from(&mut self, src: &EpochSheet, grows: &mut EpochHotGrowCounter) {
        self.epoch_id = src.epoch_id;
        vec_clone_from_tracked(
            &mut self.active_summary_words,
            &src.active_summary_words,
            grows,
        );
        vec_clone_from_tracked(&mut self.readiness, &src.readiness, grows);
        vec_clone_from_tracked(&mut self.world_transforms, &src.world_transforms, grows);
        vec_clone_from_tracked(&mut self.colliders, &src.colliders, grows);
        vec_clone_from_tracked(&mut self.gravity_scale, &src.gravity_scale, grows);
        vec_clone_from_tracked(&mut self.linear_damping, &src.linear_damping, grows);
        vec_clone_from_tracked(&mut self.asset_atoms, &src.asset_atoms, grows);
        vec_clone_from_tracked(&mut self.owner_scope, &src.owner_scope, grows);
        vec_clone_from_tracked(
            &mut self.dirty_summary_words,
            &src.dirty_summary_words,
            grows,
        );
        vec_clone_from_tracked(&mut self.generations, &src.generations, grows);
        vec_clone_from_tracked(&mut self.free_list, &src.free_list, grows);
    }

    /// Copy one row (including generation) from `src` into this sheet.
    ///
    /// Keeps `free_list` consistent with [`Self::mark_tombstone_slot`] /
    /// SetReadiness resurrect: live→tomb pushes once; tomb→live scrubs.
    pub fn copy_row_from(&mut self, dst_row: u32, src: &EpochSheet, src_row: u32) {
        let d = dst_row as usize;
        let s = src_row as usize;
        if d >= self.readiness.len() || s >= src.readiness.len() {
            return;
        }
        let src_tomb = src.readiness[s].contains(ReadinessMask::TOMBSTONE);
        let was_tomb = self.readiness[d].contains(ReadinessMask::TOMBSTONE);
        self.readiness[d] = src.readiness[s];
        self.world_transforms[d] = src.world_transforms[s];
        self.colliders[d] = src.colliders[s];
        self.gravity_scale[d] = src.gravity_scale[s];
        self.linear_damping[d] = src.linear_damping[s];
        self.asset_atoms[d] = src.asset_atoms[s];
        self.owner_scope[d] = src.owner_scope[s];
        self.generations[d] = src.generations[s];
        self.set_active(dst_row, !src_tomb);
        match (was_tomb, src_tomb) {
            (true, false) => self.free_list.retain(|&id| id != dst_row),
            (false, true) => self.free_list.push(dst_row),
            _ => {}
        }
        self.mark_dirty(dst_row);
    }

    pub(super) fn mark_tombstone_slot(&mut self, row_id: u32) {
        let idx = row_id as usize;
        if idx >= self.readiness.len() {
            return;
        }
        let was_tomb = self.readiness[idx].contains(ReadinessMask::TOMBSTONE);
        self.readiness[idx] = ReadinessMask(ReadinessMask::TOMBSTONE);
        self.gravity_scale[idx] = crate::scene_store::RIGID_BODY_DEFAULT_GRAVITY_SCALE;
        self.linear_damping[idx] = crate::scene_store::RIGID_BODY_DEFAULT_LINEAR_DAMPING;
        self.set_active(row_id, false);
        self.mark_dirty(row_id);
        // `was_tomb` avoids duplicate free_list entries without O(n) contains.
        if !was_tomb {
            self.free_list.push(row_id);
        }
    }

    pub fn validate_handle(&self, handle: NodeHandle) -> Result<(), TapeError> {
        let idx = handle.row_id as usize;
        if idx >= self.readiness.len() {
            return Err(TapeError::OutOfBounds);
        }
        if self.generations[idx] != handle.generation {
            return Err(TapeError::StaleGeneration);
        }
        if self.readiness[idx].contains(ReadinessMask::TOMBSTONE) {
            return Err(TapeError::Tombstoned);
        }
        Ok(())
    }

    pub fn set_transform(
        &mut self,
        row_id: u32,
        transform: WorldTransformf64,
    ) -> Result<(), TapeError> {
        let idx = row_id as usize;
        if idx >= self.world_transforms.len() {
            return Err(TapeError::OutOfBounds);
        }
        if self.readiness[idx].contains(ReadinessMask::TOMBSTONE) {
            return Err(TapeError::Tombstoned);
        }
        if !transform.is_finite() {
            return Err(TapeError::NonFinite);
        }
        self.world_transforms[idx] = transform;
        self.mark_dirty(row_id);
        Ok(())
    }

    pub(super) fn row_index(&self, row_id: u32) -> Result<usize, TapeError> {
        let idx = row_id as usize;
        if idx >= self.readiness.len() {
            return Err(TapeError::OutOfBounds);
        }
        if self.readiness[idx].contains(ReadinessMask::TOMBSTONE) {
            return Err(TapeError::Tombstoned);
        }
        Ok(idx)
    }

    #[inline]
    pub fn set_active(&mut self, row_id: u32, active: bool) {
        let (wi, bi) = word_bit(row_id);
        self.ensure_summary_capacity((row_id as usize) + 1);
        if active {
            self.active_summary_words[wi] |= 1u64 << bi;
        } else {
            self.active_summary_words[wi] &= !(1u64 << bi);
        }
    }

    /// Set per-row `gravity_scale` and `linear_damping` with fail-closed range/finiteness validation (s-789).
    pub fn set_dynamics_params(
        &mut self,
        row_id: u32,
        gravity_scale: f32,
        linear_damping: f32,
    ) -> Result<(), TapeError> {
        let idx = row_id as usize;
        if idx >= self.readiness.len() {
            return Err(TapeError::OutOfBounds);
        }
        if self.readiness[idx].contains(ReadinessMask::TOMBSTONE) {
            return Err(TapeError::Tombstoned);
        }
        if !is_valid_dynamics_params(gravity_scale, linear_damping) {
            return Err(TapeError::NonFinite);
        }
        self.gravity_scale[idx] = gravity_scale;
        self.linear_damping[idx] = linear_damping;
        self.mark_dirty(row_id);
        Ok(())
    }

    /// Fixed-index install for MVCC page adapter (`row_id == local_idx`).
    ///
    /// Keeps [`Self::free_list`] consistent with [`super::PendingPatch::SetReadiness`] /
    /// [`Self::copy_row_from`]. Live writes apply the same finite gate as
    /// [`Self::set_transform`]. Prefer this over raw readiness writes when the same
    /// sheet may also use [`Self::alloc_row`].
    pub fn write_fixed_slot(
        &mut self,
        row_id: u32,
        readiness: ReadinessMask,
        transform: WorldTransformf64,
        collider: ColliderShape,
    ) -> Result<(), TapeError> {
        self.write_fixed_slot_with_dynamics(
            row_id,
            readiness,
            transform,
            collider,
            crate::scene_store::RIGID_BODY_DEFAULT_GRAVITY_SCALE,
            crate::scene_store::RIGID_BODY_DEFAULT_LINEAR_DAMPING,
        )
    }

    /// Like [`Self::write_fixed_slot`], also writing per-row `gravity_scale` and `linear_damping` (s-789).
    pub fn write_fixed_slot_with_dynamics(
        &mut self,
        row_id: u32,
        readiness: ReadinessMask,
        transform: WorldTransformf64,
        collider: ColliderShape,
        gravity_scale: f32,
        linear_damping: f32,
    ) -> Result<(), TapeError> {
        let idx = row_id as usize;
        if idx >= self.readiness.len() {
            return Err(TapeError::OutOfBounds);
        }
        if readiness.contains(ReadinessMask::TOMBSTONE) {
            self.mark_tombstone_slot(row_id);
            return Ok(());
        }
        if !transform.is_finite() || !is_valid_dynamics_params(gravity_scale, linear_damping) {
            return Err(TapeError::NonFinite);
        }
        let was_tomb = self.readiness[idx].contains(ReadinessMask::TOMBSTONE);
        if was_tomb {
            self.free_list.retain(|&id| id != row_id);
        }
        self.readiness[idx] = readiness;
        self.world_transforms[idx] = transform;
        self.colliders[idx] = collider;
        self.gravity_scale[idx] = gravity_scale;
        self.linear_damping[idx] = linear_damping;
        self.set_active(row_id, true);
        self.mark_dirty(row_id);
        Ok(())
    }

    #[inline]
    pub fn mark_dirty(&mut self, row_id: u32) {
        let (wi, bi) = word_bit(row_id);
        self.ensure_summary_capacity((row_id as usize) + 1);
        self.dirty_summary_words[wi] |= 1u64 << bi;
    }

    /// Whether `row_id` currently has its dirty summary bit set.
    #[inline]
    pub fn is_row_dirty(&self, row_id: u32) -> bool {
        let (wi, bi) = word_bit(row_id);
        self.dirty_summary_words
            .get(wi)
            .is_some_and(|w| (w & (1u64 << bi)) != 0)
    }

    /// Clear one row's dirty bit (barrier compensation after a rolled-back patch).
    #[inline]
    pub fn clear_dirty_row(&mut self, row_id: u32) {
        let (wi, bi) = word_bit(row_id);
        if wi < self.dirty_summary_words.len() {
            self.dirty_summary_words[wi] &= !(1u64 << bi);
        }
    }

    pub fn clear_dirty(&mut self) {
        self.dirty_summary_words.fill(0);
    }

    fn ensure_summary_capacity(&mut self, row_count: usize) {
        let need = summary_word_count(row_count);
        if self.active_summary_words.len() < need {
            self.active_summary_words.resize(need, 0);
        }
        if self.dirty_summary_words.len() < need {
            self.dirty_summary_words.resize(need, 0);
        }
    }

    /// Iterate active (non-tombstone summary) row ids via `trailing_zeros` skip.
    pub fn iter_active_rows(&self) -> ActiveRowIter<'_> {
        ActiveRowIter {
            words: &self.active_summary_words,
            word_index: 0,
            current: self.active_summary_words.first().copied().unwrap_or(0),
        }
    }

    pub fn iter_dirty_rows(&self) -> ActiveRowIter<'_> {
        ActiveRowIter {
            words: &self.dirty_summary_words,
            word_index: 0,
            current: self.dirty_summary_words.first().copied().unwrap_or(0),
        }
    }
}

#[inline]
fn is_valid_dynamics_params(gravity_scale: f32, linear_damping: f32) -> bool {
    gravity_scale.is_finite()
        && (crate::scene_store::RIGID_BODY_GRAVITY_SCALE_MIN
            ..=crate::scene_store::RIGID_BODY_GRAVITY_SCALE_MAX)
            .contains(&gravity_scale)
        && linear_damping.is_finite()
        && (crate::scene_store::RIGID_BODY_LINEAR_DAMPING_MIN
            ..=crate::scene_store::RIGID_BODY_LINEAR_DAMPING_MAX)
            .contains(&linear_damping)
}

#[inline]
fn word_bit(row_id: u32) -> (usize, u32) {
    ((row_id / 64) as usize, row_id % 64)
}

#[inline]
fn summary_word_count(row_count: usize) -> usize {
    row_count.div_ceil(64)
}

/// Hierarchical bitset scanner (`tzcnt` / `trailing_zeros`).
pub struct ActiveRowIter<'a> {
    words: &'a [u64],
    word_index: usize,
    current: u64,
}

impl Iterator for ActiveRowIter<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.current != 0 {
                let bit = self.current.trailing_zeros();
                self.current &= self.current - 1;
                return Some((self.word_index as u32) * 64 + bit);
            }
            self.word_index += 1;
            if self.word_index >= self.words.len() {
                return None;
            }
            self.current = self.words[self.word_index];
        }
    }
}
