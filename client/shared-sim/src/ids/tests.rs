use super::*;

#[test]
fn wire_to_local_o1_bind_get_unbind() {
    let mut map = WireToLocal::new();
    assert_eq!(map.wire_to_local(7), None);
    map.bind(7, 3).expect("bind");
    assert_eq!(map.wire_to_local(7), Some(3));
    assert_eq!(map.wire_of(3), Some(7));
    assert_eq!(map.unbind(7), Some(3));
    assert_eq!(map.wire_to_local(7), None);
    assert_eq!(map.wire_of(3), None);
}

#[test]
fn bind_rejects_absent_trash_and_conflicts() {
    let mut map = WireToLocal::new();
    assert_eq!(map.bind(SLOT_ABSENT, 1), Err(IdMapError::AbsentSentinel));
    assert_eq!(map.bind(1, SLOT_ABSENT), Err(IdMapError::AbsentSentinel));
    assert_eq!(map.bind(TRASH_ENTITY_ID, 1), Err(IdMapError::ReservedId));
    assert_eq!(map.bind(1, TRASH_ENTITY_ID), Err(IdMapError::ReservedId));
    assert_eq!(
        map.bind_identity(TRASH_ENTITY_ID),
        Err(IdMapError::ReservedId)
    );
    map.bind(1, 10).unwrap();
    assert_eq!(map.bind(1, 11), Err(IdMapError::WireTaken));
    assert_eq!(map.bind(2, 10), Err(IdMapError::LocalTaken));
    assert!(map.bind(1, 10).is_ok());
}

#[test]
fn bind_rejects_inconsistent_forward_or_reverse() {
    let mut map = WireToLocal::new();
    map.bind(1, 10).unwrap();
    // Corrupt reverse only: clear reverse, leave forward.
    map.by_local[10] = SLOT_ABSENT;
    assert_eq!(map.bind(1, 10), Err(IdMapError::Inconsistent));

    let mut map = WireToLocal::new();
    map.bind(1, 10).unwrap();
    // Corrupt forward only: clear forward, leave reverse.
    map.by_wire[1] = SLOT_ABSENT;
    assert_eq!(map.bind(1, 10), Err(IdMapError::Inconsistent));
}

#[test]
fn identity_coexistence_with_entity_id() {
    let mut map = WireToLocal::new();
    map.bind_identity(42).unwrap();
    assert_eq!(map.wire_to_local(wire_from_entity_id(42)), Some(42));
    assert_eq!(entity_id_from_wire(42), Some(42));
    assert_eq!(entity_id_from_wire(TRASH_ENTITY_ID), None);
    assert_eq!(local_from_entity_id(42), 42);
}

#[test]
fn stable_embed_roundtrip_and_trash_not_embed() {
    assert_eq!(stable_from_entity_id(99), 99);
    assert_eq!(entity_id_from_stable_embed(99), Some(99));
    assert_eq!(entity_id_from_stable_embed(ROOT_UUID), Some(0));
    assert_eq!(entity_id_from_stable_embed(TRASH_UUID), None);
    assert_eq!(
        entity_id_from_stable_embed(stable_from_entity_id(SLOT_ABSENT)),
        None
    );
    assert_eq!(TRASH_ENTITY_ID, (TRASH_UUID & 0xFFFF_FFFF) as u32);
    assert_ne!(stable_from_entity_id(TRASH_ENTITY_ID), TRASH_UUID);
}

#[test]
fn bind_with_stable_and_lookup() {
    let mut map = WireToLocal::new();
    let stable = stable_from_entity_id(5);
    map.bind_with_stable(5, 5, stable).unwrap();
    assert_eq!(map.wire_of_stable(stable), Some(5));
    assert_eq!(map.stable_of_wire(5), Some(stable));
    assert_eq!(map.wire_to_local(5), Some(5));
    map.unbind(5);
    assert_eq!(map.wire_of_stable(stable), None);
    assert_eq!(map.stable_of_wire(5), None);
}

#[test]
fn stable_taken_and_stable_conflict_are_distinct() {
    let mut map = WireToLocal::new();
    let s1 = stable_from_entity_id(1);
    let s2 = stable_from_entity_id(2);
    map.bind_with_stable(1, 1, s1).unwrap();
    // same stable → different wire
    assert_eq!(map.bind_with_stable(2, 2, s1), Err(IdMapError::StableTaken));
    // same wire → different stable
    assert_eq!(
        map.bind_with_stable(1, 1, s2),
        Err(IdMapError::StableConflict)
    );
    assert_eq!(
        map.bind_with_stable(3, 3, TRASH_UUID),
        Err(IdMapError::ReservedId)
    );
    assert_eq!(
        map.bind_with_stable(3, 3, ROOT_UUID),
        Err(IdMapError::ReservedId)
    );
}

#[test]
fn migration_path_1b_entity_still_resolves_via_identity_map() {
    // Documents coexistence: existing edit/Manifest entity_id path keeps
    // working while WireToLocal is populated with identity bindings.
    let entity_ids: &[u32] = &[1, 2, 10, 100];
    let mut map = WireToLocal::new();
    for &id in entity_ids {
        map.bind_identity(id).unwrap();
        map.bind_with_stable(
            wire_from_entity_id(id),
            local_from_entity_id(id),
            stable_from_entity_id(id),
        )
        .unwrap();
    }
    for &id in entity_ids {
        let wire = wire_from_entity_id(id);
        let local = map.wire_to_local(wire).expect("mapped");
        assert_eq!(local, local_from_entity_id(id));
        assert_eq!(map.stable_of_wire(wire), Some(stable_from_entity_id(id)));
    }
    // PROTOCOL_PIN / edit contract: entity_id remains the live key — map is
    // additive, not a wire schema break.
    assert_eq!(entity_id_from_wire(10), Some(10));
}

#[test]
fn peer_component_ids_never_collide_across_distinct_actors_s19() {
    let mut seen = std::collections::HashSet::new();
    for seq in 1..=100u32 {
        let a = make_peer_component_id(0x0000_0001_0000_000A, seq);
        let b = make_peer_component_id(0x0000_0002_0000_000B, seq);
        assert_ne!(a, 0);
        assert_ne!(b, 0);
        assert!(seen.insert(a), "collision for peer A seq={seq}");
        assert!(seen.insert(b), "collision for peer B seq={seq}");
    }
    assert_eq!(seen.len(), 200);
    // Zero sequence is clamped to 1 so ComponentId is always non-zero.
    assert_ne!(make_peer_component_id(0, 0), 0);
}

#[test]
fn stable_uuid_bytes_roundtrip_s19() {
    let id = stable_from_entity_id(42);
    let bytes = stable_uuid_to_bytes(id);
    assert_eq!(stable_uuid_from_bytes(bytes), id);
    assert_eq!(
        entity_id_from_stable_embed(stable_uuid_from_bytes(bytes)),
        Some(42)
    );
}

#[test]
fn s26_wire_to_local_user_root_band_avoids_dense_oom() {
    let mut map = WireToLocal::new();
    let user_root_0 = USER_ROOT_BAND_START;
    let user_root_15 = USER_ROOT_BAND_START + 15;
    let high_sparse = 0x2000_0042;

    map.bind_identity(user_root_0).expect("bind user_root_0");
    map.bind(user_root_15, 7).expect("bind user_root_15");
    map.bind_identity(high_sparse).expect("bind high_sparse");

    // Dense table must stay tiny (0 bytes for high/user_root IDs — never ~1 GiB).
    assert_eq!(map.len_wire_capacity(), 0);
    assert_eq!(map.get(user_root_0), Some(user_root_0));
    assert_eq!(map.wire_of(user_root_0), Some(user_root_0));
    assert_eq!(map.get(user_root_15), Some(7));
    assert_eq!(map.wire_of(7), Some(user_root_15));
    assert_eq!(map.get(high_sparse), Some(high_sparse));
    assert_eq!(map.wire_of(high_sparse), Some(high_sparse));

    assert_eq!(map.unbind(user_root_0), Some(user_root_0));
    assert_eq!(map.get(user_root_0), None);
    assert_eq!(map.wire_of(user_root_0), None);
    assert_eq!(map.unbind(user_root_15), Some(7));
    assert_eq!(map.get(user_root_15), None);
    assert_eq!(map.wire_of(7), None);
    assert_eq!(map.unbind(high_sparse), Some(high_sparse));
    assert_eq!(map.get(high_sparse), None);
    assert_eq!(map.wire_of(high_sparse), None);

    // Boundary checks: dense ceiling (65535 vs 65536) and user_root band end.
    let dense_last = WIRE_TO_LOCAL_DENSE_LIMIT - 1;
    let sparse_first = WIRE_TO_LOCAL_DENSE_LIMIT;
    let past_user_root = USER_ROOT_BAND_START + USER_ROOT_BAND_LEN as u32;
    map.bind_identity(sparse_first).expect("bind sparse_first");
    map.bind_identity(past_user_root)
        .expect("bind past_user_root");
    assert_eq!(map.len_wire_capacity(), 0);
    map.bind_identity(dense_last).expect("bind dense_last");
    assert_eq!(map.len_wire_capacity(), WIRE_TO_LOCAL_DENSE_LIMIT as usize);
    assert_eq!(map.get(sparse_first), Some(sparse_first));
    assert_eq!(map.get(past_user_root), Some(past_user_root));
    assert_eq!(map.get(dense_last), Some(dense_last));
}

#[test]
fn s28_peer_entity_ids_never_collide_and_stay_disjoint_from_reserved_bands() {
    let mut seen = std::collections::HashSet::new();
    for seq in 1..=200u32 {
        let a = make_peer_entity_id(0x0000_0001_0000_000A, seq);
        let b = make_peer_entity_id(0x0000_0002_0000_000B, seq);
        for id in [a, b] {
            assert_ne!(id, 0);
            assert_ne!(id, TRASH_ENTITY_ID);
            assert_ne!(id, SLOT_ABSENT);
            assert!(id >= PEER_ENTITY_BAND_START);
            assert!(id < USER_ROOT_BAND_START);
            assert!(seen.insert(id), "collision for peer entity id {id:#x}");
        }
    }
    assert_eq!(seen.len(), 400);
    // Uniform 1..=4095 cycle: no consecutive wrap collisions at 0/1 or 4095/4096.
    assert_eq!(make_peer_entity_id(7, 0) & 0x0FFF, 1);
    assert_eq!(make_peer_entity_id(7, 1) & 0x0FFF, 2);
    assert_eq!(make_peer_entity_id(7, 4094) & 0x0FFF, 4095);
    assert_eq!(make_peer_entity_id(7, 4095) & 0x0FFF, 1);
    assert_ne!(make_peer_entity_id(7, 4095), make_peer_entity_id(7, 4096));
}

#[test]
fn s1123_max_entries_caps_mixed_tiers_and_blocks_sparse_oom() -> Result<(), IdMapError> {
    let mut map = WireToLocal::with_max_entries(4);
    assert!(map.is_empty());
    assert_eq!(map.len(), 0);
    assert_eq!(map.max_entries(), 4);

    // Mix low dense ID, user_root band ID (0x1000_0000), and high sparse IDs.
    let dense_id = 12;
    let user_root_id = USER_ROOT_BAND_START + 3;
    let sparse_a = 0x2000_0001;
    let sparse_b = 0x3000_0002;
    let overflow_sparse = 0x4000_0003;
    let overflow_user_root = USER_ROOT_BAND_START + 4;
    let overflow_dense = 13;

    map.bind(dense_id, 0)?;
    map.bind(user_root_id, 1)?;
    map.bind(sparse_a, 2)?;
    map.bind(sparse_b, 3)?;
    assert_eq!(map.len(), 4);
    assert!(!map.is_empty());

    // Idempotent re-bind of an existing consistent pair stays allowed at cap.
    map.bind(user_root_id, 1)?;
    assert_eq!(map.len(), 4);

    // New inserts across all three tiers fail-closed without mutating existing mappings or sparse maps.
    assert_eq!(
        map.bind(overflow_sparse, 4),
        Err(IdMapError::CapacityExceeded)
    );
    assert_eq!(
        map.bind(overflow_user_root, 5),
        Err(IdMapError::CapacityExceeded)
    );
    assert_eq!(
        map.bind(overflow_dense, 6),
        Err(IdMapError::CapacityExceeded)
    );
    assert_eq!(
        map.bind_with_stable(overflow_sparse, 4, stable_from_entity_id(overflow_sparse)),
        Err(IdMapError::CapacityExceeded)
    );

    assert_eq!(map.len(), 4);
    assert_eq!(map.sparse_by_wire.len(), 2);
    assert_eq!(map.sparse_by_local.len(), 0);
    assert_eq!(map.len_wire_capacity(), dense_id as usize + 1);
    assert_eq!(map.get(overflow_sparse), None);
    assert_eq!(map.wire_of(4), None);
    assert_eq!(
        map.wire_of_stable(stable_from_entity_id(overflow_sparse)),
        None
    );
    assert_eq!(map.get(dense_id), Some(0));
    assert_eq!(map.get(user_root_id), Some(1));
    assert_eq!(map.get(sparse_a), Some(2));
    assert_eq!(map.get(sparse_b), Some(3));

    // Zero-cap map rejects every new bind fail-closed.
    let mut zero_cap = WireToLocal::with_max_entries(0);
    assert_eq!(zero_cap.bind(1, 0), Err(IdMapError::CapacityExceeded));
    assert_eq!(zero_cap.len(), 0);
    assert_eq!(zero_cap.len_wire_capacity(), 0);

    // Default cap matches WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES.
    assert_eq!(
        WireToLocal::new().max_entries(),
        WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES
    );
    Ok(())
}

#[test]
fn s1123_reserved_ids_rejected_without_polluting_existing_mappings() -> Result<(), IdMapError> {
    let mut map = WireToLocal::with_max_entries(2);
    map.bind(10, 0)?;
    map.bind(USER_ROOT_BAND_START, 1)?;
    assert_eq!(map.len(), 2);

    // Reserved checks still run even when the table is at capacity.
    assert_eq!(map.bind(SLOT_ABSENT, 2), Err(IdMapError::AbsentSentinel));
    assert_eq!(map.bind(20, SLOT_ABSENT), Err(IdMapError::AbsentSentinel));
    assert_eq!(map.bind(TRASH_ENTITY_ID, 2), Err(IdMapError::ReservedId));
    assert_eq!(map.bind(20, TRASH_ENTITY_ID), Err(IdMapError::ReservedId));
    assert_eq!(
        map.bind_identity(SLOT_ABSENT),
        Err(IdMapError::AbsentSentinel)
    );
    assert_eq!(
        map.bind_identity(TRASH_ENTITY_ID),
        Err(IdMapError::ReservedId)
    );
    assert_eq!(
        map.bind_with_stable(SLOT_ABSENT, 2, 123),
        Err(IdMapError::AbsentSentinel)
    );
    assert_eq!(
        map.bind_with_stable(TRASH_ENTITY_ID, 2, 123),
        Err(IdMapError::ReservedId)
    );

    assert_eq!(map.len(), 2);
    assert_eq!(map.get(10), Some(0));
    assert_eq!(map.wire_of(0), Some(10));
    assert_eq!(map.get(USER_ROOT_BAND_START), Some(1));
    assert_eq!(map.wire_of(1), Some(USER_ROOT_BAND_START));
    assert_eq!(map.get(SLOT_ABSENT), None);
    assert_eq!(map.get(TRASH_ENTITY_ID), None);
    Ok(())
}

#[test]
fn s1123_unbind_rebind_tracks_count_and_rejects_inconsistency() -> Result<(), IdMapError> {
    let mut map = WireToLocal::with_max_entries(3);
    let user_root = USER_ROOT_BAND_START + 7;
    let sparse_id = 0x2200_0099;

    map.bind(5, 0)?;
    map.bind(user_root, 1)?;
    map.bind(sparse_id, 2)?;
    assert_eq!(map.len(), 3);

    // Unbinding an absent key is a no-op and preserves entry_count.
    assert_eq!(map.unbind(999), None);
    assert_eq!(map.len(), 3);

    // Unbind one entry frees capacity for re-binding another wire onto the same local row.
    assert_eq!(map.unbind(sparse_id), Some(2));
    assert_eq!(map.len(), 2);
    assert_eq!(map.get(sparse_id), None);
    assert_eq!(map.wire_of(2), None);
    map.bind(0x2200_00AA, 2)?;
    assert_eq!(map.len(), 3);
    assert_eq!(map.get(0x2200_00AA), Some(2));
    assert_eq!(map.wire_of(2), Some(0x2200_00AA));

    // Unbind user_root and rebind same pair cleanly.
    assert_eq!(map.unbind(user_root), Some(1));
    assert_eq!(map.len(), 2);
    map.bind(user_root, 1)?;
    assert_eq!(map.len(), 3);

    // Corrupt reverse map on sparse entry: bind must return Inconsistent and never auto-repair.
    map.by_local[2] = SLOT_ABSENT;
    assert_eq!(map.bind(0x2200_00AA, 2), Err(IdMapError::Inconsistent));
    assert_eq!(map.wire_of(2), None);
    assert_eq!(map.len(), 3);

    // Corrupt reverse to point to a different wire while forward still matches.
    map.by_local[0] = 999;
    assert_eq!(map.bind(5, 0), Err(IdMapError::Inconsistent));
    assert_eq!(map.wire_of(0), Some(999));
    assert_eq!(map.len(), 3);
    Ok(())
}
