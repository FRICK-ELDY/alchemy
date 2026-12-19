use super::*;
use crate::sim_pages::KinematicPoseF32;

fn identity_pose(px: f32, py: f32, pz: f32) -> KinematicPoseF32 {
    KinematicPoseF32 {
        px,
        py,
        pz,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
    }
}

fn quat_dot(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    a.0 * b.0 + a.1 * b.1 + a.2 * b.2 + a.3 * b.3
}

fn quat_pose_error(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> f32 {
    // Same orientation if |dot| ≈ 1.
    1.0 - quat_dot(a, b).abs().min(1.0)
}

#[test]
fn smallest_three_roundtrip() {
    let samples = [
        (0.0, 0.0, 0.0, 1.0),
        (1.0, 0.0, 0.0, 0.0),
        (0.0, 1.0, 0.0, 0.0),
        (0.0, 0.0, 1.0, 0.0),
        (0.5, 0.5, 0.5, 0.5),
        (0.18257418, 0.36514837, 0.5477226, 0.73029673),
        (-0.3, 0.4, -0.5, 0.7),
    ];
    for (qx, qy, qz, qw) in samples {
        let packed = pack_quaternion_smallest_three(qx, qy, qz, qw);
        let unpacked = unpack_quaternion_smallest_three(packed);
        let mut n = (qx, qy, qz, qw);
        let len = (n.0 * n.0 + n.1 * n.1 + n.2 * n.2 + n.3 * n.3).sqrt();
        n = (n.0 / len, n.1 / len, n.2 / len, n.3 / len);
        assert!(
            quat_pose_error(n, unpacked) < 2e-3,
            "pose error too large for ({qx},{qy},{qz},{qw}) -> {unpacked:?}"
        );
    }
}

#[test]
fn quat_negation_same_pose() {
    let q = (0.18257418, 0.36514837, 0.5477226, 0.73029673);
    let nq = (-q.0, -q.1, -q.2, -q.3);
    let p = pack_quaternion_smallest_three(q.0, q.1, q.2, q.3);
    let pn = pack_quaternion_smallest_three(nq.0, nq.1, nq.2, nq.3);
    assert_eq!(p, pn, "q and -q must pack identically");
    let u = unpack_quaternion_smallest_three(p);
    assert!(quat_pose_error(q, u) < 2e-3);
    assert!(quat_pose_error(nq, u) < 2e-3);
}

#[test]
fn dirty_survives_skipped_net_tick() {
    let mut page = HotPhysicsPage::zeroed_page();
    page.set_active(3, true);
    assert!(page.try_set_kinematic_pose(3, identity_pose(1.0, 2.0, 3.0)));

    let mut acc = WireDirtyAccumulator::from_arena_capacity(4);
    let slot = 1usize;
    // Sim tick N: dirty, absorb, then page clears dirty (as fork/commit would).
    acc.absorb(slot, &page).expect("in range");
    page.dirty_entity_mask = [0; BITMASK_WORDS];

    // Skipped net tick: no new dirty on page, still absorb (OR keeps prior).
    acc.absorb(slot, &page).expect("in range");

    let mut entity_of = [0u32; ENTITIES_PER_PAGE];
    entity_of[3] = 42;
    let mut out = Vec::new();
    extract_dirty_records_into(
        &page,
        &entity_of,
        acc.slot_mask(slot).expect("slot"),
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].entity_id, 42);
    assert_eq!(out[0].local_hint, 3);
    assert_eq!(out[0].pos_xyz, [1.0, 2.0, 3.0]);

    acc.clear_after_publish();
    extract_dirty_records_into(
        &page,
        &entity_of,
        acc.slot_mask(slot).expect("slot"),
        &mut out,
    );
    assert!(out.is_empty());
}

#[test]
fn detach_bits_preserves_post_pack_redirty() {
    let mut page = HotPhysicsPage::zeroed_page();
    page.set_active(3, true);
    assert!(page.try_set_kinematic_pose(3, identity_pose(1.0, 0.0, 0.0)));

    let mut acc = WireDirtyAccumulator::from_arena_capacity(1);
    acc.absorb(0, &page).expect("in range");
    let mut inflight = [0u64; BITMASK_WORDS];
    inflight[0] = 1u64 << 3;
    acc.detach_bits(0, &inflight).expect("detach");
    assert_eq!(acc.slot_mask(0).unwrap()[0] & (1 << 3), 0);

    // Re-dirty after pack (new absorb) must survive a late "success" (no restore).
    page.dirty_entity_mask = [0; BITMASK_WORDS];
    page.mark_dirty(3);
    acc.absorb(0, &page).expect("in range");
    assert_ne!(acc.slot_mask(0).unwrap()[0] & (1 << 3), 0);

    // Failure path: restore of the old inflight must OR, not wipe the re-dirty.
    acc.restore_bits(0, &inflight).expect("restore");
    assert_ne!(acc.slot_mask(0).unwrap()[0] & (1 << 3), 0);
}

#[test]
fn reuse_clears_stale_dirty() {
    let mut page_old = HotPhysicsPage::zeroed_page();
    page_old.set_active(7, true);
    assert!(page_old.try_set_kinematic_pose(7, identity_pose(9.0, 0.0, 0.0)));

    let mut acc = WireDirtyAccumulator::from_arena_capacity(2);
    let slot = 0usize;
    acc.absorb(slot, &page_old).expect("in range");

    // Contract A: clear before reusing the pool slot for a different page/entity set.
    acc.clear_slot(slot).expect("in range");

    let mut page_new = HotPhysicsPage::zeroed_page();
    page_new.set_active(1, true);
    assert!(page_new.try_set_kinematic_pose(1, identity_pose(0.0, 5.0, 0.0)));
    acc.absorb(slot, &page_new).expect("in range");

    let mut entity_of = [0u32; ENTITIES_PER_PAGE];
    entity_of[1] = 100;
    entity_of[7] = 999; // must not appear
    let mut out = Vec::new();
    extract_dirty_records_into(
        &page_new,
        &entity_of,
        acc.slot_mask(slot).expect("slot"),
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].entity_id, 100);
    assert_eq!(out[0].local_hint, 1);
    assert!(!out.iter().any(|r| r.entity_id == 999));
}

#[test]
fn absorb_out_of_range_is_err() {
    let page = HotPhysicsPage::zeroed_page();
    // Pool habit is HISTORY_TICKS+N; capacity must match — undersized accumulator errs.
    let mut acc = WireDirtyAccumulator::from_arena_capacity(64);
    assert_eq!(
        acc.absorb(64, &page),
        Err(DirtyAccumError::SlotOutOfRange {
            page_slot: 64,
            capacity: 64,
        })
    );
    assert_eq!(
        acc.clear_slot(128),
        Err(DirtyAccumError::SlotOutOfRange {
            page_slot: 128,
            capacity: 64,
        })
    );
}

#[test]
fn for_arena_matches_pool_capacity() {
    let arena = MvccPageArena::new(128 + 16);
    let acc = WireDirtyAccumulator::for_arena(&arena);
    assert_eq!(acc.slot_capacity(), arena.capacity());
    assert_eq!(acc.slot_capacity(), 144);
}

#[test]
fn extract_skips_inactive_even_if_dirty_acc() {
    // Quarantine / despawn: deactivate + mark_dirty. Pose dirty lane must not emit
    // inactive locals; structure removal is §4.7 / x0024 snapshot.
    let mut page = HotPhysicsPage::zeroed_page();
    page.set_active(0, true);
    assert!(page.try_set_kinematic_pose(0, identity_pose(1.0, 0.0, 0.0)));
    page.quarantine_slot(1);
    assert!(!page.is_active(1));
    assert_ne!(page.dirty_entity_mask[0] & (1u64 << 1), 0);

    let mut acc = WireDirtyAccumulator::from_arena_capacity(1);
    acc.absorb(0, &page).expect("in range");

    let mut entity_of = [0u32; ENTITIES_PER_PAGE];
    entity_of[0] = 10;
    entity_of[1] = 11;
    let mut out = Vec::new();
    extract_dirty_records_into(&page, &entity_of, acc.slot_mask(0).unwrap(), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].entity_id, 10);
}

#[test]
fn extract_emits_entity_of_verbatim() {
    // Caller invariant: unset entity_of entries are emitted as wire id 0.
    let mut page = HotPhysicsPage::zeroed_page();
    page.set_active(2, true);
    assert!(page.try_set_kinematic_pose(2, identity_pose(0.0, 1.0, 0.0)));
    let mut acc = WireDirtyAccumulator::from_arena_capacity(1);
    acc.absorb(0, &page).expect("in range");
    let entity_of = [0u32; ENTITIES_PER_PAGE]; // deliberately unset
    let mut out = Vec::new();
    extract_dirty_records_into(&page, &entity_of, acc.slot_mask(0).unwrap(), &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].entity_id, 0);
    assert_eq!(out[0].local_hint, 2);
}

#[test]
fn extract_reuses_out_buffer() {
    let mut page = HotPhysicsPage::zeroed_page();
    page.set_active(0, true);
    assert!(page.try_set_kinematic_pose(0, identity_pose(1.0, 0.0, 0.0)));
    // Match arena habit: pool is HISTORY_TICKS+N, not snapshot page cap.
    let mut acc = WireDirtyAccumulator::from_arena_capacity(128 + 16);
    acc.absorb(0, &page).expect("in range");
    let entity_of = [7u32; ENTITIES_PER_PAGE];
    let mut out = Vec::with_capacity(8);
    extract_dirty_records_into(&page, &entity_of, acc.slot_mask(0).unwrap(), &mut out);
    let cap = out.capacity();
    acc.clear_after_publish();
    extract_dirty_records_into(&page, &entity_of, acc.slot_mask(0).unwrap(), &mut out);
    assert!(out.is_empty());
    assert!(out.capacity() >= cap);
}
