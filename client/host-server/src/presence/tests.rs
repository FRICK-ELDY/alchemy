use super::*;
use alchemy_protocol::USER_ROOT_SLOTS_MAX;

#[test]
fn reclaim_stale_frees_slot_for_reuse() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    let slot = p.assign_or_lookup("alice", "j1", t0).expect("assign");
    assert_eq!(slot, 0);
    assert_eq!(p.to_presence_state(1).assignments.len(), 1);
    assert_eq!(p.to_presence_state(1).host_generation, 1);

    let freed = p.reclaim_stale(t0 + Duration::from_secs(2), PRESENCE_SLOT_TTL);
    assert!(freed.is_empty());
    assert!(p.occupied_sub[0].is_some());

    let freed = p.reclaim_stale(t0 + PRESENCE_SLOT_TTL, PRESENCE_SLOT_TTL);
    assert_eq!(
        freed,
        vec![(PhysicsWorld::user_root_entity_id(0), "alice".into())]
    );
    assert!(p.occupied_sub[0].is_none());
    assert_eq!(p.to_presence_state(1).assignments.len(), 0);
    assert!(p.revision >= 2);

    let slot2 = p
        .assign_or_lookup(
            "bob",
            "j2",
            t0 + PRESENCE_SLOT_TTL + Duration::from_millis(1),
        )
        .expect("reuse");
    assert_eq!(slot2, 0);
    assert_eq!(p.to_presence_state(1).assignments[0].sub, "bob".to_string());
}

#[test]
fn same_sub_before_ttl_keeps_slot() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
    assert_eq!(
        p.assign_or_lookup("alice", "j1", t0 + Duration::from_secs(2)),
        Some(0)
    );
    let freed = p.reclaim_stale(
        t0 + Duration::from_secs(2) + Duration::from_secs(2),
        PRESENCE_SLOT_TTL,
    );
    assert!(freed.is_empty());
}

#[test]
fn manifest_join_assist_on_assign_and_jti_rotate_not_same_jti_or_reclaim() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert!(!p.take_manifest_join_assist());
    assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
    assert!(p.take_manifest_join_assist());
    assert!(!p.take_manifest_join_assist());
    assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
    assert!(!p.take_manifest_join_assist());
    assert_eq!(p.assign_or_lookup("alice", "j2", t0), Some(0));
    assert!(p.take_manifest_join_assist());
    let _ = p.reclaim_sub("alice", "leave").expect("leave");
    assert!(!p.take_manifest_join_assist());
    assert!(p.revision >= 2);
}

#[test]
fn presence_join_assist_on_jti_rotate_not_first_assign_or_same_jti() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert!(!p.take_presence_join_assist());
    // First assign bumps revision directly; presence_join_assist is for same-sub jti rotate.
    assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
    assert!(!p.take_presence_join_assist());
    assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
    assert!(!p.take_presence_join_assist());
    assert_eq!(p.assign_or_lookup("alice", "j2", t0), Some(0));
    assert!(p.take_presence_join_assist());
    assert!(!p.take_presence_join_assist());
}

#[test]
fn reclaim_sub_frees_immediately() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
    let entity = p.reclaim_sub("alice", "leave").expect("reclaim");
    assert_eq!(
        entity,
        (PhysicsWorld::user_root_entity_id(0), "alice".into())
    );
    assert!(p.occupied_sub[0].is_none());
    assert_eq!(p.pending_removes, vec![entity.clone()]);
    let drained = p.drain_reclaims(t0, PRESENCE_SLOT_TTL);
    assert_eq!(drained, vec![entity]);
    assert!(p.pending_removes.is_empty());
    assert_eq!(p.assign_or_lookup("bob", "j2", t0), Some(0));
}

#[test]
fn schedule_liveliness_requires_matching_jti() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "jti-real", t0), Some(0));
    p.last_input[0] = Some(t0 - PRESENCE_SLOT_TTL - Duration::from_millis(1));

    assert!(!p.schedule_liveliness_reclaim("alice", "jti-fake", t0));
    assert!(p.occupied_sub[0].is_some());
    assert!(p.pending_liveliness[0].is_none());

    assert!(p.schedule_liveliness_reclaim("alice", "jti-real", t0));
    assert!(p.occupied_sub[0].is_some());
    assert!(p.pending_liveliness[0].is_some());

    let early = p.confirm_liveliness_reclaims(t0 + Duration::from_millis(100));
    assert!(early.is_empty());
    assert!(p.occupied_sub[0].is_some());

    let freed = p.confirm_liveliness_reclaims(t0 + LIVELINESS_RECLAIM_GRACE);
    assert_eq!(
        freed,
        vec![(PhysicsWorld::user_root_entity_id(0), "alice".into())]
    );
    assert!(p.occupied_sub[0].is_none());
}

#[test]
fn schedule_liveliness_ignores_unknown_sub() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    assert!(!p.schedule_liveliness_reclaim("nobody", "jti", Instant::now()));
}

#[test]
fn narrowed_slot_count_rejects_overflow() {
    let mut p = PresenceIntents::with_slots(2);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
    assert_eq!(p.assign_or_lookup("bob", "j2", t0), Some(1));
    assert_eq!(p.assign_or_lookup("carol", "j3", t0), None);
    assert_eq!(p.slot_count(), 2);
    assert!(p.occupied_sub[2].is_none());
    assert!(p.occupied_sub[3].is_none());
}

#[test]
fn refresh_intent_cancels_pending_liveliness_delete() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "jti-old", t0), Some(0));
    p.last_input[0] = Some(t0 - PRESENCE_SLOT_TTL - Duration::from_millis(1));
    assert!(p.schedule_liveliness_reclaim("alice", "jti-old", t0));

    assert_eq!(
        p.assign_or_lookup("alice", "jti-new", t0 + Duration::from_millis(50)),
        Some(0)
    );
    assert!(
        p.pending_liveliness[0].is_none(),
        "pending Delete must clear on jti rotate"
    );

    let freed = p.confirm_liveliness_reclaims(t0 + LIVELINESS_RECLAIM_GRACE);
    assert!(freed.is_empty());
    assert_eq!(p.occupied_sub[0].as_deref(), Some("alice"));
    assert_eq!(p.session_jti[0].as_deref(), Some("jti-new"));
}

#[test]
fn liveliness_put_cancels_same_jti_pending_delete() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "jti-real", t0), Some(0));
    p.last_input[0] = Some(t0 - PRESENCE_SLOT_TTL - Duration::from_millis(1));
    assert!(p.schedule_liveliness_reclaim("alice", "jti-real", t0));
    assert!(p.cancel_liveliness_reclaim_on_put("alice", "jti-real"));
    assert!(p.pending_liveliness[0].is_none());
    let freed = p.confirm_liveliness_reclaims(t0 + LIVELINESS_RECLAIM_GRACE);
    assert!(freed.is_empty());
    assert_eq!(p.occupied_sub[0].as_deref(), Some("alice"));
}

#[test]
fn liveliness_delete_ignored_while_intent_fresh() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "jti-real", t0), Some(0));
    assert!(!p.schedule_liveliness_reclaim("alice", "jti-real", t0));
    assert!(p.pending_liveliness[0].is_none());
    assert!(p.occupied_sub[0].is_some());
}

#[test]
fn session_pub_fans_out_via_presence_state_and_clears_on_reclaim() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    let slot = p.assign_or_lookup("alice", "j1", t0).expect("assign");
    assert!(p.to_presence_state(1).assignments[0].session_pub.is_empty());

    let rev = p.revision;
    p.record_session_pub(slot, &[7u8; 32]);
    assert!(p.revision > rev, "announce must bump revision");
    assert_eq!(
        p.to_presence_state(1).assignments[0].session_pub,
        vec![7u8; 32]
    );

    // Same key again: no revision churn.
    let rev = p.revision;
    p.record_session_pub(slot, &[7u8; 32]);
    assert_eq!(p.revision, rev);

    let _ = p.reclaim_sub("alice", "leave").expect("reclaim");
    let slot = p.assign_or_lookup("bob", "j2", t0).expect("reuse");
    assert!(
        p.to_presence_state(1).assignments[0].session_pub.is_empty(),
        "reclaimed slot must not leak the previous session_pub"
    );
    assert_eq!(slot, 0);
}

#[test]
fn session_pub_rotate_replaces_stale_key_and_rejects_bad_len() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    let slot = p.assign_or_lookup("alice", "j1", t0).expect("assign");
    p.record_session_pub(slot, &[1u8; 32]);
    let rev = p.revision;

    // Rotate (bind) and later steady Intents carry the new key: stale key must not linger.
    p.record_session_pub(slot, &[2u8; 32]);
    assert!(p.revision > rev);
    assert_eq!(
        p.to_presence_state(1).assignments[0].session_pub,
        vec![2u8; 32]
    );
    let rev = p.revision;
    p.record_session_pub(slot, &[2u8; 32]);
    assert_eq!(
        p.revision, rev,
        "steady Intent with same key must not churn"
    );

    // Wrong length / free slot are ignored.
    p.record_session_pub(slot, &[3u8; 31]);
    p.record_session_pub(1, &[3u8; 32]);
    assert_eq!(p.revision, rev);
}

#[test]
fn liveliness_delete_cancelled_if_intent_arrives_during_grace() {
    let mut p = PresenceIntents::with_slots(USER_ROOT_SLOTS_MAX);
    let t0 = Instant::now();
    assert_eq!(p.assign_or_lookup("alice", "jti-real", t0), Some(0));
    p.last_input[0] = Some(t0 - PRESENCE_SLOT_TTL - Duration::from_millis(1));
    assert!(p.schedule_liveliness_reclaim("alice", "jti-real", t0));
    assert_eq!(
        p.assign_or_lookup("alice", "jti-real", t0 + Duration::from_millis(100)),
        Some(0)
    );
    let freed = p.confirm_liveliness_reclaims(t0 + LIVELINESS_RECLAIM_GRACE);
    assert!(freed.is_empty());
    assert_eq!(p.occupied_sub[0].as_deref(), Some("alice"));
}
