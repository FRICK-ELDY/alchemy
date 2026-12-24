use super::*;
use alchemy_protocol::edit_field_id;
use alchemy_protocol::wire_crypto::{
    generate_signing_key, public_key_bytes, sign_edit_commit, sign_edit_proposal,
};
use alchemy_shared_sim::{
    fold_edit_ops_chain, CrdtOp, SoftLeaseConflict, UndoError, SOFT_LEASE_TTL_TICKS,
};

fn proposal() -> EditProposal {
    let key = generate_signing_key();
    let mut p = EditProposal {
        session_pub: public_key_bytes(&key),
        control_seq: 1,
        base_scene_rev: 0,
        op_id: 1,
        ops: vec![],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&key, &mut p);
    p
}

#[test]
fn rollback_mirrors_does_not_touch_tip() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    led.tip = 7;
    let ready = ReadyLiveEdit::Reparent {
        proposal: proposal(),
        op: EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 1,
            new_parent_entity_id: 2,
        },
        prev_parent: 1,
        lease_holder_actor_id: 1,
        logic_author_undo: Vec::new(),
    };
    assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.apply_reparent(10, 2).is_success());
    assert!(led.store().pending_patches().is_empty());
    assert!(led.rollback_mirrors(&ready));
    assert_eq!(led.tip, 7);
    assert_eq!(led.parent_of(10), 1);
    assert!(led.store().pending_patches().is_empty());
}

#[test]
fn rollback_set_field_restores_flags() {
    use alchemy_protocol::encode_flags;
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    led.tip = 3;
    let prev = encode_flags(0).to_vec();
    assert!(led
        .apply_set_field(10, edit_field_id::FLAGS, PropValue::U32(7))
        .is_success());
    let ready = ReadyLiveEdit::SetField {
        proposal: proposal(),
        ops: vec![EditSetField {
            entity_id: 10,
            field_id: edit_field_id::FLAGS,
            value: encode_flags(7).to_vec(),
            expected_value_hash: vec![],
            component_id: 0,
        }],
        prev_values: vec![Some(prev)],
        lease_holder_actor_id: 1,
    };
    assert!(led.rollback_mirrors(&ready));
    assert_eq!(led.tip, 3);
    assert_eq!(led.flags_of(10), Some(0));
}

#[test]
fn queue_fail_policy_lifo_rolls_failed_and_drain_tail() {
    // Mirrors host_loop: on queue fail at index i, LIFO-rollback batch[i..]
    // while keeping earlier successfully-queued ops' ledger state.
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(3, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.apply_reparent(10, 2).is_success());
    let r1 = ReadyLiveEdit::Reparent {
        proposal: proposal(),
        op: EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 1,
            new_parent_entity_id: 2,
        },
        prev_parent: 1,
        lease_holder_actor_id: 1,
        logic_author_undo: Vec::new(),
    };
    assert!(led.apply_reparent(10, 3).is_success());
    let r2 = ReadyLiveEdit::Reparent {
        proposal: proposal(),
        op: EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 2,
            new_parent_entity_id: 3,
        },
        prev_parent: 2,
        lease_holder_actor_id: 1,
        logic_author_undo: Vec::new(),
    };
    // Simulate: r1 queued OK; r2 queue fails → rollback tail [r2] only.
    let batch = [r1, r2];
    let fail_idx = 1;
    for ready in batch[fail_idx..].iter().rev() {
        assert!(led.rollback_mirrors(ready));
    }
    assert_eq!(led.parent_of(10), 2);
    // If fail were at 0, LIFO [r2,r1] restores root parent 1.
    assert!(led.apply_reparent(10, 3).is_success());
    for ready in batch[0..].iter().rev() {
        assert!(led.rollback_mirrors(ready));
    }
    assert_eq!(led.parent_of(10), 1);
}

#[test]
fn rollback_mirrors_lifo_restores_final_parent() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(3, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    // 10: 1 → 2 → 3
    assert!(led.apply_reparent(10, 2).is_success());
    let r1 = ReadyLiveEdit::Reparent {
        proposal: proposal(),
        op: EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 1,
            new_parent_entity_id: 2,
        },
        prev_parent: 1,
        lease_holder_actor_id: 1,
        logic_author_undo: Vec::new(),
    };
    assert!(led.apply_reparent(10, 3).is_success());
    let r2 = ReadyLiveEdit::Reparent {
        proposal: proposal(),
        op: EditReparent {
            child_entity_id: 10,
            expected_parent_entity_id: 2,
            new_parent_entity_id: 3,
        },
        prev_parent: 2,
        lease_holder_actor_id: 1,
        logic_author_undo: Vec::new(),
    };
    assert_eq!(led.parent_of(10), 3);
    // FIFO would leave parent=2; LIFO restores 1.
    let awaiting = [r1, r2];
    for ready in awaiting.iter().rev() {
        assert!(led.rollback_mirrors(ready));
    }
    assert_eq!(led.parent_of(10), 1);
}

#[test]
fn depth_exceeded_is_apply_not_cycle() {
    use alchemy_shared_sim::MAX_PARENT_HOPS;
    let mut led = LiveEditLedger::default();
    // Same topology as scene_store::move_under_deeper_than_max_parent_hops_rejects_depth:
    // chain 0→1→…→MAX (MAX edges leaf→root); attach outsider under leaf.
    let mut lamport = 1u64;
    let spawn = |led: &mut LiveEditLedger, lamport: &mut u64, node: u32, parent: Option<u32>| {
        let outcome = led.store_mut().apply_sparse(CrdtOp::SpawnNode {
            ts: OpTimestamp::new(*lamport, HOST_ACTOR_ID),
            node,
            parent,
        });
        assert!(outcome.is_success(), "spawn {node}: {outcome:?}");
        *lamport += 1;
    };
    spawn(&mut led, &mut lamport, 0, None);
    for i in 1..=MAX_PARENT_HOPS as u32 {
        spawn(&mut led, &mut lamport, i, Some(i - 1));
    }
    let leaf = MAX_PARENT_HOPS as u32;
    let outsider = leaf + 1;
    spawn(&mut led, &mut lamport, outsider, None);
    let outcome = led.apply_reparent(outsider, leaf);
    assert_eq!(outcome, ApplyOutcome::RejectedDepthExceeded);
    assert_eq!(
        edit_reject_for_apply(outcome),
        alchemy_protocol::edit_reject::APPLY
    );
    assert_ne!(
        edit_reject_for_apply(outcome),
        alchemy_protocol::edit_reject::CYCLE
    );
}

#[test]
fn facade_has_no_hashmap_mirrors() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(5, 0, 3, [0.1, 0.2, 0.3, 1.0], "ab".repeat(32)));
    assert!(led.contains_entity(5));
    assert_eq!(led.flags_of(5), Some(3));
    assert_eq!(led.color_of(5), Some([0.1, 0.2, 0.3, 1.0]));
    let hex = "ab".repeat(32);
    assert_eq!(
        led.blake3_bytes(5)
            .and_then(|b| std::str::from_utf8(b).ok()),
        Some(hex.as_str())
    );
    assert_eq!(led.parent_of(5), 0);
    // SSoT is the store only; facade Move/Set leave no SimPatch backlog.
    assert_eq!(led.store().len(), 1);
    assert!(led.store().pending_patches().is_empty());
}

#[test]
fn facade_reparent_undo_redo_restores_parent() {
    let op_a = b"operator-a";
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.apply_reparent(10, 2).is_success());
    led.note_reparent_undo(op_a, 10, 1, 2);
    assert_eq!(led.parent_of(10), 2);
    assert_eq!(led.undo_len_for(op_a), 1);

    let applied = led.undo_reparent(op_a).unwrap().unwrap();
    assert_eq!(applied.to, Some(1));
    assert_eq!(led.parent_of(10), 1);
    assert!(led.store().pending_patches().is_empty());

    let applied = led.redo_reparent(op_a).unwrap().unwrap();
    assert_eq!(applied.to, Some(2));
    assert_eq!(led.parent_of(10), 2);
}

#[test]
fn facade_undo_stale_after_foreign_reparent() {
    let op_a = b"operator-a";
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(3, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.apply_reparent(10, 2).is_success());
    led.note_reparent_undo(op_a, 10, 1, 2);
    // Foreign operator wins parent.
    assert!(led.apply_reparent(10, 3).is_success());
    assert_eq!(led.undo_reparent(op_a), Err(UndoError::Stale));
    assert_eq!(led.parent_of(10), 3);
    assert_eq!(led.undo_len_for(op_a), 0);
}

#[test]
fn facade_despawn_moves_to_trash_and_keeps_pending_despawns() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(100, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    // Canonical id (not in pending_spawns) → trash + pending_despawns for Save.
    assert_eq!(
        led.note_live_despawn(100),
        NoteLiveDespawn::Trashed {
            restore_parent: None
        }
    );
    assert!(!led.contains_entity(100));
    assert!(led.store().is_trashed(100));
    assert!(led.pending_despawns.contains(&100));
    assert!(led.store().pending_patches().is_empty());
    // Idempotent re-despawn keeps Save projection.
    assert_eq!(
        led.note_live_despawn(100),
        NoteLiveDespawn::Trashed {
            restore_parent: None
        }
    );
    assert!(led.pending_despawns.contains(&100));
    assert!(led.store().is_trashed(100));
    // Session spawn cancel recycles freelist instead of trash / pending_despawns.
    assert!(led.note_spawn_with_parent(200, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    led.note_pending_spawn(PendingSpawn {
        entry: SceneEntry {
            entity_id: 200,
            blake3: String::new(),
            x: 0.0,
            y: 0.0,
            z: 0.0,
            half_extent: 0.0,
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
        },
        spawn_ticket: "t".into(),
    });
    assert_eq!(led.note_live_despawn(200), NoteLiveDespawn::SessionRecycled);
    assert!(!led.pending_despawns.contains(&200));
    assert!(led.freelist.contains(&200));
    assert!(!led.store().contains(200));
    // Overlay session spawn cancel also recycles (no Save despawns).
    assert!(led.note_spawn_with_parent(201, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    led.note_overlay_spawn(201);
    assert!(led.is_overlay_entity(201));
    assert_eq!(led.note_live_despawn(201), NoteLiveDespawn::SessionRecycled);
    assert!(!led.is_overlay_entity(201));
    assert!(!led.pending_despawns.contains(&201));
    assert!(led.freelist.contains(&201));
}

#[test]
fn facade_despawn_undo_restores_then_gc_is_noop() {
    let op_a = b"operator-a";
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    let NoteLiveDespawn::Trashed {
        restore_parent: prev,
    } = led.note_live_despawn(10)
    else {
        panic!("expected trash");
    };
    assert_eq!(prev, Some(1));
    led.note_despawn_undo(op_a, 10, prev.unwrap_or(0));
    assert_eq!(led.undo_len_for(op_a), 1);
    let restored = led.undo_reparent(op_a).expect("undo");
    assert!(restored.is_some());
    assert!(led.contains_entity(10));
    assert_eq!(led.parent_of(10), 1);
    assert!(!led.pending_despawns.contains(&10));
    // Re-trash, record undo, force GC → No-op.
    let NoteLiveDespawn::Trashed {
        restore_parent: prev2,
    } = led.note_live_despawn(10)
    else {
        panic!("expected re-trash");
    };
    led.note_despawn_undo(op_a, 10, prev2.unwrap_or(0));
    led.gc_trash_with_limits(0, 0);
    assert!(!led.store().contains(10));
    assert_eq!(led.undo_reparent(op_a), Ok(None));
    assert_eq!(led.undo_len_for(op_a), 0);
}

#[test]
fn facade_reseed_after_trash_clears_pending_and_trash_index() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(matches!(
        led.note_live_despawn(10),
        NoteLiveDespawn::Trashed { .. }
    ));
    assert!(led.pending_despawns.contains(&10));
    assert!(led.store().is_trashed(10));
    // Re-seed must not leave a live node that GC / clear_save would delete.
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.contains_entity(10));
    assert!(!led.store().is_trashed(10));
    assert!(!led.pending_despawns.contains(&10));
    led.gc_trash_with_limits(0, 0);
    assert!(led.contains_entity(10), "GC must not remove revived id");
}

#[test]
fn facade_reseed_after_gc_clears_stale_pending_despawns() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(matches!(
        led.note_live_despawn(10),
        NoteLiveDespawn::Trashed { .. }
    ));
    led.gc_trash_with_limits(0, 0);
    assert!(!led.store().contains(10));
    assert!(
        led.pending_despawns.contains(&10),
        "Save projection until clear"
    );
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.contains_entity(10));
    assert!(
        !led.pending_despawns.contains(&10),
        "re-seed must drop GC'd pending projection"
    );
}

#[test]
fn note_reparent_undo_skips_trashed_child_after_despawn_race() {
    let op_a = b"operator-a";
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(matches!(
        led.note_live_despawn(10),
        NoteLiveDespawn::Trashed { .. }
    ));
    // Barrier Ok after trash must not re-seed the stack.
    led.note_reparent_undo(op_a, 10, 1, 0);
    assert_eq!(led.undo_len_for(op_a), 0);
    assert!(led.undo_stacks.is_empty());
}

#[test]
fn facade_cycle_reject_leaves_parent_unchanged() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(2, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(3, 2, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    // 1 → 2 → 3; moving 1 under 3 would cycle.
    let outcome = led.apply_reparent(1, 3);
    assert_eq!(outcome, ApplyOutcome::RejectedCycle);
    assert_eq!(
        edit_reject_for_apply(outcome),
        alchemy_protocol::edit_reject::CYCLE
    );
    assert_eq!(led.parent_of(1), 0);
    assert_eq!(led.parent_of(2), 1);
    assert_eq!(led.parent_of(3), 2);
}

#[test]
fn soft_lease_blocks_other_actor_until_expiry() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.try_acquire_soft_lease(10, 1).is_ok());
    assert!(
        led.try_acquire_soft_lease(10, 1).is_ok(),
        "same actor refresh"
    );
    assert_eq!(
        led.try_acquire_soft_lease(10, 2),
        Err(SoftLeaseConflict),
        "other actor blocked while lease active"
    );
    for _ in 0..=SOFT_LEASE_TTL_TICKS {
        led.advance_lease_tick();
    }
    assert!(
        led.try_acquire_soft_lease(10, 2).is_ok(),
        "other actor may acquire after expiry"
    );
}

#[test]
fn soft_lease_cleared_on_despawn() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.try_acquire_soft_lease(10, 1).is_ok());
    assert!(matches!(
        led.note_live_despawn(10),
        NoteLiveDespawn::Trashed { .. }
    ));
    // Entity trashed; lease row cleared — re-seed clears trash/pending first.
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(!led.pending_despawns.contains(&10));
    assert!(led.try_acquire_soft_lease(10, 2).is_ok());
}

#[test]
fn soft_lease_allows_does_not_refresh_ttl() {
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.try_acquire_soft_lease(10, 1).is_ok());
    let expires = led.soft_lease_of(10).unwrap().lease_expires_tick;
    led.advance_lease_tick();
    assert!(led.soft_lease_allows(10, 1).is_ok());
    assert_eq!(
        led.soft_lease_of(10).unwrap().lease_expires_tick,
        expires,
        "allows must not extend TTL"
    );
}

#[test]
fn fold_confirmed_op_after_bump_updates_chain_tip() {
    let mut led = LiveEditLedger::default();
    assert_eq!(led.op_chain_hash, [0u8; 32]);
    let tip = led.bump_tip();
    assert_eq!(tip, 1);
    let op = CrdtOp::SpawnNode {
        ts: OpTimestamp {
            lamport: 1,
            actor_id: HOST_ACTOR_ID,
        },
        node: 10,
        parent: None,
    };
    let seq1 = led.fold_confirmed_op(42, op.clone());
    assert_ne!(seq1.op_chain_hash, [0u8; 32]);
    assert_eq!(led.op_chain_hash, seq1.op_chain_hash);
    assert_eq!(seq1.host_epoch, 42);
    assert_eq!(seq1.room_seq, 1);
    assert_eq!(seq1.op, op);

    let tip2 = led.bump_tip();
    assert_eq!(tip2, 2);
    let op2 = CrdtOp::MoveNode {
        ts: OpTimestamp {
            lamport: 2,
            actor_id: HOST_ACTOR_ID,
        },
        node: 10,
        new_parent: Some(1),
    };
    let seq2 = led.fold_confirmed_op(42, op2.clone());
    assert_ne!(seq2.op_chain_hash, seq1.op_chain_hash);
    assert_eq!(seq2.room_seq, 2);
    assert_eq!(seq2.op, op2);
    assert_eq!(led.op_chain_hash, seq2.op_chain_hash);

    // Same inputs → same fold (deterministic).
    let mut led2 = LiveEditLedger::default();
    let _ = led2.bump_tip();
    assert_eq!(
        led2.fold_confirmed_op(42, op).op_chain_hash,
        seq1.op_chain_hash
    );
}

#[test]
fn preflight_live_despawn_agrees_with_note_outcomes() {
    let mut led = LiveEditLedger::default();
    assert!(
        !led.preflight_live_despawn(999),
        "absent id must not pass preflight"
    );
    assert_eq!(led.note_live_despawn(999), NoteLiveDespawn::Failed);
    assert!(!led.contains_entity(999));
    assert!(!led.pending_despawns.contains(&999));

    assert!(led.note_spawn_with_parent(100, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.preflight_live_despawn(100));
    assert!(matches!(
        led.note_live_despawn(100),
        NoteLiveDespawn::Trashed { .. }
    ));
    // Idempotent trash still preflights.
    assert!(led.preflight_live_despawn(100));

    assert!(led.note_spawn_with_parent(201, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    led.note_overlay_spawn(201);
    assert!(led.preflight_live_despawn(201));
    assert_eq!(led.note_live_despawn(201), NoteLiveDespawn::SessionRecycled);
}

#[test]
fn forget_world_absent_entity_never_projects_save_despawn() {
    // overlay path
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
    led.note_overlay_spawn(100);
    led.forget_world_absent_entity(100);
    assert!(!led.contains_entity(100));
    assert!(!led.is_overlay_entity(100));
    assert!(!led.pending_despawns.contains(&100));

    // overlay mark already lost (Save / compensate raced): still hard-removed
    assert!(led.note_spawn_with_parent(101, 0, 0, [1.0; 4], String::new()));
    led.forget_world_absent_entity(101);
    assert!(!led.contains_entity(101));
    assert!(!led.pending_despawns.contains(&101));

    // unknown id is a no-op
    led.forget_world_absent_entity(999);
    assert!(!led.pending_despawns.contains(&999));
}

#[test]
fn reassert_overlay_only_after_resync_forgot_it() {
    let mut led = LiveEditLedger::default();
    // Old holder's row, then new holder's CAS (world reused the id), then the old
    // holder's resync forgets, then the new holder's physics apply re-asserts.
    assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
    led.note_overlay_spawn(100);
    led.note_overlay_spawn(100); // new holder's CAS
    led.forget_world_absent_entity(100);
    assert!(!led.is_overlay_entity(100));
    assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
    led.reassert_overlay_if_forgotten(100);
    assert!(led.is_overlay_entity(100));

    // Never forgotten → no-op.
    led.reassert_overlay_if_forgotten(777);
    assert!(!led.is_overlay_entity(777));
}

#[test]
fn reassert_does_not_revive_marks_cleared_by_save_or_other_paths() {
    // Save clears the mark after a forget: no revival.
    let mut led = LiveEditLedger::default();
    led.note_overlay_spawn(100);
    led.forget_world_absent_entity(100);
    led.clear_save_pending();
    led.reassert_overlay_if_forgotten(100);
    assert!(!led.is_overlay_entity(100));

    // A stale forget older than the next CAS is superseded by it.
    led.note_overlay_spawn(101);
    led.forget_world_absent_entity(101);
    led.note_overlay_spawn(101); // later CAS (new holder), no forget since
    led.clear_overlay_entity(101); // compensate DELETE legitimately dropped it
    led.reassert_overlay_if_forgotten(101);
    assert!(!led.is_overlay_entity(101));

    // Normal despawn also drops stale memory.
    led.note_overlay_spawn(102);
    led.forget_world_absent_entity(102);
    assert!(led.note_spawn_with_parent(102, 0, 0, [1.0; 4], String::new()));
    led.note_overlay_spawn(102);
    let _ = led.note_live_despawn(102);
    led.reassert_overlay_if_forgotten(102);
    assert!(!led.is_overlay_entity(102));
}
#[test]
fn note_live_despawn_failed_leaves_store_existence_unchanged() {
    // Completion (x0110): Failed 後の SceneStore 存在集合は変わらない
    // （canonical sparse-first では XPBD 未着手 → EpochSheet も一致）。
    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
    let before: HashSet<u32> = led
        .entity_ids()
        .iter()
        .copied()
        .filter(|&id| led.contains_entity(id))
        .collect();
    assert_eq!(led.note_live_despawn(999), NoteLiveDespawn::Failed);
    let after: HashSet<u32> = led
        .entity_ids()
        .iter()
        .copied()
        .filter(|&id| led.contains_entity(id))
        .collect();
    assert_eq!(before, after);
    assert!(!LiveEditLedger::despawn_failed_needs_physics_restore(
        false,
        led.contains_entity(999)
    ));
    assert!(LiveEditLedger::despawn_failed_needs_physics_restore(
        true,
        led.contains_entity(1)
    ));
    assert!(!LiveEditLedger::despawn_failed_needs_physics_restore(
        true, false
    ));
}

#[test]
fn save_reload_component_records_roundtrip() {
    let mut host = LiveEditLedger::default();
    assert!(host.note_spawn_with_parent(42, 0, 0, [1.0; 4], String::new()));
    assert!(host
        .apply_attach_component(42, 7001, alchemy_shared_sim::ComponentKind::Light)
        .is_success());
    assert!(host
        .apply_set_component_field(
            7001,
            alchemy_protocol::edit_field_id::LIGHT_RANGE,
            alchemy_shared_sim::PropValue::F32(19.5),
        )
        .is_success());
    assert!(host.apply_set_component_enabled(7001, false).is_success());

    let exported = host.export_component_records();
    assert_eq!(exported.len(), 1);
    let json = serde_json::to_string(&exported).expect("serialize");
    let parsed: Vec<crate::room_token::SceneComponentRecord> =
        serde_json::from_str(&json).expect("deserialize");

    let mut reloaded = LiveEditLedger::default();
    assert!(reloaded.note_spawn_with_parent(42, 0, 0, [1.0; 4], String::new()));
    reloaded.seed_components(&parsed);
    assert_eq!(reloaded.export_component_records(), exported);
}

#[test]
fn despawn_pending_spawn_source_transfers_ticket_to_live_duplicate() {
    let mut led = LiveEditLedger::default();
    let entry = SceneEntry {
        entity_id: 20,
        blake3: "aa".repeat(32),
        x: 1.0,
        y: 2.0,
        z: 3.0,
        a: 1.0,
        ..Default::default()
    };
    assert!(led.note_spawn_entry(&entry));
    led.pending_spawns.insert(
        20,
        PendingSpawn {
            entry,
            spawn_ticket: "ticket-xyz".into(),
        },
    );
    let plan1 = led.prepare_duplicate_subtree(20, 20).expect("dup 1");
    let dup1 = plan1.remap.entity_map[0].1;
    led.confirm_duplicate_barrier(&plan1.remap.entity_map, Vec::new());
    let plan2 = led.prepare_duplicate_subtree(20, dup1).expect("dup 2");
    let dup2 = plan2.remap.entity_map[0].1;
    led.confirm_duplicate_barrier(&plan2.remap.entity_map, Vec::new());

    assert_eq!(led.note_live_despawn(20), NoteLiveDespawn::SessionRecycled);
    assert!(!led.pending_spawns.contains_key(&20));
    // Lowest live duplicate inherits the SpawnTicket; sibling repoints to it.
    assert_eq!(
        led.pending_spawns
            .get(&dup1)
            .map(|p| p.spawn_ticket.as_str()),
        Some("ticket-xyz")
    );
    assert!(!led.is_session_duplicate(dup1));
    assert_eq!(led.duplicate_source_of(dup2), Some(dup1));
}

#[test]
fn despawn_pending_spawn_source_skips_in_flight_duplicate_and_overlay_deleted_never_pollutes_pending_despawns(
) {
    // 1) In-flight duplicate (barrier not yet confirmed) must NOT inherit pending_spawns.
    let mut led = LiveEditLedger::default();
    let entry = SceneEntry {
        entity_id: 25,
        blake3: "cc".repeat(32),
        a: 1.0,
        ..Default::default()
    };
    assert!(led.note_spawn_entry(&entry));
    led.pending_spawns.insert(
        25,
        PendingSpawn {
            entry,
            spawn_ticket: "ticket-inflight".into(),
        },
    );
    let plan = led
        .prepare_duplicate_subtree(25, 25)
        .expect("in-flight dup");
    let dup_id = plan.remap.entity_map[0].1;
    assert_eq!(led.note_live_despawn(25), NoteLiveDespawn::SessionRecycled);
    assert!(!led.pending_spawns.contains_key(&dup_id));

    // 2) Already-deleted overlay row must NEVER land in `pending_despawns` even if a
    // duplicate raced into `session_duplicates` before HostLoop finished apply.
    let mut led2 = LiveEditLedger::default();
    let ov_entry = SceneEntry {
        entity_id: 35,
        blake3: "dd".repeat(32),
        a: 1.0,
        ..Default::default()
    };
    assert!(led2.note_spawn_entry(&ov_entry));
    led2.note_overlay_spawn(35);
    let _ = led2.prepare_duplicate_subtree(35, 35).expect("raced dup");
    assert_eq!(
        led2.note_live_despawn_overlay_deleted(35),
        NoteLiveDespawn::SessionRecycled
    );
    assert!(!led2.pending_despawns.contains(&35));
}

#[test]
fn despawn_overlay_source_with_live_duplicate_defers_to_pending_despawns() {
    let mut led = LiveEditLedger::default();
    let entry = SceneEntry {
        entity_id: 30,
        blake3: "bb".repeat(32),
        a: 1.0,
        ..Default::default()
    };
    assert!(led.note_spawn_entry(&entry));
    led.note_overlay_spawn(30);
    let plan = led.prepare_duplicate_subtree(30, 30).expect("dup");
    let dup = plan.remap.entity_map[0].1;
    assert!(led.has_live_duplicate_from_source(30));

    assert!(matches!(
        led.note_live_despawn(30),
        NoteLiveDespawn::Trashed { .. }
    ));
    assert!(led.pending_despawns.contains(&30));
    assert!(!led.is_overlay_entity(30));
    assert_eq!(led.duplicate_source_of(dup), Some(30));
}

#[test]
fn clear_save_pending_matching_preserves_concurrent_entries() {
    let mut led = LiveEditLedger::default();
    let e1 = SceneEntry {
        entity_id: 40,
        half_extent: 0.25,
        a: 1.0,
        ..Default::default()
    };
    assert!(led.note_spawn_entry(&e1));
    let p1 = led.prepare_duplicate_subtree(40, 40).expect("dup 1");
    let dup1 = p1.remap.entity_map[0].1;
    let p2 = led.prepare_duplicate_subtree(40, dup1).expect("dup 2");
    let dup2 = p2.remap.entity_map[0].1;
    led.note_overlay_spawn(50);
    led.note_overlay_spawn(51);

    let patches = crate::room_token::SceneSavePatches {
        duplicates: vec![crate::room_token::SceneDuplicatePatch {
            entry: SceneEntry {
                entity_id: dup1,
                ..Default::default()
            },
            source_entity_id: 40,
            meta: Default::default(),
        }],
        ..Default::default()
    };
    led.clear_save_pending_matching(&patches, &[50]);
    assert!(!led.is_session_duplicate(dup1));
    assert!(led.is_session_duplicate(dup2));
    assert!(!led.is_overlay_entity(50));
    assert!(led.is_overlay_entity(51));
}

#[test]
fn s16_commit_log_incremental_catchup_and_ring_buffer_eviction() {
    let host_key = generate_signing_key();
    let mut led = LiveEditLedger {
        host_epoch: 7,
        ..Default::default()
    };

    let mut expected_hash = [0u8; 32];
    for seq in 1..=5u64 {
        let op = alchemy_protocol::EditOp {
            op: Some(alchemy_protocol::edit_op::Op::SetField(EditSetField {
                entity_id: 10,
                field_id: edit_field_id::NODE_NAME,
                value: format!("name-{seq}").into_bytes(),
                expected_value_hash: vec![],
                component_id: 0,
            })),
        };
        let (tip, epoch, hash) = led.bump_tip_and_fold_ops(std::slice::from_ref(&op));
        assert_eq!(tip, seq);
        assert_eq!(epoch, 7);
        expected_hash = fold_edit_ops_chain(&expected_hash, 7, seq, std::slice::from_ref(&op));
        assert_eq!(hash, expected_hash);

        let mut commit = EditCommit {
            scene_rev: tip,
            op_id: seq,
            author_session_pub: public_key_bytes(&host_key).to_vec(),
            accepted: true,
            reject_reason: 0,
            ops: vec![op],
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: hash.to_vec(),
            host_epoch: epoch,
        };
        sign_edit_commit(&host_key, &mut commit);
        led.push_signed_commit(commit);
    }

    // Client at rev 2 receives incremental commits 3, 4, 5 without snapshot.
    let resp = led.query_commits_since(2);
    assert!(!resp.snapshot_required);
    assert_eq!(resp.latest_scene_rev, 5);
    assert_eq!(resp.latest_op_chain_hash, expected_hash.to_vec());
    let revs: Vec<u64> = resp.commits.iter().map(|c| c.scene_rev).collect();
    assert_eq!(revs, vec![3, 4, 5]);

    // Cold client (from_scene_rev == 0) must fall back to full snapshot.
    assert!(led.query_commits_since(0).snapshot_required);

    // Push beyond MAX_COMMIT_LOG_LEN -> rev 1 evicted -> fail-closed snapshot_required.
    for seq in 6..=(MAX_COMMIT_LOG_LEN as u64 + 10) {
        let (tip, epoch, hash) = led.bump_tip_and_fold_ops(&[]);
        let mut commit = EditCommit {
            scene_rev: tip,
            op_id: seq,
            author_session_pub: public_key_bytes(&host_key).to_vec(),
            accepted: true,
            reject_reason: 0,
            ops: vec![],
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: hash.to_vec(),
            host_epoch: epoch,
        };
        sign_edit_commit(&host_key, &mut commit);
        led.push_signed_commit(commit);
    }
    assert!(led.query_commits_since(1).snapshot_required);
    let recent = led.query_commits_since(led.tip - 3);
    assert!(!recent.snapshot_required);
    assert_eq!(recent.commits.len(), 3);
}

#[test]
fn apply_logic_ring1_effect_encodes_f32x3_and_generic_props_s910() {
    use alchemy_protocol::{decode_f32x3, edit_field_id, edit_op::Op};
    use alchemy_shared_sim::{ComponentKind, LogicEffect, PropValue};

    let mut led = LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Box".into()));
    assert!(led
        .apply_attach_component(10, 600, ComponentKind::BoxMesh)
        .is_success());

    let eff = LogicEffect::SetComponentProp {
        component_id: 600,
        field_id: edit_field_id::BOX_MESH_SIZE,
        value: PropValue::F32x3([2.0, 3.5, 4.25]),
    };
    let Some(op) = led.apply_logic_ring1_effect(&eff, 0) else {
        panic!("PropValue::F32x3 must encode and apply via apply_logic_ring1_effect");
    };
    match op.op {
        Some(Op::SetField(sf)) => {
            assert_eq!(sf.entity_id, 10);
            assert_eq!(sf.component_id, 600);
            assert_eq!(sf.field_id, edit_field_id::BOX_MESH_SIZE);
            assert_eq!(decode_f32x3(&sf.value), Some([2.0, 3.5, 4.25]));
        }
        other => panic!("expected SetField op, got {other:?}"),
    }
    assert_eq!(
        led.component_property_of(600, edit_field_id::BOX_MESH_SIZE),
        Some(&PropValue::F32x3([2.0, 3.5, 4.25]))
    );
}
