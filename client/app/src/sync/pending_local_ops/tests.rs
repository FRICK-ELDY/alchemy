use std::sync::Arc;

use alchemy_shared_sim::tape::EpochSheet;

use super::*;

fn mid_error_pair() -> (PendingPose, PendingPose) {
    // ~0.2 m — inside blend band with defaults.
    (
        PendingPose::xyz(0.2, 0.0, 0.0),
        PendingPose::xyz(0.0, 0.0, 0.0),
    )
}

#[test]
fn gate_release_acquire_push_snap_clear() {
    let gate = PendingLocalGate::new();
    assert!(!gate.any_pending());

    gate.push_pose(1, PendingPose::xyz(0.2, 0.0, 0.0));
    assert!(gate.any_pending());
    assert!(gate.display_override(1).is_some());

    let (_, mode) = gate
        .reconcile(1, PendingPose::xyz(0.0, 0.0, 0.0), true)
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!(
        !gate.any_pending(),
        "Snap must Release-store false so draw skips mutex"
    );
    assert!(gate.display_override(1).is_none());

    gate.push_pose(2, PendingPose::xyz(0.1, 0.0, 0.0));
    assert!(gate.any_pending());
    gate.clear(2);
    assert!(!gate.any_pending());
}

#[test]
fn teleport_skips_blend_and_snaps() {
    let smoothing = ErrorSmoothing::default();
    let (pred, auth) = mid_error_pair();

    let (out_blend, mode_blend) = smoothing.reconcile(pred, auth, false);
    assert_eq!(mode_blend, ReconcileMode::Blend);
    assert!(out_blend.x < pred.x && out_blend.x > auth.x);

    let (out_tp, mode_tp) = smoothing.reconcile(pred, auth, true);
    assert_eq!(mode_tp, ReconcileMode::Snap);
    assert!((out_tp.x - auth.x).abs() < 1e-5);

    let mut ops = PendingLocalOps::new();
    ops.push_pose(7, pred);
    let (out, mode) = ops.reconcile(7, auth, true).unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!((out.x - auth.x).abs() < 1e-5);
    assert!(
        ops.display_override(7).is_none(),
        "Snap/teleport removes entry so Epoch path owns display"
    );
    assert!(ops.is_empty());
}

#[test]
fn large_error_snap_clears_entry() {
    let mut ops = PendingLocalOps::new();
    ops.push_pose(3, PendingPose::xyz(2.0, 0.0, 0.0));
    let (out, mode) = ops
        .reconcile(3, PendingPose::xyz(0.0, 0.0, 0.0), false)
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!((out.x - 0.0).abs() < 1e-5);
    assert!(!ops.has_override(3));
}

#[test]
fn smoothing_does_not_mutate_published_arc() {
    let mut sheet = EpochSheet::with_capacity(4);
    let h = sheet.alloc_row();
    sheet
        .set_transform(h.row_id, WorldTransformf64::identity_at([3.0, 0.0, 0.0]))
        .unwrap();
    sheet.owner_scope[h.row_id as usize] = 42;

    let snaps = EpochSnapshotPair::new(sheet.clone(), sheet);
    let before = snaps.load_pair();
    let curr_ptr = Arc::as_ptr(&before.curr);
    let prev_ptr = Arc::as_ptr(&before.prev);
    let faces_ptr = Arc::as_ptr(&before);
    let pos_before = before.curr.world_transforms[h.row_id as usize].position;

    let mut ops = PendingLocalOps::new();
    ops.push_pose(42, PendingPose::xyz(3.2, 0.0, 0.0));
    let (out, mode) = ops
        .reconcile_from_published(&snaps, 42, h.row_id, false)
        .unwrap();
    assert_eq!(mode, ReconcileMode::Blend);
    assert!(out.x < 3.2);

    let after = snaps.load_pair();
    assert!(
        Arc::ptr_eq(&before, &after),
        "EpochFaces Arc must be unchanged"
    );
    assert_eq!(Arc::as_ptr(&after), faces_ptr);
    assert_eq!(Arc::as_ptr(&after.curr), curr_ptr);
    assert_eq!(Arc::as_ptr(&after.prev), prev_ptr);
    assert_eq!(
        after.curr.world_transforms[h.row_id as usize].position, pos_before,
        "sheet transform must not be rewritten"
    );
    assert!(ops.has_override(42));
}

#[test]
fn reconcile_from_published_rejects_owner_mismatch() {
    let mut sheet = EpochSheet::with_capacity(4);
    let h = sheet.alloc_row();
    sheet
        .set_transform(h.row_id, WorldTransformf64::identity_at([1.0, 0.0, 0.0]))
        .unwrap();
    sheet.owner_scope[h.row_id as usize] = 99;

    let snaps = EpochSnapshotPair::new(sheet.clone(), sheet);
    let mut ops = PendingLocalOps::new();
    ops.push_pose(42, PendingPose::xyz(1.2, 0.0, 0.0));
    assert!(ops
        .reconcile_from_published(&snaps, 42, h.row_id, false)
        .is_none());
    assert!(ops.has_override(42), "mismatch must not clear pending");
}

#[test]
fn keep_within_threshold() {
    let smoothing = ErrorSmoothing::default();
    let pred = PendingPose::xyz(0.02, 0.0, 0.0);
    let auth = PendingPose::xyz(0.0, 0.0, 0.0);
    let (out, mode) = smoothing.reconcile(pred, auth, false);
    assert_eq!(mode, ReconcileMode::Keep);
    assert!((out.x - 0.02).abs() < 1e-5);
}

#[test]
fn large_error_snaps_without_teleport() {
    let smoothing = ErrorSmoothing::default();
    let pred = PendingPose::xyz(2.0, 0.0, 0.0);
    let auth = PendingPose::xyz(0.0, 0.0, 0.0);
    let (out, mode) = smoothing.reconcile(pred, auth, false);
    assert_eq!(mode, ReconcileMode::Snap);
    assert!((out.x - 0.0).abs() < 1e-5);
}
