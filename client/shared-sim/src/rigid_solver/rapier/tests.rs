use std::collections::HashSet;

use super::RapierRigidSolver;
use crate::rigid_solver::step2_rigid;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};

#[test]
fn s883_rapier_offset_box_rests_and_live_updates_offset() {
    let mut sheet = EpochSheet::with_capacity(1);
    let row = sheet.alloc_row();
    let idx = row.row_id as usize;
    let mut xf = WorldTransformf64::identity_at([0.0, 1.5, 0.0]);
    xf.inv_mass = 1.0;
    if let Err(err) = sheet.set_transform(row.row_id, xf) {
        panic!("set_transform failed: {err:?}");
    }
    sheet.colliders[idx] = ColliderShape::box_shape([0.5, 0.5, 0.5], [0.0, -0.5, 0.0]);
    sheet.readiness[idx] = ReadinessMask(
        ReadinessMask::ALLOCATED
            | ReadinessMask::TRANSFORM
            | ReadinessMask::COLLIDER
            | ReadinessMask::DYNAMIC,
    );

    let mut rigid_rows = HashSet::new();
    rigid_rows.insert(row.row_id);
    let mut solver = RapierRigidSolver::new();

    for _ in 0..240 {
        let tick_start = sheet.clone();
        solver.sync_from_sheet(&tick_start, &sheet, &rigid_rows, 1.0 / 60.0);
        step2_rigid(&mut solver, 1.0 / 60.0);
        solver.write_back_to_sheet(&mut sheet);
    }
    let y1 = sheet.world_transforms[idx].position[1];
    assert!(
        (y1 - 1.0).abs() < 0.05,
        "offset BoxCollider must settle at y ~= 1.0, got y={y1}"
    );

    // Live-edit offset from -0.5 to 0.0: Rapier must update local collider offset and wake body,
    // allowing it to drop down to y ~= 0.5.
    sheet.colliders[idx] = ColliderShape::box_shape([0.5, 0.5, 0.5], [0.0, 0.0, 0.0]);
    for _ in 0..240 {
        let tick_start = sheet.clone();
        solver.sync_from_sheet(&tick_start, &sheet, &rigid_rows, 1.0 / 60.0);
        step2_rigid(&mut solver, 1.0 / 60.0);
        solver.write_back_to_sheet(&mut sheet);
    }
    let y2 = sheet.world_transforms[idx].position[1];
    assert!(
        (y2 - 0.5).abs() < 0.05,
        "live offset edit to 0 must wake and drop body to y ~= 0.5, got y={y2}"
    );
}
