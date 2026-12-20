//! Field-level frame-boundary patches (`PendingPatch`) applied onto `EpochSheet`.

use super::columns::{ColliderShape, ReadinessMask, TapeError, WorldTransformf64};
use super::sheet::EpochSheet;

/// Field-level diff applied at the frame-boundary patch merge.
#[derive(Clone, Debug, PartialEq)]
pub enum PendingPatch {
    SetReadiness {
        row_id: u32,
        mask: ReadinessMask,
    },
    OrReadiness {
        row_id: u32,
        bits: u64,
    },
    ClearReadiness {
        row_id: u32,
        bits: u64,
    },
    SetCollider {
        row_id: u32,
        shape: ColliderShape,
    },
    SetAssetAtom {
        row_id: u32,
        blake3: [u8; 32],
    },
    SetOwnerScope {
        row_id: u32,
        scope: u32,
    },
    /// Editor transform commit. Skipped when `preserve_physics_coords` and row is DYNAMIC.
    SetTransform {
        row_id: u32,
        transform: WorldTransformf64,
        preserve_physics_coords: bool,
    },
}

impl EpochSheet {
    pub fn apply_patches(&mut self, patches: &[PendingPatch]) -> Vec<(usize, TapeError)> {
        let mut errors = Vec::new();
        for (i, patch) in patches.iter().enumerate() {
            if let Err(e) = self.apply_one(patch) {
                errors.push((i, e));
            }
        }
        self.epoch_id = self.epoch_id.wrapping_add(1);
        errors
    }

    fn apply_one(&mut self, patch: &PendingPatch) -> Result<(), TapeError> {
        match *patch {
            PendingPatch::SetReadiness { row_id, mask } => {
                // Allow writing TOMBSTONE even if already allocated; do not use
                // `row_index` (rejects tombstones) so patches can delete rows.
                let idx = row_id as usize;
                if idx >= self.readiness.len() {
                    return Err(TapeError::OutOfBounds);
                }
                if mask.contains(ReadinessMask::TOMBSTONE) {
                    self.mark_tombstone_slot(row_id);
                } else {
                    let was_tomb = self.readiness[idx].contains(ReadinessMask::TOMBSTONE);
                    if was_tomb {
                        // Resurrection only: O(n) scrub; live→live skips retain.
                        self.free_list.retain(|&id| id != row_id);
                    }
                    self.readiness[idx] = mask;
                    self.set_active(row_id, true);
                    self.mark_dirty(row_id);
                }
            }
            PendingPatch::OrReadiness { row_id, bits } => {
                let idx = row_id as usize;
                if idx >= self.readiness.len() {
                    return Err(TapeError::OutOfBounds);
                }
                if bits & ReadinessMask::TOMBSTONE != 0 {
                    self.mark_tombstone_slot(row_id);
                } else {
                    if self.readiness[idx].contains(ReadinessMask::TOMBSTONE) {
                        return Err(TapeError::Tombstoned);
                    }
                    self.readiness[idx] = self.readiness[idx].with_bits(bits);
                    self.mark_dirty(row_id);
                }
            }
            PendingPatch::ClearReadiness { row_id, bits } => {
                let idx = self.row_index(row_id)?;
                self.readiness[idx] = self.readiness[idx].without_bits(bits);
                self.mark_dirty(row_id);
            }
            PendingPatch::SetCollider { row_id, shape } => {
                let idx = self.row_index(row_id)?;
                self.colliders[idx] = shape;
                self.mark_dirty(row_id);
            }
            PendingPatch::SetAssetAtom { row_id, blake3 } => {
                let idx = self.row_index(row_id)?;
                self.asset_atoms[idx] = blake3;
                self.mark_dirty(row_id);
            }
            PendingPatch::SetOwnerScope { row_id, scope } => {
                let idx = self.row_index(row_id)?;
                self.owner_scope[idx] = scope;
                self.mark_dirty(row_id);
            }
            PendingPatch::SetTransform {
                row_id,
                transform,
                preserve_physics_coords,
            } => {
                let idx = self.row_index(row_id)?;
                if preserve_physics_coords && self.readiness[idx].is_ready(ReadinessMask::DYNAMIC) {
                    return Err(TapeError::PhysicsCoordsPreserved);
                }
                self.set_transform(row_id, transform)?;
            }
        }
        Ok(())
    }
}
