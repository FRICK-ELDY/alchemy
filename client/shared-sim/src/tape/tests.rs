use super::*;
use std::mem::{align_of, size_of};

#[test]
fn readiness_tombstone_fails_ready() {
    let m = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TOMBSTONE);
    assert!(!m.is_ready(ReadinessMask::ALLOCATED));
    let ok = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
    assert!(ok.is_ready(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM));
}

#[test]
fn pod_layout_asserts() {
    assert_eq!(size_of::<NodeHandle>(), 8);
    assert_eq!(size_of::<ReadinessMask>(), 8);
    assert_eq!(size_of::<ColliderShape>(), 16);
    assert_eq!(align_of::<ColliderShape>(), 16);
    assert_eq!(size_of::<XpbdConstraintRow>(), 64);
    assert_eq!(align_of::<XpbdConstraintRow>(), 32);
    assert_eq!(align_of::<WorldTransformf64>(), 32);
    assert_eq!(size_of::<WorldTransformf64>() % 32, 0);
    let _ = bytemuck::bytes_of(&WorldTransformf64::default());
    let _ = bytemuck::bytes_of(&ColliderShape::default());
    let _ = bytemuck::bytes_of(&XpbdConstraintRow::default());
}

#[test]
fn clone_columns_from_reuses_capacity_after_warmup() {
    let mut src = EpochSheet::with_capacity(8);
    let _ = src.alloc_row();
    let _ = src.alloc_row();
    let mut dst = EpochSheet::with_capacity(8);
    let mut grows = EpochHotGrowCounter::default();
    dst.clone_columns_from(&src, &mut grows);
    // First copy may grow summary/free_list columns depending on with_capacity layout.
    grows.begin_tick();
    dst.clone_columns_from(&src, &mut grows);
    assert_eq!(grows.tick_grows(), 0);
    assert_eq!(dst.len(), src.len());
    assert_eq!(dst.epoch_id, src.epoch_id);
}

#[test]
fn alloc_tombstone_reuses_row_with_new_generation() {
    let mut sheet = EpochSheet::with_capacity(4);
    let a = sheet.alloc_row();
    assert_eq!(a.row_id, 0);
    assert_eq!(a.generation, 0);
    sheet.tombstone(a).unwrap();
    assert!(sheet.validate_handle(a).is_err());
    let b = sheet.alloc_row();
    assert_eq!(b.row_id, 0);
    assert_eq!(b.generation, 1);
    assert!(sheet.validate_handle(a).is_err());
    assert!(sheet.validate_handle(b).is_ok());
}

#[test]
fn hierarchical_bitset_skips_empty_words() {
    let mut sheet = EpochSheet::with_capacity(128);
    // Force capacity across 2+ words without marking all active.
    for _ in 0..130 {
        let _ = sheet.alloc_row();
    }
    for i in 0..130u32 {
        sheet
            .tombstone(NodeHandle {
                row_id: i,
                generation: 0,
            })
            .unwrap();
    }
    // Re-activate sparse rows in word 0 and word 2 territory.
    let h0 = sheet.alloc_row();
    let mut last = h0;
    for _ in 0..128 {
        last = sheet.alloc_row();
    }
    // Clear and set only a few actives far apart.
    sheet.active_summary_words.fill(0);
    sheet.set_active(0, true);
    sheet.set_active(64, true);
    sheet.set_active(129, true);
    let rows: Vec<_> = sheet.iter_active_rows().collect();
    assert_eq!(rows, vec![0, 64, 129]);
    let _ = last;
}

#[test]
fn non_finite_transform_rejected() {
    let mut sheet = EpochSheet::with_capacity(1);
    let h = sheet.alloc_row();
    let mut bad = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
    bad.position[1] = f64::NAN;
    assert_eq!(
        sheet.set_transform(h.row_id, bad),
        Err(TapeError::NonFinite)
    );
}

#[test]
fn set_readiness_tombstone_enters_free_list() {
    let mut sheet = EpochSheet::with_capacity(2);
    let a = sheet.alloc_row();
    let _ = sheet.alloc_row();
    let errs = sheet.apply_patches(&[PendingPatch::SetReadiness {
        row_id: a.row_id,
        mask: ReadinessMask(ReadinessMask::TOMBSTONE),
    }]);
    assert!(errs.is_empty());
    let reused = sheet.alloc_row();
    assert_eq!(reused.row_id, a.row_id);
    assert_eq!(reused.generation, 1);
    assert!(sheet.validate_handle(a).is_err());
}

#[test]
fn copy_row_from_live_to_tomb_enters_free_list() {
    let mut dst = EpochSheet::with_capacity(1);
    let mut src = EpochSheet::with_capacity(1);
    let h = dst.alloc_row();
    let s = src.alloc_row();
    src.tombstone(s).unwrap();
    dst.copy_row_from(h.row_id, &src, s.row_id);
    assert!(dst.readiness[h.row_id as usize].contains(ReadinessMask::TOMBSTONE));
    let reused = dst.alloc_row();
    assert_eq!(reused.row_id, h.row_id);
}

#[test]
fn set_readiness_resurrect_removes_from_free_list() {
    let mut sheet = EpochSheet::with_capacity(1);
    let a = sheet.alloc_row();
    sheet.apply_patches(&[PendingPatch::SetReadiness {
        row_id: a.row_id,
        mask: ReadinessMask(ReadinessMask::TOMBSTONE),
    }]);
    sheet.apply_patches(&[PendingPatch::SetReadiness {
        row_id: a.row_id,
        mask: ReadinessMask(ReadinessMask::ALLOCATED),
    }]);
    let b = sheet.alloc_row();
    // Must append a new row_id, not reuse resurrected slot via free_list.
    assert_eq!(b.row_id, 1);
}

#[test]
fn or_readiness_tombstone_enters_free_list() {
    let mut sheet = EpochSheet::with_capacity(1);
    let a = sheet.alloc_row();
    let errs = sheet.apply_patches(&[PendingPatch::OrReadiness {
        row_id: a.row_id,
        bits: ReadinessMask::TOMBSTONE,
    }]);
    assert!(errs.is_empty());
    let reused = sheet.alloc_row();
    assert_eq!(reused.row_id, a.row_id);
    assert_eq!(reused.generation, 1);
}

#[test]
fn ensure_len_append_ignores_freelist() {
    let mut sheet = EpochSheet::with_capacity(2);
    let a = sheet.alloc_row();
    sheet.tombstone(a).unwrap();
    assert_eq!(sheet.len(), 1);
    sheet.ensure_len_append(3);
    assert_eq!(sheet.len(), 3);
    // freelist still has `a`; append did not consume it
    let reused = sheet.alloc_row();
    assert_eq!(reused.row_id, a.row_id);
}

#[test]
fn pending_patch_preserves_physics_coords() {
    let mut sheet = EpochSheet::with_capacity(2);
    let a = sheet.alloc_row();
    let b = sheet.alloc_row();
    sheet
        .set_transform(a.row_id, WorldTransformf64::identity_at([1.0, 2.0, 3.0]))
        .unwrap();
    sheet.readiness[a.row_id as usize] =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::DYNAMIC);
    let patches = vec![
        PendingPatch::SetTransform {
            row_id: a.row_id,
            transform: WorldTransformf64::identity_at([9.0, 9.0, 9.0]),
            preserve_physics_coords: true,
        },
        PendingPatch::SetTransform {
            row_id: b.row_id,
            transform: WorldTransformf64::identity_at([4.0, 5.0, 6.0]),
            preserve_physics_coords: true,
        },
    ];
    let errs = sheet.apply_patches(&patches);
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].1, TapeError::PhysicsCoordsPreserved);
    assert_eq!(
        sheet.world_transforms[a.row_id as usize].position,
        [1.0, 2.0, 3.0]
    );
    assert_eq!(
        sheet.world_transforms[b.row_id as usize].position,
        [4.0, 5.0, 6.0]
    );
}

#[test]
fn write_fixed_slot_tombstone_and_resurrect_keeps_free_list() {
    let mut sheet = EpochSheet::with_capacity(2);
    sheet.ensure_len_append(2);
    let live =
        ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::DYNAMIC);
    let xf = WorldTransformf64::identity_at([1.0, 0.0, 0.0]);
    sheet
        .write_fixed_slot(0, live, xf, ColliderShape::default())
        .unwrap();
    assert!(!sheet.readiness[0].contains(ReadinessMask::TOMBSTONE));

    sheet
        .write_fixed_slot(
            0,
            ReadinessMask(ReadinessMask::TOMBSTONE),
            WorldTransformf64::default(),
            ColliderShape::default(),
        )
        .unwrap();
    assert!(sheet.readiness[0].contains(ReadinessMask::TOMBSTONE));

    // Freelist should reuse row 0 on alloc after fixed-slot tombstone.
    let reused = sheet.alloc_row();
    assert_eq!(reused.row_id, 0);

    // Pad slot 1 is still TOMBSTONE from ensure_len_append (not on freelist).
    // write_fixed_slot resurrect must scrub if it were listed; live write on 1 works.
    sheet
        .write_fixed_slot(1, live, xf, ColliderShape::default())
        .unwrap();
    assert!(!sheet.readiness[1].contains(ReadinessMask::TOMBSTONE));
    let next = sheet.alloc_row();
    // row 0 was allocated above; freelist empty → append
    assert_eq!(next.row_id, 2);
}

#[test]
fn write_fixed_slot_rejects_non_finite() {
    let mut sheet = EpochSheet::with_capacity(1);
    sheet.ensure_len_append(1);
    let live = ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
    let mut bad = WorldTransformf64::identity_at([0.0, 0.0, 0.0]);
    bad.position[0] = f64::NAN;
    assert_eq!(
        sheet.write_fixed_slot(0, live, bad, ColliderShape::default()),
        Err(TapeError::NonFinite)
    );
    assert!(sheet.readiness[0].contains(ReadinessMask::TOMBSTONE));
}
