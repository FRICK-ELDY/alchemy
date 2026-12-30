use super::*;
use crate::inventory_spawn;
use crate::sim::{demo_entries_for_test, LocoMode};
use alchemy_protocol::DEFAULT_MOVE_SPEED;

#[test]
fn manifest_query_reply_err_gate_and_empty() {
    assert_eq!(
        manifest_query_reply_err(false, b"sealed"),
        Some("manifest unavailable (credential hard expiry)")
    );
    assert_eq!(
        manifest_query_reply_err(true, b""),
        Some("manifest not ready")
    );
    assert_eq!(manifest_query_reply_err(true, b"sealed"), None);
}

#[test]
fn read_manifest_query_snapshot_atomic_gate_and_bytes() {
    let snap = RwLock::new(HostPublishSnapshot {
        publish_allowed: true,
        hard_expire_at: None,
        hard_expire_wall_at: None,
        host_generation: 1,
        manifest_bytes: b"body".to_vec(),
        manifest_revision: 1,
        manifest_epoch: 0,
    });
    let (allowed, bytes) = read_manifest_query_snapshot(&snap, Instant::now());
    assert!(allowed);
    assert_eq!(bytes, b"body");

    {
        let mut g = snap.write().unwrap();
        g.publish_allowed = false;
        g.manifest_bytes = b"stale".to_vec();
    }
    let (allowed, bytes) = read_manifest_query_snapshot(&snap, Instant::now());
    assert!(!allowed);
    assert_eq!(bytes, b"stale");
    assert_eq!(
        manifest_query_reply_err(allowed, &bytes),
        Some("manifest unavailable (credential hard expiry)")
    );
}

fn test_loop(publish_allowed: bool) -> HostLoop {
    test_loop_with_despawn_inbox(publish_allowed, DespawnInbox::empty_for_test())
}

fn test_loop_with_despawn_inbox(publish_allowed: bool, despawn_inbox: DespawnInbox) -> HostLoop {
    test_loop_with_inboxes(
        publish_allowed,
        despawn_inbox,
        crate::live_edit::LiveEditInbox::empty_for_test(),
    )
}

fn test_loop_with_inboxes(
    publish_allowed: bool,
    despawn_inbox: DespawnInbox,
    live_inbox: crate::live_edit::LiveEditInbox,
) -> HostLoop {
    let entries = demo_entries_for_test();
    let mut physics = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    crate::sim::project_demo_boxes(&mut physics, &entries);
    test_loop_from_parts(publish_allowed, despawn_inbox, live_inbox, entries, physics)
}

fn test_loop_legacy(publish_allowed: bool) -> HostLoop {
    let entries = crate::sim::legacy_demo_entries_for_test();
    let physics = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
    test_loop_from_parts(
        publish_allowed,
        DespawnInbox::empty_for_test(),
        crate::live_edit::LiveEditInbox::empty_for_test(),
        entries,
        physics,
    )
}

fn test_loop_from_parts(
    publish_allowed: bool,
    despawn_inbox: DespawnInbox,
    live_inbox: crate::live_edit::LiveEditInbox,
    entries: Vec<alchemy_protocol::SceneEntry>,
    physics: PhysicsWorld,
) -> HostLoop {
    let slots = physics.user_root_slot_count();
    let now = Instant::now();
    let mut host = HostLoop::new(HostLoopParts {
        physics,
        outbound: Arc::new(OutboundHub::new()),
        publish_stats: Arc::new(PublishStats::default()),
        presence: Arc::new(Mutex::new(PresenceIntents::with_slots(slots))),
        sessions: Arc::new(Mutex::new(SessionTable::default())),
        intent_rates: Arc::new(Mutex::new(IntentRateLimiter::new())),
        publish_snapshot: Arc::new(RwLock::new(HostPublishSnapshot {
            publish_allowed,
            hard_expire_at: None,
            hard_expire_wall_at: None,
            host_generation: 1,
            manifest_bytes: vec![1, 2, 3],
            manifest_revision: 1,
            manifest_epoch: 0,
        })),
        spawn_inbox: SpawnInbox::empty_for_test(),
        despawn_inbox,
        despawn_resync_tx: std::sync::mpsc::channel().0,
        overlay_resync: None,
        live_inbox,
        live_edit: crate::live_edit::new_shared_live_edit(),
        live_commit: None,
        shared_scene: Arc::new(RwLock::new(RoomScene {
            revision: 1,
            entries,
            locomotion: None,
            owner_sub: None,
            components: vec![],
            entry_meta: Default::default(),
        })),
        force_reseal: Arc::new(AtomicBool::new(false)),
        world_url: "http://127.0.0.1:9".into(),
        http_auth: SharedHostHttpAuth::new(
            "test-token".into(),
            alchemy_protocol::wire_crypto::generate_signing_key(),
            "test-sub".into(),
        ),
        dt: 1.0 / PHYSICS_HZ as f32,
        manifest_bytes: vec![1, 2, 3],
        manifest_revision: 1,
        manifest_epoch: 0,
        last_manifest: now,
        last_presence: now,
        last_presence_rev: 0,
        last_publish_denied_log: now - Duration::from_secs(60),
        resume_sim_tick: 0,
        room_id: "local".into(),
        sim_state_cache: Arc::new(Mutex::new(None)),
        dual_ast_cache: Arc::new(Mutex::new(
            alchemy_shared_sim::DualAstRuntimeState::default(),
        )),
        initial_dual_ast_state: None,
        scrub_overlays: crate::scrub::ScrubOverlayTable::shared(),
    });
    host.resync_sink = ResyncSink::Recorded(Vec::new());
    host
}

/// P2-6: after an overlay despawn lost the install race (shared still lists the id),
/// the resync tick makes Scene Store, XPBD and the shared view agree on absence.
#[test]
fn overlay_resync_converges_scene_store_physics_and_shared_view() {
    let (tx, inbox) = DespawnInbox::pair();
    let mut host = test_loop_with_despawn_inbox(true, inbox);
    let entry = alchemy_protocol::SceneEntry {
        entity_id: 100,
        blake3: "bb".repeat(32),
        x: 1.0,
        y: 2.0,
        z: 3.0,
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
    };
    // Pre-race state: entity live everywhere, tracked as an overlay row.
    assert!(host.physics_for_test().spawn_mesh_entry(&entry));
    {
        let mut shared = host.shared_scene_for_test().write().unwrap();
        shared.revision = 6;
        shared.entries.push(entry.clone());
    }
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], entry.blake3.clone()));
        led.note_overlay_spawn(100);
    }
    // Re-fetched canonical scene: same generation, row gone.
    let mut world = host.shared_scene_for_test().read().unwrap().clone();
    world.entries.retain(|e| e.entity_id != 100);

    // Race: world DELETE committed (rev 6, no id 100) but shared already sits at rev 6
    // listing it → apply Rejects (stale install). Nothing converges yet, and the
    // overlay mark must survive so the ledger path later stays SessionRecycled.
    tx.send(inventory_despawn::ReadyDespawn {
        entity_id: 100,
        prepare: inventory_despawn::DespawnPrepare::Overlay {
            scene: world.clone(),
        },
        edit_proposal: None,
        compensate_entry: None,
        despawn_author: None,
    })
    .unwrap();
    host.tick(Instant::now());
    assert!(host
        .physics_for_test()
        .mesh_entity_ids()
        .any(|id| id == 100));
    assert!(host
        .shared_scene_for_test()
        .read()
        .unwrap()
        .entries
        .iter()
        .any(|e| e.entity_id == 100));
    {
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(led.contains_entity(100));
        assert!(led.is_overlay_entity(100), "mark kept until resync decides");
        assert!(!led.pending_despawns.contains(&100));
    }
    assert_eq!(host.resync_requests_for_test(), &[(100, 0)]);

    tx.send(inventory_despawn::ReadyDespawn {
        entity_id: 100,
        prepare: inventory_despawn::DespawnPrepare::Resync { world, round: 0 },
        edit_proposal: None,
        compensate_entry: None,
        despawn_author: None,
    })
    .unwrap();

    host.tick(Instant::now());

    assert!(!host
        .physics_for_test()
        .mesh_entity_ids()
        .any(|id| id == 100));
    assert!(!host
        .shared_scene_for_test()
        .read()
        .unwrap()
        .entries
        .iter()
        .any(|e| e.entity_id == 100));
    let led = host.live_edit_for_test().lock().unwrap();
    assert!(!led.contains_entity(100));
    assert!(!led.is_overlay_entity(100));
    assert!(!led.pending_despawns.contains(&100));
}

/// P2-6: a shared view that stays newer than every fetched generation re-fetches a bounded
/// number of rounds, then gives up without touching ledger / physics / shared.
#[test]
fn overlay_resync_superseded_rounds_are_bounded() {
    let (tx, inbox) = DespawnInbox::pair();
    let mut host = test_loop_with_despawn_inbox(true, inbox);
    {
        let mut shared = host.shared_scene_for_test().write().unwrap();
        shared.revision = 9;
        shared.entries.push(alchemy_protocol::SceneEntry {
            entity_id: 100,
            blake3: "bb".repeat(32),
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
        });
    }
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
        led.note_overlay_spawn(100);
    }
    for round in 0..inventory_despawn::MAX_RESYNC_ROUNDS {
        // Fetched generation (6) is older than shared (9) and cannot judge the row.
        let mut world = host.shared_scene_for_test().read().unwrap().clone();
        world.revision = 6;
        world.entries.retain(|e| e.entity_id != 100);
        tx.send(inventory_despawn::ReadyDespawn {
            entity_id: 100,
            prepare: inventory_despawn::DespawnPrepare::Resync { world, round },
            edit_proposal: None,
            compensate_entry: None,
            despawn_author: None,
        })
        .unwrap();
        host.tick(Instant::now());
    }
    assert_eq!(host.resync_requests_for_test(), &[(100, 1), (100, 2)]);
    assert_eq!(host.shared_scene_for_test().read().unwrap().revision, 9);
    let led = host.live_edit_for_test().lock().unwrap();
    assert!(led.contains_entity(100) && led.is_overlay_entity(100));
    assert!(!led.pending_despawns.contains(&100));
    assert!(
        host.overlay_resync.outstanding_ids().contains(&100),
        "abandon must leave an observable outstanding id"
    );
}

/// P2-4: after bounded resync abandon, a later shared install that drops the id converges
/// Scene Store / XPBD and clears the outstanding tracker.
#[test]
fn abandoned_overlay_resync_reconciles_when_later_install_drops_id() {
    let (tx, inbox) = DespawnInbox::pair();
    let mut host = test_loop_with_despawn_inbox(true, inbox);
    let entry = alchemy_protocol::SceneEntry {
        entity_id: 100,
        blake3: "bb".repeat(32),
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
    };
    assert!(host.physics_for_test().spawn_mesh_entry(&entry));
    {
        let mut shared = host.shared_scene_for_test().write().unwrap();
        shared.revision = 9;
        shared.entries.push(entry);
    }
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
        led.note_overlay_spawn(100);
    }
    for round in 0..inventory_despawn::MAX_RESYNC_ROUNDS {
        let mut world = host.shared_scene_for_test().read().unwrap().clone();
        world.revision = 6;
        world.entries.retain(|e| e.entity_id != 100);
        tx.send(inventory_despawn::ReadyDespawn {
            entity_id: 100,
            prepare: inventory_despawn::DespawnPrepare::Resync { world, round },
            edit_proposal: None,
            compensate_entry: None,
            despawn_author: None,
        })
        .unwrap();
        host.tick(Instant::now());
    }
    assert!(host.overlay_resync.outstanding_ids().contains(&100));

    // Later install: shared advances and drops the id (credential poll / newer scene).
    {
        let mut shared = host.shared_scene_for_test().write().unwrap();
        shared.revision = 10;
        shared.entries.retain(|e| e.entity_id != 100);
    }
    host.tick(Instant::now());

    assert!(!host.overlay_resync.outstanding_ids().contains(&100));
    assert!(!host
        .physics_for_test()
        .mesh_entity_ids()
        .any(|id| id == 100));
    let led = host.live_edit_for_test().lock().unwrap();
    assert!(!led.contains_entity(100));
    assert!(!led.is_overlay_entity(100));
    assert!(!led.pending_despawns.contains(&100));
}

/// P2-6: a resync for the previous holder of a world-reused id may clear the overlay mark
/// between CAS and physics apply; applying the new spawn must re-assert it.
#[test]
fn spawn_apply_reasserts_overlay_mark_lost_to_resync_of_reused_id() {
    let (tx, inbox) = SpawnInbox::pair();
    let mut host = test_loop(true);
    host.spawn_inbox = inbox;
    let entry = alchemy_protocol::SceneEntry {
        entity_id: 100,
        blake3: "cc".repeat(32),
        x: 1.0,
        y: 2.0,
        z: 3.0,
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
    };
    // CAS marked the new holder, then the old holder's resync forgot the id.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        led.note_overlay_spawn(100);
        led.forget_world_absent_entity(100);
        assert!(!led.is_overlay_entity(100));
    }
    let mut scene = host.shared_scene_for_test().read().unwrap().clone();
    scene.revision += 1;
    scene.entries.push(entry.clone());
    tx.send(inventory_spawn::ReadySpawn {
        entry,
        scene,
        edit_proposal: None,
    })
    .unwrap();
    host.tick(Instant::now());
    assert!(host
        .physics_for_test()
        .mesh_entity_ids()
        .any(|id| id == 100));
    let led = host.live_edit_for_test().lock().unwrap();
    assert!(led.contains_entity(100));
    assert!(
        led.is_overlay_entity(100),
        "a live overlay row must stay on the overlay DELETE path"
    );
}
#[test]
fn mid_net_reclaim_submits_removes_only() {
    let mut host = test_loop(true);
    let t0 = Instant::now();
    {
        let mut p = host.presence_for_test().lock().unwrap();
        assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
        let entity = p.reclaim_sub("alice", "leave").expect("reclaim");
        assert_eq!(entity.0, PhysicsWorld::user_root_entity_id(0));
    }
    // First tick after boot is step 1 → mid-net (not multiple of PHYSICS_PER_NET).
    host.tick(t0);
    assert_eq!(host.physics_steps_for_test(), 1);
    let sample = host
        .outbound_for_test()
        .take_pending_frame_for_test()
        .expect("mid-net frame");
    assert!(sample.removes_only);
    assert!(sample.poses.is_empty());
    assert_eq!(sample.removes, vec![PhysicsWorld::user_root_entity_id(0)]);
    assert!(!sample.resume_catchup);
}

#[test]
fn resume_catchup_sets_on_gate_restore() {
    let mut host = test_loop(false);
    host.set_was_publishing_for_test(false);
    let t0 = Instant::now();
    // Mid-net while gated: no frame (publish_allowed false).
    host.tick(t0);
    assert!(host
        .outbound_for_test()
        .take_pending_frame_for_test()
        .is_none());
    assert!(!host.was_publishing_for_test());

    {
        let mut snap = host.publish_snapshot_for_test().write().unwrap();
        snap.publish_allowed = true;
    }
    // Net tick (step 2): resume_catchup must be sticky on the sample, then latch clear.
    host.tick(t0 + Duration::from_millis(16));
    assert_eq!(host.physics_steps_for_test(), 2);
    let sample = host
        .outbound_for_test()
        .take_pending_frame_for_test()
        .expect("net frame");
    assert!(!sample.removes_only);
    assert!(sample.resume_catchup);
    assert!(sample.publish_allowed);
    assert!(host.was_publishing_for_test());
    assert!(!sample.poses.is_empty(), "net-tick must fill poses");
}

#[test]
fn net_tick_acquire_fill_submit() {
    let mut host = test_loop(true);
    let t0 = Instant::now();
    host.tick(t0); // mid-net
    assert!(host
        .outbound_for_test()
        .take_pending_frame_for_test()
        .is_none());
    host.tick(t0 + Duration::from_millis(16)); // net
    let sample = host
        .outbound_for_test()
        .take_pending_frame_for_test()
        .expect("net frame");
    assert!(!sample.removes_only);
    assert!(!sample.resume_catchup);
    assert!(sample.publish_allowed);
    assert!(
        !sample.poses.is_empty(),
        "demo scene must produce mesh/box poses"
    );
}

#[test]
fn s15_host_loop_dual_ast_switch_light_duplicate_and_door() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        apply_duplicate_plan_sparse, export_subtree_prefab, remap_subtree_prefab, ComponentKind,
        ExternalRefPolicy, LogicNodeKind, LogicTargetOp, OpTimestamp, PropValue,
    };

    let mut host = test_loop(true);
    let t0 = Instant::now();
    let door_eid = host
        .physics_for_test()
        .boxes
        .entity_ids
        .first()
        .copied()
        .expect("default box entity for door");
    let door_initial_y = host
        .physics_for_test()
        .wire_entity_pose(door_eid)
        .expect("door pose")
        .y;

    // Build Parent(10) -> Switch(11, Logic 100) + Lamp(12, Light 200 disabled) + DoorSwitch(300 on door_eid).
    let (dup_switch_cid, dup_light_cid) = {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led.store_mut_for_test().seed_node(10, None));
        assert!(led.store_mut_for_test().seed_node(11, Some(10)));
        assert!(led.store_mut_for_test().seed_node(12, Some(10)));
        let _ = led.store_mut_for_test().seed_node(door_eid, None);

        assert!(led
            .apply_attach_component(12, 200, ComponentKind::Light)
            .is_success());
        assert!(led.apply_set_component_enabled(200, false).is_success());

        assert!(led
            .apply_attach_component(11, 100, ComponentKind::Logic)
            .is_success());
        assert!(led
            .apply_set_component_field(
                100,
                edit_field_id::LOGIC_KIND,
                PropValue::U32(LogicNodeKind::Switch as u32),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                100,
                edit_field_id::LOGIC_TARGET_ENTITY,
                PropValue::EntityRef(12),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                100,
                edit_field_id::LOGIC_TARGET_COMPONENT,
                PropValue::ComponentRef(200),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                100,
                edit_field_id::LOGIC_TARGET_OP,
                PropValue::U32(LogicTargetOp::ToggleLight as u32),
            )
            .is_success());

        // Door Switch (300) driving MoveDoorY(+2.5m) on door_eid.
        assert!(led
            .apply_attach_component(door_eid, 300, ComponentKind::Logic)
            .is_success());
        assert!(led
            .apply_set_component_field(
                300,
                edit_field_id::LOGIC_KIND,
                PropValue::U32(LogicNodeKind::Switch as u32),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                300,
                edit_field_id::LOGIC_TARGET_ENTITY,
                PropValue::EntityRef(door_eid),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                300,
                edit_field_id::LOGIC_TARGET_OP,
                PropValue::U32(LogicTargetOp::MoveDoorY as u32),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(300, edit_field_id::LOGIC_VALUE_B, PropValue::F32(2.5))
            .is_success());

        // S11 Duplicate entire subtree(10) inside host LiveEditLedger.
        let prefab = export_subtree_prefab(led.store(), 10).expect("export subtree");
        let mut next_e = 500u32;
        let mut next_c = 5000u64;
        let plan = remap_subtree_prefab(
            &prefab,
            None,
            || {
                let id = next_e;
                next_e += 1;
                Some(id)
            },
            || {
                let id = next_c;
                next_c += 1;
                Some(id)
            },
            ExternalRefPolicy::Keep,
            OpTimestamp::new(led.store().max_lamport() + 1, 1),
        )
        .expect("remap duplicate");
        let dup_sw = plan
            .remap
            .component_map
            .iter()
            .find(|&&(o, _)| o == 100)
            .map(|&(_, n)| n)
            .unwrap();
        let dup_lt = plan
            .remap
            .component_map
            .iter()
            .find(|&&(o, _)| o == 200)
            .map(|&(_, n)| n)
            .unwrap();
        assert!(apply_duplicate_plan_sparse(led.store_mut_for_test(), &plan));
        (dup_sw, dup_lt)
    };

    // Tick 1: kernel initializes switch states; both lights stay OFF.
    host.tick(t0);
    {
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(!led.store().component(200).unwrap().enabled);
        assert!(!led.store().component(dup_light_cid).unwrap().enabled);
    }

    // Pulse ORIGINAL switch (100): ONLY original Light(200) turns ON.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_component_field(100, edit_field_id::LOGIC_PULSE, PropValue::U32(1))
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(16));
    {
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(led.store().component(200).unwrap().enabled);
        assert!(!led.store().component(dup_light_cid).unwrap().enabled);
    }

    // Pulse DUPLICATED switch: duplicated Light turns ON independently.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_component_field(
                dup_switch_cid,
                edit_field_id::LOGIC_PULSE,
                PropValue::U32(1),
            )
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(32));
    {
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(led.store().component(200).unwrap().enabled);
        assert!(led.store().component(dup_light_cid).unwrap().enabled);
    }

    // Pulse ORIGINAL switch again: ONLY original Light turns back OFF; duplicated stays ON.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_component_field(100, edit_field_id::LOGIC_PULSE, PropValue::U32(2))
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(48));
    {
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(!led.store().component(200).unwrap().enabled);
        assert!(led.store().component(dup_light_cid).unwrap().enabled);
    }

    // Pulse Door switch (300): door entity lifts by +2.5m on Y axis.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_component_field(300, edit_field_id::LOGIC_PULSE, PropValue::U32(1))
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(64));
    let opened_y = host
        .physics_for_test()
        .wire_entity_pose(door_eid)
        .expect("door opened pose")
        .y;
    assert!(
        (opened_y - (door_initial_y + 2.5)).abs() < 0.05,
        "door should lift +2.5m: initial={door_initial_y}, opened={opened_y}"
    );
}

/// s-728: Attach patches drain before physics spawn; next tick with empty present must promote.
///
/// Spawns via `physics.spawn_created_node` (not ReadyLiveEdit inbox) so unit tests stay
/// free of Zenoh `LiveCommitPublisher` wiring required by the barrier-accept path.
#[test]
fn s728_host_loop_create_after_attach_promotes_grabbable_box() {
    use alchemy_shared_sim::ComponentKind;

    let mut host = test_loop(true);
    let t0 = Instant::now();
    // Content ids only — demo also has user-root rows above USER_ROOT_ENTITY_FIRST.
    let max_eid = demo_entries_for_test()
        .iter()
        .map(|e| e.entity_id)
        .filter(|&id| id < alchemy_protocol::USER_ROOT_ENTITY_FIRST)
        .max()
        .unwrap_or(0);

    let eid = {
        let mut led = host.live_edit_for_test().lock().unwrap();
        led.prepare_create_node(
            0,
            "Empty",
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
            max_eid,
        )
        .expect("prepare create")
    };

    // Attach while Create still only in SceneStore (physics not spawned).
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_attach_component(eid, 9001, ComponentKind::BoxCollider)
            .is_success());
        assert!(led
            .apply_attach_component(eid, 9002, ComponentKind::Grabbable)
            .is_success());
    }
    // Drain patches with no entity_rows → discard (pre-s-728 stuck forever without resync).
    host.tick(t0);
    assert!(
        !host.physics_for_test().boxes.entity_ids.contains(&eid),
        "must not be in CuboidBoxes before Create spawn"
    );

    host.physics_for_test()
        .spawn_created_node(
            eid,
            0,
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn empty");
    assert!(host
        .physics_for_test()
        .empty_node_entity_ids()
        .contains(&eid));

    // s-728: empties remaining → host_loop resyncs even without fresh SimPatches.
    host.tick(t0 + Duration::from_millis(16));
    let phys = host.physics_for_test();
    assert!(
        !phys.empty_node_entity_ids().contains(&eid),
        "empty must promote after Create+resync"
    );
    let idx = phys
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == eid)
        .expect("promoted into boxes");
    assert!(phys.boxes.grabbable[idx]);
    assert!((phys.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
}

/// s-728 happy path: Create spawn first, then Attach → patch sync (or empty resync) promotes.
#[test]
fn s728_host_loop_create_then_attach_promotes_grabbable_box() {
    use alchemy_shared_sim::ComponentKind;

    let mut host = test_loop(true);
    let t0 = Instant::now();
    let max_eid = demo_entries_for_test()
        .iter()
        .map(|e| e.entity_id)
        .filter(|&id| id < alchemy_protocol::USER_ROOT_ENTITY_FIRST)
        .max()
        .unwrap_or(0);

    let eid = {
        let mut led = host.live_edit_for_test().lock().unwrap();
        led.prepare_create_node(
            0,
            "Empty",
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
            max_eid,
        )
        .expect("prepare create")
    };

    host.physics_for_test()
        .spawn_created_node(
            eid,
            0,
            [1.0, 1.0, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            0,
            0.0,
            alchemy_protocol::primitive_kind::EMPTY,
        )
        .expect("spawn empty");
    host.tick(t0);
    assert!(host
        .physics_for_test()
        .empty_node_entity_ids()
        .contains(&eid));

    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_attach_component(eid, 9101, ComponentKind::BoxCollider)
            .is_success());
        assert!(led
            .apply_attach_component(eid, 9102, ComponentKind::Grabbable)
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(16));
    let phys = host.physics_for_test();
    assert!(!phys.empty_node_entity_ids().contains(&eid));
    let idx = phys
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == eid)
        .expect("promoted into boxes");
    assert!(phys.boxes.grabbable[idx]);
}

#[test]
fn s773_host_loop_syncs_material_and_object_root_without_sim_patch_and_restores_legacy_box() {
    use alchemy_protocol::{edit_field_id, encode_flags, SCENE_FLAG_GRABBABLE, SCENE_FLAG_LOCKED};
    use alchemy_shared_sim::{ComponentKind, PropValue};

    let mut host = test_loop_legacy(true);
    let t0 = Instant::now();
    // Seed legacy DemoScene entries into LiveEditLedger (zero Empty nodes in the room).
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        for entry in &crate::sim::legacy_demo_entries_for_test() {
            assert!(led.note_spawn_entry(entry));
        }
    }
    assert!(host.physics_for_test().empty_node_entity_ids().is_empty());
    host.tick(t0);

    // 1) Attach Material (arena_summary_bit = None -> emits NO SimPatch) to legacy Box 10.
    //    HostLoop::tick must still trigger sync_procedural_box_projection via component_projection_rev.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_attach_component(10, 9801, ComponentKind::Material)
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(16));
    let idx10 = host
        .physics_for_test()
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 10)
        .expect("box 10");
    assert!(
        !host.physics_for_test().boxes.grabbable[idx10],
        "HostLoop must sync Material attach without SimPatch and revoke legacy FLAGS grab"
    );

    // Subsequent legacy FLAGS write cannot re-enable grab on component-authored Box 10.
    assert!(host
        .physics_for_test()
        .queue_live_set_field(
            10,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    host.tick(t0 + Duration::from_millis(32));
    assert!(!host.physics_for_test().boxes.grabbable[idx10]);

    // 2) Detach Material: Box 10 returns to a component-less legacy Box and restores FLAGS-driven
    //    grabbable parity with client (`store.node_flags(10)` still carries SCENE_FLAG_GRABBABLE).
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_field(
                10,
                edit_field_id::FLAGS,
                PropValue::U32(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            )
            .is_success());
        assert!(led.apply_detach_component(9801).is_success());
    }
    host.tick(t0 + Duration::from_millis(48));
    assert!(
        host.physics_for_test().boxes.grabbable[idx10],
        "Detaching last spatial component from legacy Box must restore legacy FLAGS grab parity"
    );

    // 3) Same-tick ObjectRoot attach + pending FLAGS write (mirrors EditBatch[Attach, SetField(FLAGS)]):
    //    component_projection_rev runs sync before step_dt barrier so legacy FLAGS cannot leak grab.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_attach_component(10, 9802, ComponentKind::ObjectRoot)
            .is_success());
    }
    assert!(host
        .physics_for_test()
        .queue_live_set_field(
            10,
            edit_field_id::FLAGS,
            &encode_flags(SCENE_FLAG_GRABBABLE | SCENE_FLAG_LOCKED),
            &[],
        )
        .is_ok());
    host.tick(t0 + Duration::from_millis(64));
    assert!(
        !host.physics_for_test().boxes.grabbable[idx10],
        "Same-tick ObjectRoot attach must run sync before FLAGS barrier"
    );
}

/// s-788: `HostLoop::tick` automatically syncs `RigidBody` Attach / `Mass` / `MotionType`
/// edits into `PhysicsWorld` via `SceneStore::component_projection_rev`.
#[test]
fn s788_host_loop_tick_syncs_rigid_body_attach_mass_and_motion_type() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{ComponentKind, PropValue, RigidBodyMotionType};

    let mut host = test_loop_legacy(true);
    let t0 = Instant::now();
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        for entry in &crate::sim::legacy_demo_entries_for_test() {
            assert!(led.note_spawn_entry(entry));
        }
    }
    host.tick(t0);

    // Attach RigidBody (default Dynamic, mass = 1.0) on Box 10.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_attach_component(10, 9901, ComponentKind::RigidBody)
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(16));
    let (dyn1, im1) = host
        .physics_for_test()
        .row_dynamics_for_test(10)
        .expect("row 10");
    assert!(dyn1 && (im1 - 1.0).abs() < 1e-9);

    // Edit Mass = 4.0 (no SimPatch emitted; driven purely by component_projection_rev).
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_component_field(9901, edit_field_id::RIGID_BODY_MASS, PropValue::F32(4.0))
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(32));
    let (dyn2, im2) = host
        .physics_for_test()
        .row_dynamics_for_test(10)
        .expect("row 10");
    assert!(dyn2 && (im2 - 0.25).abs() < 1e-9);

    // Edit MotionType = Kinematic -> DYNAMIC cleared and inv_mass becomes 0.0.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_component_field(
                9901,
                edit_field_id::RIGID_BODY_MOTION_TYPE,
                PropValue::U32(RigidBodyMotionType::Kinematic.as_u32()),
            )
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(48));
    let (dyn3, im3) = host
        .physics_for_test()
        .row_dynamics_for_test(10)
        .expect("row 10");
    assert!(!dyn3 && im3 == 0.0);
}

/// s-789: `Logic` (`Switch -> MathLerp -> Driver(SetComponentFieldF32)`) rewrites
/// `RigidBody`'s `RIGID_BODY_GRAVITY_SCALE` (`1702`) in `SceneStore`, and `HostLoop::tick`
/// projects the updated `gravity_scale` into `PhysicsWorld` so the box lifts off the floor
/// without requiring any client edit op.
#[test]
fn s789_host_loop_logic_driver_updates_rigid_body_gravity_scale_next_tick() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        ComponentKind, LogicNodeKind, LogicTargetOp, PropValue, RigidBodyMotionType, RigidBodyView,
    };

    let mut host = test_loop_legacy(true);
    let t0 = Instant::now();
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        for entry in &crate::sim::legacy_demo_entries_for_test() {
            assert!(led.note_spawn_entry(entry));
        }
        // Attach RigidBody (9910) on Box 10 (initial default GravityScale = 1.0).
        assert!(led
            .apply_attach_component(10, 9910, ComponentKind::RigidBody)
            .is_success());

        // Logic graph on Box 10:
        //   Switch (9911, initial off -> 0.0; pulsed -> 1.0)
        //   -> MathLerp (9912, a = 1.0, b = -2.0; outputs 1.0 when off, -2.0 when on)
        //   -> Driver (9913, SetComponentFieldF32, target_component = 9910, value_b = 1702)
        for (cid, kind) in [
            (9911u64, LogicNodeKind::Switch),
            (9912, LogicNodeKind::MathLerp),
            (9913, LogicNodeKind::Driver),
        ] {
            assert!(led
                .apply_attach_component(10, cid, ComponentKind::Logic)
                .is_success());
            assert!(led
                .apply_set_component_field(
                    cid,
                    edit_field_id::LOGIC_KIND,
                    PropValue::U32(kind as u32),
                )
                .is_success());
        }
        assert!(led
            .apply_set_component_field(
                9912,
                edit_field_id::LOGIC_SOURCE_COMPONENT,
                PropValue::ComponentRef(9911),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(9912, edit_field_id::LOGIC_VALUE_A, PropValue::F32(1.0))
            .is_success());
        assert!(led
            .apply_set_component_field(9912, edit_field_id::LOGIC_VALUE_B, PropValue::F32(-2.0))
            .is_success());

        assert!(led
            .apply_set_component_field(
                9913,
                edit_field_id::LOGIC_SOURCE_COMPONENT,
                PropValue::ComponentRef(9912),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                9913,
                edit_field_id::LOGIC_TARGET_COMPONENT,
                PropValue::ComponentRef(9910),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                9913,
                edit_field_id::LOGIC_TARGET_OP,
                PropValue::U32(LogicTargetOp::SetComponentFieldF32 as u32),
            )
            .is_success());
        assert!(led
            .apply_set_component_field(
                9913,
                edit_field_id::LOGIC_VALUE_B,
                PropValue::F32(edit_field_id::RIGID_BODY_GRAVITY_SCALE as f32),
            )
            .is_success());
    }

    // Settle on floor under normal gravity (GravityScale = 1.0).
    for step_idx in 0..10u64 {
        host.tick(t0 + Duration::from_millis(16 * step_idx));
    }
    assert_eq!(
        host.physics_for_test().row_dynamics_params_for_test(10),
        Some((1.0, 0.0))
    );
    let idx10 = host
        .physics_for_test()
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == 10)
        .expect("box 10");
    let y_before = host.physics_for_test().box_pose(idx10).0 .1;

    // Pulse Switch (9911) -> Driver emits GravityScale = -2.0 -> same-tick projection wakes & lifts box.
    {
        let mut led = host.live_edit_for_test().lock().unwrap();
        assert!(led
            .apply_set_component_field(9911, edit_field_id::LOGIC_PULSE, PropValue::U32(1))
            .is_success());
    }
    host.tick(t0 + Duration::from_millis(160));
    {
        let led = host.live_edit_for_test().lock().unwrap();
        assert_eq!(
            alchemy_shared_sim::entity_rigid_body_view(led.store(), 10),
            Some(RigidBodyView {
                motion_type: RigidBodyMotionType::Dynamic,
                mass: 1.0,
                gravity_scale: -2.0,
                linear_damping: 0.0,
            })
        );
    }
    assert_eq!(
        host.physics_for_test().row_dynamics_params_for_test(10),
        Some((-2.0, 0.0))
    );
    for step_idx in 11..40u64 {
        host.tick(t0 + Duration::from_millis(16 * step_idx));
    }
    let y_after = host.physics_for_test().box_pose(idx10).0 .1;
    assert!(
        y_after > y_before + 0.25,
        "Logic-driven GravityScale=-2.0 must lift Box 10: before={y_before}, after={y_after}"
    );
}

/// s-1205: grab-correct samples follow Intent target; rejected grabs still carry pose;
/// missing objects set `exists=false`.
#[test]
fn fill_grab_corrects_includes_reject_and_missing_targets() {
    let mut host = test_loop(true);
    let slot_count = host.physics_for_test().user_root_slot_count();
    let box_id = host
        .physics_for_test()
        .boxes
        .entity_ids
        .first()
        .copied()
        .unwrap_or_else(|| panic!("demo scene needs a box"));
    let mut occupied = vec![None; slot_count];
    occupied[0] = Some("alice".into());
    {
        let mut presence = host
            .presence_for_test()
            .lock()
            .unwrap_or_else(|e| panic!("presence lock: {e}"));
        presence.by_slot[0].grab = true;
        presence.by_slot[0].grab_entity_id = box_id;
        presence.by_slot[0].applied_intent_seq = 4;
    }
    let held = host.fill_grab_corrects(&occupied, slot_count);
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].entity_id, box_id);
    assert!(held[0].exists);
    assert_eq!(held[0].acked_intent_seq, 4);

    {
        let mut presence = host
            .presence_for_test()
            .lock()
            .unwrap_or_else(|e| panic!("presence lock: {e}"));
        presence.by_slot[0].grab_entity_id = 9_999;
    }
    let missing = host.fill_grab_corrects(&occupied, slot_count);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].entity_id, 9_999);
    assert!(!missing[0].exists);
}
