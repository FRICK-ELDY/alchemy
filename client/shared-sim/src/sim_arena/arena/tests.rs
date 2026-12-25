use super::super::STATE_TELEPORT_THIS_TICK;
use super::state::PARENT_ABSENT;
use super::*;
use crate::scene_store::SimPatch;

#[test]
fn new_arena_has_distinct_face_roles() {
    let arena = SimArena::with_slots(4);
    assert_ne!(
        arena.face_index(FaceRole::Prev),
        arena.face_index(FaceRole::Published)
    );
    assert_ne!(
        arena.face_index(FaceRole::Published),
        arena.face_index(FaceRole::Work)
    );
    assert_ne!(
        arena.face_index(FaceRole::Prev),
        arena.face_index(FaceRole::Work)
    );
    assert_eq!(arena.epoch(), 0);
    assert_eq!(arena.slot_count(), 4);
}

#[test]
fn rotate_advances_roles_and_epoch() {
    let mut arena = SimArena::with_slots(2);
    let i_prev = arena.face_index(FaceRole::Prev);
    let i_pub = arena.face_index(FaceRole::Published);
    let i_work = arena.face_index(FaceRole::Work);

    arena.rotate_faces();

    assert_eq!(arena.face_index(FaceRole::Prev), i_pub);
    assert_eq!(arena.face_index(FaceRole::Published), i_work);
    assert_eq!(arena.face_index(FaceRole::Work), i_prev);
    assert_eq!(arena.epoch(), 1);
}

#[test]
fn work_write_becomes_published_after_rotate() {
    let mut arena = SimArena::with_slots(2);
    arena.write_pos(0, 1.0, 2.0, 3.0);
    arena.write_teleport(0, true);

    assert_eq!(arena.published().pos(0), [0.0, 0.0, 0.0]);
    assert!(!arena.published().is_teleport(0));

    arena.rotate_faces();

    assert_eq!(arena.published().pos(0), [1.0, 2.0, 3.0]);
    assert!(arena.published().is_teleport(0));
    assert_eq!(arena.prev().pos(0), [0.0, 0.0, 0.0]);
    assert_eq!(arena.prev_dirty_slots(), &[0]);
}

#[test]
fn double_rotate_slides_published_to_prev() {
    let mut arena = SimArena::with_slots(1);
    arena.write_pos(0, 10.0, 0.0, 0.0);
    arena.rotate_faces();
    arena.carry_over();
    arena.write_pos(0, 20.0, 0.0, 0.0);
    arena.rotate_faces();

    assert_eq!(arena.prev().pos(0), [10.0, 0.0, 0.0]);
    assert_eq!(arena.published().pos(0), [20.0, 0.0, 0.0]);
}

#[test]
fn teleport_bit_matches_roadmap_constant() {
    assert_eq!(STATE_TELEPORT_THIS_TICK, 1 << 11);
}

#[test]
fn resize_keeps_all_columns_aligned() {
    let mut arena = SimArena::with_slots(2);
    arena.resize(8);
    assert_eq!(arena.slot_count(), 8);
    assert!(arena.prev().columns_aligned());
    assert!(arena.published().columns_aligned());
    assert!(arena.work().columns_aligned());
    assert!(arena.durable_columns_aligned());
    arena.resize(3);
    assert_eq!(arena.slot_count(), 3);
    assert!(arena.work().columns_aligned());
    assert!(arena.durable_columns_aligned());
}

#[test]
fn regression_substrate_recycled_work_keeps_stale_pose_if_carry_over_skipped() {
    // Negative substrate (not the happy path): skipping Carry-Over lets the
    // recycled Work face keep a pose from two publishes ago. Production ticks
    // must call carry_over before writers; see ancestor-regression tests.
    let mut arena = SimArena::with_slots(1);
    arena.write_pos(0, 1.0, 0.0, 0.0);
    arena.rotate_faces();
    arena.write_pos(0, 2.0, 0.0, 0.0);
    arena.rotate_faces();
    arena.rotate_faces();

    assert_eq!(arena.prev().pos(0), [2.0, 0.0, 0.0]);
    assert_eq!(
        arena.work().pos(0),
        [1.0, 0.0, 0.0],
        "without Carry-Over, recycled Work keeps stale pose (why Step 0 exists)"
    );
}

#[test]
fn teleport_survives_into_published_then_clears_on_published_leave() {
    let mut arena = SimArena::with_slots(1);
    arena.write_teleport(0, true);
    arena.rotate_faces();
    assert!(
        arena.published().is_teleport(0),
        "TELEPORT must survive Work→Published for one Ring3 epoch"
    );

    // Next rotate ends that Published epoch — bit must not linger on Prev.
    arena.rotate_faces();
    assert!(
        !arena.prev().is_teleport(0),
        "Published→Prev must clear TELEPORT (lifetime end)"
    );
}

#[test]
fn carry_over_prevents_ancestor_regression_after_three_idle_ticks() {
    // Move → stop → 3 idle ticks: Published must not snap back to an older pose.
    let mut arena = SimArena::with_slots(2);
    let slot = 0u32;
    let idle = 1u32; // never written — proves we do not full-copy the face

    arena.carry_over();
    arena.write_pos(slot, 10.0, 0.0, 0.0);
    arena.write_rot(slot, 0.0, 0.0, 0.0, 1.0);
    arena.rotate_faces();

    arena.carry_over();
    arena.write_pos(slot, 20.0, 1.0, 0.0);
    arena.write_rot(slot, 0.0, 1.0, 0.0, 0.0);
    arena.rotate_faces();

    assert_eq!(arena.published().pos(slot), [20.0, 1.0, 0.0]);
    assert_eq!(arena.published().rot(slot), [0.0, 1.0, 0.0, 0.0]);

    for tick in 0..3 {
        let before_idle = arena.work().pos(idle);
        arena.carry_over();
        assert_eq!(
            arena.work().pos(idle),
            before_idle,
            "idle slot must not be touched by Carry-Over (tick {tick})"
        );
        // Stationary: no write_pos / mark_dirty.
        arena.rotate_faces();
        assert_eq!(
            arena.published().pos(slot),
            [20.0, 1.0, 0.0],
            "ancestor regression on idle tick {tick}"
        );
        assert_eq!(
            arena.published().rot(slot),
            [0.0, 1.0, 0.0, 0.0],
            "rot ancestor regression on idle tick {tick}"
        );
    }
}

#[test]
fn carry_over_clears_teleport_on_work_keeps_published() {
    let mut arena = SimArena::with_slots(1);
    arena.carry_over();
    arena.write_pos(0, 5.0, 0.0, 0.0);
    arena.write_teleport(0, true);
    arena.rotate_faces();

    assert!(arena.published().is_teleport(0));

    arena.carry_over();

    assert!(
        arena.published().is_teleport(0),
        "Published keeps TELEPORT for Ring3 until the next rotate"
    );
    assert!(
        !arena.work().is_teleport(0),
        "Carry-Over must clear TELEPORT on Work after the row copy"
    );
    assert_eq!(arena.work().pos(0), [5.0, 0.0, 0.0]);
}

#[test]
fn teleport_does_not_resurrect_on_published_after_three_idle_ticks() {
    // Review finding: dirty window is only 2 frames; without Published-leave
    // clear, the TP-bearing face recycles to Work outside that window and
    // republishes TELEPORT on idle rotate #3.
    let mut arena = SimArena::with_slots(1);
    arena.carry_over();
    arena.write_pos(0, 1.0, 0.0, 0.0);
    arena.write_teleport(0, true);
    arena.rotate_faces();
    assert!(arena.published().is_teleport(0));

    for tick in 0..3 {
        arena.carry_over();
        assert!(
            !arena.work().is_teleport(0),
            "Work TELEPORT must stay clear on idle tick {tick} (no writer)"
        );
        arena.rotate_faces();
        assert!(
            !arena.published().is_teleport(0),
            "TELEPORT must not resurrect on Published after idle tick {tick}"
        );
    }
}

#[test]
fn work_mut_without_mark_dirty_is_not_carried() {
    let mut arena = SimArena::with_slots(1);
    arena.work_mut().set_pos(0, 9.0, 0.0, 0.0);
    // Deliberately skip mark_dirty — not the supported write path.
    arena.rotate_faces();
    assert!(
        arena.prev_dirty_slots().is_empty(),
        "raw work_mut without mark_dirty must not enter the dirty ring"
    );
    arena.carry_over();
    arena.rotate_faces();
    // Pose was published once via rotate, but is not in the carry window;
    // this documents the footgun rather than the happy path.
    assert!(arena.prev_dirty_slots().is_empty());
    assert!(arena.prev2_dirty_slots().is_empty());
}

#[test]
fn resize_shrink_drops_out_of_range_dirty_slots() {
    let mut arena = SimArena::with_slots(4);
    arena.write_pos(1, 1.0, 0.0, 0.0);
    arena.write_pos(3, 3.0, 0.0, 0.0);
    arena.resize(2);
    assert_eq!(arena.this_tick_dirty(), &[1]);
    arena.rotate_faces();
    assert_eq!(arena.prev_dirty_slots(), &[1]);
    assert!(arena.prev_dirty_slots().iter().all(|&s| (s as usize) < 2));
}

#[test]
fn column_dirty_epoch_tracks_transform_and_state_bits() {
    let mut arena = SimArena::with_slots(1);
    assert_eq!(arena.transform_dirty_epoch(), 0);
    assert_eq!(arena.state_bits_dirty_epoch(), 0);

    arena.write_pos(0, 1.0, 0.0, 0.0);
    assert_eq!(arena.transform_dirty_epoch(), arena.work_epoch());
    let transform_at = arena.transform_dirty_epoch();

    arena.write_teleport(0, true);
    assert_eq!(arena.state_bits_dirty_epoch(), arena.work_epoch());
    assert_eq!(
        arena.transform_dirty_epoch(),
        transform_at,
        "state_bits write must not bump transform_dirty_epoch"
    );
}

#[test]
fn mark_dirty_is_idempotent_within_tick() {
    let mut arena = SimArena::with_slots(1);
    arena.mark_dirty(0);
    arena.mark_dirty(0);
    assert_eq!(arena.this_tick_dirty(), &[0]);
    arena.rotate_faces();
    assert_eq!(arena.prev_dirty_slots(), &[0]);
    assert!(arena.this_tick_dirty().is_empty());
}

#[test]
fn consecutive_patches_same_slot_last_write_wins() {
    // Lost Update barrier: pos/rot/scale last-write-wins; teleport sticky OR.
    let mut arena = SimArena::with_slots(2);
    let slot = 0u32;
    let patches = [
        SimPatch::AllocateSlot { slot, parent: None },
        SimPatch::SetLocalTransform {
            slot,
            pos: [1.0, 0.0, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            teleport: true,
        },
        SimPatch::SetLocalTransform {
            slot,
            pos: [2.0, 3.0, 4.0],
            rot: [0.0, 1.0, 0.0, 0.0],
            scale: [2.0, 2.0, 2.0],
            teleport: false, // must NOT clear TELEPORT from earlier patches
        },
        SimPatch::SetLocalTransform {
            slot,
            pos: [9.0, 8.0, 7.0],
            rot: [0.0, 0.0, 1.0, 0.0],
            scale: [3.0, 3.0, 3.0],
            teleport: true,
        },
    ];

    arena.step0_carry_and_apply_patches(&patches);

    assert_eq!(arena.work().pos(slot), [9.0, 8.0, 7.0]);
    assert_eq!(arena.work().rot(slot), [0.0, 0.0, 1.0, 0.0]);
    assert_eq!(arena.scale(slot), [3.0, 3.0, 3.0]);
    assert!(
        arena.work().is_teleport(slot),
        "teleport sticky OR: false mid-queue must not clear"
    );
    assert_eq!(arena.parent(slot), None);
}

#[test]
fn set_local_transform_teleport_false_is_sticky_or_after_allocate() {
    let mut arena = SimArena::with_slots(1);
    arena.step0_carry_and_apply_patches(&[
        SimPatch::AllocateSlot {
            slot: 0,
            parent: None,
        },
        SimPatch::SetLocalTransform {
            slot: 0,
            pos: [1.0, 2.0, 3.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            teleport: false,
        },
    ]);
    assert_eq!(arena.work().pos(0), [1.0, 2.0, 3.0]);
    assert!(
        arena.work().is_teleport(0),
        "Allocate TELEPORT must survive later SetLocalTransform {{ teleport: false }}"
    );
}

#[test]
fn parent_some_absent_sentinel_coerces_to_root() {
    let mut arena = SimArena::with_slots(2);
    arena.step0_carry_and_apply_patches(&[
        SimPatch::AllocateSlot {
            slot: 0,
            parent: None,
        },
        SimPatch::AllocateSlot {
            slot: 1,
            parent: Some(PARENT_ABSENT),
        },
        SimPatch::SetParent {
            slot: 0,
            parent: Some(PARENT_ABSENT),
        },
    ]);
    assert_eq!(arena.parent(1), None);
    assert_eq!(arena.parent(0), None);
}

#[test]
fn reallocate_resets_stale_durable_defaults() {
    let mut arena = SimArena::with_slots(1);
    arena.step0_carry_and_apply_patches(&[
        SimPatch::AllocateSlot {
            slot: 0,
            parent: None,
        },
        SimPatch::SetAttachedBits {
            slot: 0,
            add: 0b1111,
            remove: 0,
        },
        SimPatch::SetLocalTransform {
            slot: 0,
            pos: [9.0, 9.0, 9.0],
            rot: [0.0, 1.0, 0.0, 0.0],
            scale: [4.0, 4.0, 4.0],
            teleport: false,
        },
        SimPatch::SetProceduralBounds {
            slot: 0,
            half_extents: [1.0, 1.0, 1.0],
            offset: [0.25, -0.5, 0.75],
            corner_radius: 0.2,
        },
    ]);
    // Advance Work generation so reset's masks bump cannot hide behind the
    // same-tick SetAttachedBits epoch (regression if reset skips bump).
    arena.rotate_faces();
    arena.carry_over();
    let masks_before = arena.masks_dirty_epoch();
    let work_before = arena.work_epoch();
    // Re-Allocate without Free (x00e1 Free auto-enqueue not yet wired).
    arena.apply_patches(&[SimPatch::AllocateSlot {
        slot: 0,
        parent: None,
    }]);
    assert_eq!(arena.attached_bits(0), 0);
    assert_eq!(arena.scale(0), [1.0, 1.0, 1.0]);
    assert_eq!(arena.procedural_bounds(0), ([0.0, 0.0, 0.0], 0.0));
    assert_eq!(arena.procedural_bounds_offset(0), [0.0, 0.0, 0.0]);
    assert_eq!(arena.work().pos(0), [0.0, 0.0, 0.0]);
    assert!(arena.work().is_teleport(0));
    assert_eq!(arena.work_epoch(), work_before);
    assert!(
        arena.masks_dirty_epoch() > masks_before,
        "re-Allocate mask clear must advance masks_dirty_epoch after rotate"
    );
    assert_eq!(arena.masks_dirty_epoch(), arena.work_epoch());
}

#[test]
fn mask_patches_bump_masks_epoch_not_state_bits_epoch() {
    let mut arena = SimArena::with_slots(1);
    arena.write_teleport(0, true);
    let state_at = arena.state_bits_dirty_epoch();
    arena.apply_patches(&[SimPatch::SetAttachedBits {
        slot: 0,
        add: 1,
        remove: 0,
    }]);
    assert_eq!(arena.masks_dirty_epoch(), arena.work_epoch());
    assert_eq!(
        arena.state_bits_dirty_epoch(),
        state_at,
        "attached/enabled must not bump face state_bits_dirty_epoch"
    );
}

#[test]
fn free_slot_bumps_masks_dirty_epoch() {
    let mut arena = SimArena::with_slots(1);
    arena.step0_carry_and_apply_patches(&[
        SimPatch::AllocateSlot {
            slot: 0,
            parent: None,
        },
        SimPatch::SetAttachedBits {
            slot: 0,
            add: 0b1,
            remove: 0,
        },
    ]);
    // Same-tick SetAttachedBits already at work_epoch — rotate so Free's
    // reset bump is observable as a strict advance.
    arena.rotate_faces();
    arena.carry_over();
    let masks_before = arena.masks_dirty_epoch();
    arena.apply_patches(&[SimPatch::FreeSlot { slot: 0 }]);
    assert_eq!(arena.attached_bits(0), 0);
    assert!(
        arena.masks_dirty_epoch() > masks_before,
        "Free mask clear must advance masks_dirty_epoch after rotate"
    );
    assert_eq!(arena.masks_dirty_epoch(), arena.work_epoch());
}

#[test]
fn set_without_prior_allocate_is_noop_no_grow() {
    // Allocate-first contract: high-id Set* alone does not grow capacity.
    let mut arena = SimArena::with_slots(1);
    arena.apply_patches(&[SimPatch::SetLocalTransform {
        slot: 9,
        pos: [1.0, 0.0, 0.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        teleport: true,
    }]);
    assert_eq!(arena.slot_count(), 1);
}

#[test]
fn patch_drain_allocate_grows_and_set_parent_sets_teleport() {
    let mut arena = SimArena::with_slots(1);
    assert_eq!(arena.slot_count(), 1);

    arena.step0_carry_and_apply_patches(&[
        SimPatch::AllocateSlot {
            slot: 0,
            parent: None,
        },
        SimPatch::AllocateSlot {
            slot: 5,
            parent: Some(0),
        },
        SimPatch::SetParent {
            slot: 5,
            parent: None,
        },
    ]);

    assert!(arena.slot_count() >= 6);
    assert_eq!(arena.parent(5), None);
    assert!(arena.work().is_teleport(5));
}

#[test]
fn enabled_rising_edge_detected_once() {
    // x00f0 F0-3: just_enabled = (curr ^ prev) & curr
    let mut arena = SimArena::with_slots(1);
    let mut rising = Vec::new();
    arena.apply_patches(&[SimPatch::AllocateSlot {
        slot: 0,
        parent: None,
    }]);
    arena.take_enabled_rising_edges_into(&mut rising);
    assert!(rising.is_empty());
    arena.apply_patches(&[SimPatch::SetEnabledBits {
        slot: 0,
        add: 0b1,
        remove: 0,
    }]);
    arena.take_enabled_rising_edges_into(&mut rising);
    assert_eq!(rising, vec![0]);
    arena.take_enabled_rising_edges_into(&mut rising);
    assert!(rising.is_empty(), "second observe must not re-fire");
    arena.apply_patches(&[SimPatch::SetEnabledBits {
        slot: 0,
        add: 0,
        remove: 0b1,
    }]);
    arena.take_enabled_rising_edges_into(&mut rising);
    arena.apply_patches(&[SimPatch::SetEnabledBits {
        slot: 0,
        add: 0b1,
        remove: 0,
    }]);
    arena.take_enabled_rising_edges_into(&mut rising);
    assert_eq!(rising, vec![0]);
}

#[test]
fn patch_bits_and_box_and_free_slot() {
    let mut arena = SimArena::with_slots(1);
    arena.step0_carry_and_apply_patches(&[
        SimPatch::AllocateSlot {
            slot: 0,
            parent: None,
        },
        SimPatch::SetAttachedBits {
            slot: 0,
            add: 0b1010,
            remove: 0,
        },
        SimPatch::SetEnabledBits {
            slot: 0,
            add: 0b0100,
            remove: 0,
        },
        SimPatch::SetAttachedBits {
            slot: 0,
            add: 0b0001,
            remove: 0b1000,
        },
        SimPatch::SetProceduralBounds {
            slot: 0,
            half_extents: [0.5, 0.25, 0.125],
            offset: [0.1, 0.2, -0.3],
            corner_radius: 0.05,
        },
    ]);
    assert_eq!(arena.attached_bits(0), 0b0011);
    assert_eq!(arena.enabled_bits(0), 0b0100);
    assert_eq!(arena.procedural_bounds(0), ([0.5, 0.25, 0.125], 0.05));
    assert_eq!(arena.procedural_bounds_offset(0), [0.1, 0.2, -0.3]);

    arena.apply_patches(&[SimPatch::FreeSlot { slot: 0 }]);
    assert_eq!(arena.parent(0), None);
    assert_eq!(arena.attached_bits(0), 0);
    assert_eq!(arena.enabled_bits(0), 0);
    assert_eq!(arena.procedural_bounds_offset(0), [0.0, 0.0, 0.0]);
    assert_eq!(arena.work().pos(0), [0.0, 0.0, 0.0]);
    assert!(!arena.work().is_teleport(0));
}

#[test]
fn scene_store_drain_into_arena_preserves_carry_over_contract() {
    use crate::scene_store::{CrdtOp, OpTimestamp, SceneStore};

    let mut store = SceneStore::new();
    let mut arena = SimArena::with_slots(4);

    // Establish a Published pose via normal tick writers.
    arena.carry_over();
    arena.write_pos(1, 10.0, 0.0, 0.0);
    arena.rotate_faces();

    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 1),
            node: 1,
            parent: None,
        }),
        crate::scene_store::ApplyOutcome::Applied
    );
    store.enqueue_patch(SimPatch::SetLocalTransform {
        slot: 1,
        pos: [42.0, 1.0, 2.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        teleport: true,
    });

    let patches = store.drain_patches();
    arena.step0_carry_and_apply_patches(&patches);

    // Carry-Over brought Published [10,0,0] then patches overwrote to final.
    assert_eq!(arena.work().pos(1), [42.0, 1.0, 2.0]);
    assert!(arena.work().is_teleport(1));
    assert!(store.pending_patches().is_empty());
}

#[test]
fn s26_scene_store_drain_patches_parent_non_uniform_scale_and_rot_updates_child() {
    use crate::{CrdtOp, OpTimestamp, SceneStore};

    let mut store = SceneStore::new();
    let mut arena = SimArena::with_slots(4);
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(1, 1),
            node: 1,
            parent: None,
        }),
        crate::scene_store::ApplyOutcome::Applied
    );
    assert_eq!(
        store.apply(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(2, 1),
            node: 2,
            parent: Some(1),
        }),
        crate::scene_store::ApplyOutcome::Applied
    );
    let q_y90 = glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    store.enqueue_patch(SimPatch::SetLocalTransform {
        slot: 1,
        pos: [10.0, 0.0, 0.0],
        rot: q_y90.to_array(),
        scale: [2.0, 0.5, 3.0],
        teleport: true,
    });
    store.enqueue_patch(SimPatch::SetLocalTransform {
        slot: 2,
        pos: [1.0, 2.0, 0.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        teleport: true,
    });

    let patches = store.drain_patches();
    arena.step0_carry_and_apply_patches(&patches);

    assert_eq!(arena.parent(2), Some(1));
    assert_eq!(arena.work().pos(1), [10.0, 0.0, 0.0]);
    assert_eq!(arena.scale(1), [2.0, 0.5, 3.0]);
    assert_eq!(arena.work().pos(2), [1.0, 2.0, 0.0]);
    assert!(store.pending_patches().is_empty());

    // Resolve hierarchy using the Arena's parent + local TRS (non-uniform scale + Y+90 rot).
    let p_pos = glam::Vec3::from(arena.work().pos(1));
    let p_rot = glam::Quat::from_array(arena.work().rot(1));
    let p_scale = glam::Vec3::from(arena.scale(1));
    let c_local = glam::Vec3::from(arena.work().pos(2));
    let child_world = p_pos + p_rot * (p_scale * c_local);
    assert!((child_world.x - 10.0).abs() < 1e-4, "x={}", child_world.x);
    assert!((child_world.y - 1.0).abs() < 1e-4, "y={}", child_world.y);
    assert!((child_world.z - (-2.0)).abs() < 1e-4, "z={}", child_world.z);
}

#[test]
fn carry_over_preserves_durable_holder_grabbed_bit_transitions() {
    let mut arena = SimArena::with_slots(2);

    // Tick 1: slot 0 moves while unheld.
    arena.carry_over();
    arena.write_pos(0, 1.0, 0.0, 0.0);
    arena.rotate_faces();
    assert!(!arena.published().is_grabbed(0));

    // Pre-tick 2: grab slot 0 (moving -> grabbed). Carry-Over must NOT clear STATE_IS_GRABBED.
    arena.set_holder(0, 1);
    arena.carry_over();
    arena.write_pos(0, 2.0, 0.0, 0.0);
    arena.rotate_faces();
    assert_eq!(arena.holder_at(0), 1);
    assert!(arena.published().is_grabbed(0));

    // Pre-tick 3: release slot 0 (grabbed -> released). Carry-Over must NOT restore STATE_IS_GRABBED.
    arena.clear_holder(0);
    arena.carry_over();
    arena.rotate_faces();
    assert_eq!(arena.holder_at(0), crate::sim_arena::NO_HOLDER);
    assert!(!arena.published().is_grabbed(0));

    // set_holder on a newly spawned out-of-range slot auto-resizes instead of silently dropping.
    arena.set_holder(5, 2);
    assert!(arena.slot_count() > 5);
    assert_eq!(arena.holder_at(5), 2);
    assert!(arena.work().is_grabbed(5));
}
