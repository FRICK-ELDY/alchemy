//! Integration tests for `ids::WireToLocal` live wiring in `host-server` (s-1123).

use super::*;
use alchemy_shared_sim::{
    wire_from_entity_id, SimPatch, SLOT_ABSENT, TRASH_ENTITY_ID, USER_ROOT_BAND_START,
};

#[test]
fn s1123_sim_patch_remaps_via_wire_to_local_and_skips_reserved_unmapped_and_over_cap(
) -> Result<(), String> {
    let mut world = test_world();
    world.world.gravity = [0.0, 0.0, 0.0];

    // User root in 0x1000_0000 band is bound in wire_to_local without dense Vec OOM.
    let user_root_id = USER_ROOT_BAND_START;
    let Some(user_root_local) = world.wire_to_local().wire_to_local(user_root_id) else {
        return Err("expected user_root_0 to be bound in wire_to_local".to_string());
    };
    assert_eq!(
        world.wire_to_local().wire_of(user_root_local),
        Some(user_root_id)
    );
    assert_eq!(world.wire_to_local().len(), world.entity_count());

    // Spawn a high sparse entity ID and verify SimPatch remaps via wire_to_local without Arena blow-up.
    let sparse_id = 0x2000_0123_u32;
    let pose = [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    world
        .spawn_created_node(sparse_id, 0, pose, 0, 0.0, 0)
        .map_err(|e| e.to_string())?;
    let Some(sparse_row) = world.wire_to_local().wire_to_local(sparse_id) else {
        return Err("expected sparse_id to be bound in wire_to_local".to_string());
    };
    assert_eq!(world.wire_to_local().wire_of(sparse_row), Some(sparse_id));
    assert!(
        (sparse_row as usize) < 1024,
        "sparse high entity ID must map to dense local row, got {sparse_row}"
    );

    let patch_pos = [42.0_f32, 13.5, -7.25];
    let queued = world.apply_sim_patches(&[SimPatch::SetLocalTransform {
        slot: sparse_id,
        pos: patch_pos,
        rot: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
        teleport: false,
    }]);
    assert_eq!(queued, 1);
    let _ = world.step_dt(DEFAULT_DT as f32);
    let published = world.arena.published().pos(sparse_row);
    assert!((published[0] - patch_pos[0]).abs() < 1e-4);
    assert!((published[1] - patch_pos[1]).abs() < 1e-4);
    assert!((published[2] - patch_pos[2]).abs() < 1e-4);

    // Cap wire_to_local at current occupancy: further spawns must fail-closed.
    let current_len = world.wire_to_local().len();
    world
        .rebuild_wire_to_local_with_cap_for_test(current_len)
        .map_err(|e| format!("{e:?}"))?;
    let over_cap_id = 0x3000_0456_u32;
    let err = world.spawn_created_node(over_cap_id, 0, pose, 0, 0.0, 0);
    assert_eq!(err, Err("wire_to_local capacity exceeded"));
    assert!(world.entity_row(over_cap_id).is_none());
    assert_eq!(world.wire_to_local().wire_to_local(over_cap_id), None);

    // SimPatches for over-cap, reserved, and unmapped high IDs must skip fail-closed without resizing Arena.
    let arena_slots_before = world.arena.slot_count();
    let skipped = world.apply_sim_patches(&[
        SimPatch::SetLocalTransform {
            slot: over_cap_id,
            pos: [9.0, 9.0, 9.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            teleport: true,
        },
        SimPatch::AllocateSlot {
            slot: SLOT_ABSENT,
            parent: None,
        },
        SimPatch::FreeSlot {
            slot: TRASH_ENTITY_ID,
        },
        SimPatch::SetParent {
            slot: 0xDEAD_BEEF,
            parent: Some(sparse_id),
        },
    ]);
    assert_eq!(skipped, 0);
    assert_eq!(world.arena.slot_count(), arena_slots_before);
    assert!(world.pending_sim_patches.is_empty());
    Ok(())
}

#[test]
fn s1123_wire_dirty_30hz_uses_wire_to_local_for_dense_user_root_and_sparse_ids(
) -> Result<(), String> {
    let entries = demo_entries_for_test();
    let mut world = PhysicsWorld::from_entries_with_backend(
        &entries,
        LocoMode::Noclip,
        DEFAULT_MOVE_SPEED,
        SimBackendKind::EpochXpbd,
    )?;
    world.clear_all_wire_dirty_for_test();

    // Spawn a high sparse entity ID so it is marked dirty and emitted over 30Hz wire dirty path.
    let sparse_id = 0x2100_0077_u32;
    let pose = [3.0, 4.0, 5.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    world
        .spawn_created_node(sparse_id, 0, pose, 0, 0.0, 0)
        .map_err(|e| e.to_string())?;
    // Move user_root 0 via intent so user_root (0x1000_0000) is also dirty.
    world.apply_user_intent(0, 1.0, 0.0, 0.0, DEFAULT_DT as f32);
    let _ = world.step_dt(DEFAULT_DT as f32);

    let occupied = [Some("alice".to_string())];
    let mut out = Vec::new();
    let _mask = world.fill_wire_dirty_poses(&occupied, 1, &mut out);

    assert!(
        out.iter().any(|&(eid, _)| eid == sparse_id),
        "expected sparse high ID {sparse_id:#x} in 30Hz wire dirty output"
    );
    assert!(
        out.iter().any(|&(eid, _)| eid == USER_ROOT_BAND_START),
        "expected user_root {USER_ROOT_BAND_START:#x} in 30Hz wire dirty output"
    );

    // Despawning unbinds wire_to_local so the despawned ID is never emitted again.
    let len_before = world.wire_to_local().len();
    assert!(world.despawn_mesh_entity(sparse_id));
    assert_eq!(world.wire_to_local().len(), len_before - 1);
    assert_eq!(
        world
            .wire_to_local()
            .wire_to_local(wire_from_entity_id(sparse_id)),
        None
    );

    world.clear_all_wire_dirty_for_test();
    let _ = world.step_dt(DEFAULT_DT as f32);
    out.clear();
    let _ = world.fill_wire_dirty_poses(&occupied, 1, &mut out);
    assert!(
        !out.iter().any(|&(eid, _)| eid == sparse_id),
        "despawned entity must not appear in 30Hz wire dirty output"
    );
    Ok(())
}

#[test]
fn s1123_boot_rejects_reserved_ids_and_trash_restore_respects_wire_cap() -> Result<(), String> {
    // Boot must reject reserved IDs fail-closed.
    let mut bad_entries = demo_entries_for_test();
    bad_entries.push(SceneEntry {
        entity_id: TRASH_ENTITY_ID,
        blake3: String::new(),
        x: 0.0,
        y: 1.0,
        z: 0.0,
        half_extent: 0.25,
        flags: 0,
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
        parent_entity_id: 0,
    });
    assert!(
        PhysicsWorld::from_entries_with_backend(
            &bad_entries,
            LocoMode::Noclip,
            DEFAULT_MOVE_SPEED,
            SimBackendKind::EpochXpbd,
        )
        .is_err(),
        "reserved TRASH_ENTITY_ID in Manifest must fail-closed at boot"
    );

    // Trash despawn unbinds wire_to_local; restore fails-closed when cap is full without losing backup.
    let mut world = test_world();
    let eid = 0x2200_0055_u32;
    let pose = [0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    world
        .spawn_created_node(eid, 0, pose, 0, 0.0, 0)
        .map_err(|e| e.to_string())?;
    assert!(world.despawn_entity_to_trash(eid));
    assert_eq!(world.wire_to_local().wire_to_local(eid), None);

    let full_cap = world.wire_to_local().len();
    world
        .rebuild_wire_to_local_with_cap_for_test(full_cap)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        world.restore_trashed_entity(eid, 0),
        Err("wire_to_local capacity exceeded")
    );

    // Raising the cap allows restoring the preserved backup cleanly.
    world
        .rebuild_wire_to_local_with_cap_for_test(full_cap + 1)
        .map_err(|e| format!("{e:?}"))?;
    world
        .restore_trashed_entity(eid, 0)
        .map_err(|e| e.to_string())?;
    assert!(world.wire_to_local().wire_to_local(eid).is_some());
    assert_eq!(world.wire_to_local().len(), world.entity_count());
    Ok(())
}
