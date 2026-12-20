use super::hold::{
    OwnedPrediction, PredictionPose, DEFAULT_BLEND_ALPHA, DEFAULT_BLEND_THRESHOLD_M,
    DEFAULT_KEEP_THRESHOLD_M, DEFAULT_STALE_ACK_MAX_FRAMES,
};
use super::reconcile::{grab_accepted_by_holder, grab_accepted_heuristic, reconcile_owned};
use super::ReconcileMode;

#[test]
fn grab_reject_snaps_to_authority() {
    let pred = PredictionPose::xyz(1.0, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
    let (out, mode) = reconcile_owned(
        pred,
        auth,
        false,
        DEFAULT_KEEP_THRESHOLD_M,
        DEFAULT_BLEND_THRESHOLD_M,
        DEFAULT_BLEND_ALPHA,
    );
    assert_eq!(mode, ReconcileMode::Snap);
    assert!((out.x - 0.0).abs() < 1e-5);
}

#[test]
fn keep_holds_within_threshold_under_jitter() {
    let pred = PredictionPose::xyz(0.02, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
    let (out, mode) = reconcile_owned(
        pred,
        auth,
        true,
        DEFAULT_KEEP_THRESHOLD_M,
        DEFAULT_BLEND_THRESHOLD_M,
        DEFAULT_BLEND_ALPHA,
    );
    assert_eq!(mode, ReconcileMode::Keep);
    assert!((out.x - 0.02).abs() < 1e-5);
    assert!(out.distance_xyz(pred) <= DEFAULT_KEEP_THRESHOLD_M);
}

#[test]
fn large_error_snaps_when_accepted_flag_true() {
    let pred = PredictionPose::xyz(2.0, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
    let (_, mode) = reconcile_owned(
        pred,
        auth,
        true,
        DEFAULT_KEEP_THRESHOLD_M,
        DEFAULT_BLEND_THRESHOLD_M,
        DEFAULT_BLEND_ALPHA,
    );
    assert_eq!(mode, ReconcileMode::Snap);
}

#[test]
fn blend_pulls_toward_authority() {
    let pred = PredictionPose::xyz(0.2, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
    let (out, mode) = reconcile_owned(
        pred,
        auth,
        true,
        DEFAULT_KEEP_THRESHOLD_M,
        DEFAULT_BLEND_THRESHOLD_M,
        DEFAULT_BLEND_ALPHA,
    );
    assert_eq!(mode, ReconcileMode::Blend);
    assert!(out.x < pred.x && out.x > auth.x);
}

#[test]
fn predict_does_not_reconcile_away_from_hand() {
    let mut owned = OwnedPrediction::new();
    owned.begin_held(42, PredictionPose::xyz(1.0, 2.0, 3.0));
    owned.predict_held(42, PredictionPose::xyz(1.0, 2.0, 3.0));
    assert_eq!(owned.display_override(42).unwrap().x, 1.0);
}

#[test]
fn held_scale_preview_sets_for_active_hold_and_optional_release_stash() {
    let mut owned = OwnedPrediction::new();
    assert!(!owned.set_held_scale(42, [2.0, 2.0, 2.0]));
    assert!(owned.begin_held(42, PredictionPose::xyz(1.0, 2.0, 3.0)));
    assert!(owned.set_held_scale(42, [2.0, 2.0, 2.0]));
    assert_eq!(owned.held_scale_for(42), Some([2.0, 2.0, 2.0]));
    assert_eq!(owned.held_scale_for(99), None);
    assert!(!owned.set_held_scale(99, [3.0, 3.0, 3.0]));
    assert!(!owned.set_held_scale(42, [f32::NAN, 1.0, 1.0]));
    // Cancel / unconfirmed release: no sticky.
    owned.set_held(None);
    assert_eq!(owned.held_scale_for(42), None);
    // Confirmed Scale Commit path stashes explicitly.
    assert!(owned.begin_held(42, PredictionPose::xyz(1.0, 2.0, 3.0)));
    assert!(owned.set_held_scale(42, [2.0, 2.0, 2.0]));
    owned.stash_released_scale(42, [2.0, 2.0, 2.0]);
    owned.set_held(None);
    assert_eq!(owned.held_scale_for(42), Some([2.0, 2.0, 2.0]));
    owned.clear_released_scale();
    assert_eq!(owned.held_scale_for(42), None);
}

#[test]
fn predict_held_does_not_resurrect_after_reject() {
    let mut owned = OwnedPrediction::new();
    owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    owned.reject_grace_frames = 0;
    let _ = owned.reconcile_held(PredictionPose::xyz(0.0, 0.0, 0.0));
    assert!(owned.has_pending_reject());
    owned.predict_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    owned.set_held(Some(42));
    assert!(owned.held_entity.is_none());
    assert!(owned.has_pending_reject());
    assert!(owned.take_grab_rejected());
    owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    assert_eq!(owned.held_entity, Some(42));
}

#[test]
fn set_held_none_does_not_clear_reject_flag() {
    let mut owned = OwnedPrediction::new();
    owned.begin_held(7, PredictionPose::xyz(0.0, 0.0, 0.0));
    owned.force_reject();
    owned.set_held(None);
    assert!(owned.has_pending_reject());
}

#[test]
fn grace_keeps_hand_prediction_when_auth_still_far() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 2;
    owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    let far = PredictionPose::xyz(0.0, 0.0, 0.0);
    let (out, mode) = owned.reconcile_held(far).unwrap();
    assert_eq!(mode, ReconcileMode::Keep);
    assert!((out.x - 1.0).abs() < 1e-5);
    assert!(!owned.take_grab_rejected());
    assert_eq!(owned.held_entity, Some(42));
}

#[test]
fn after_grace_far_authority_is_reject() {
    let mut owned = OwnedPrediction::new();
    // grace=1 → frame 1 optimistic; frame 2 (held_auth_frames=2 > 1) may reject.
    owned.reject_grace_frames = 1;
    owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    let _ = owned.reconcile_held(PredictionPose::xyz(0.0, 0.0, 0.0));
    owned.predict_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    let (_, mode) = owned
        .reconcile_held(PredictionPose::xyz(0.0, 0.0, 0.0))
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
    assert!(owned.held_entity.is_none());
    assert!(owned.display_override(42).is_none());
}

#[test]
fn after_grace_near_authority_keeps() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 1;
    owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    let _ = owned.reconcile_held(PredictionPose::xyz(1.0, 0.0, 0.0));
    owned.predict_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    let (out, mode) = owned
        .reconcile_held(PredictionPose::xyz(1.02, 0.0, 0.0))
        .unwrap();
    assert_eq!(mode, ReconcileMode::Keep);
    assert!((out.x - 1.0).abs() < 1e-5);
    assert!(!owned.take_grab_rejected());
}

#[test]
fn missing_authority_force_rejects() {
    let mut owned = OwnedPrediction::new();
    assert!(owned.begin_held(9, PredictionPose::xyz(1.0, 0.0, 0.0)));
    owned.force_reject();
    assert!(owned.take_grab_rejected());
    assert!(owned.held_entity.is_none());
}

#[test]
fn begin_held_fails_while_rejected() {
    let mut owned = OwnedPrediction::new();
    assert!(owned.begin_held(1, PredictionPose::xyz(0.0, 0.0, 0.0)));
    owned.force_reject();
    assert!(!owned.begin_held(2, PredictionPose::xyz(1.0, 0.0, 0.0)));
    assert!(owned.held_entity.is_none());
    assert!(owned.has_pending_reject());
}

#[test]
fn heuristic_optimistic_during_grace() {
    let pred = PredictionPose::xyz(1.0, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);
    assert!(grab_accepted_heuristic(
        1,
        2,
        pred,
        auth,
        DEFAULT_BLEND_THRESHOLD_M
    ));
    assert!(!grab_accepted_heuristic(
        3,
        2,
        pred,
        auth,
        DEFAULT_BLEND_THRESHOLD_M
    ));
}

#[test]
fn holder_confirmed_keeps_during_fast_swing_far_from_authority() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 1;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    owned.begin_held(42, PredictionPose::xyz(3.5, 1.0, -2.0));
    // Even past grace with > 3m lag (fast mouse swing), wire holder == mine stays Keep.
    for tick in 1..=5 {
        owned.predict_held(42, PredictionPose::xyz(3.5, 1.0, -2.0));
        let (out, mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(mine),
                Some(mine),
                Some(tick),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Keep);
        assert!((out.x - 3.5).abs() < 1e-5);
        assert!(!owned.has_pending_reject());
        assert_eq!(owned.held_entity, Some(42));
    }
}

#[test]
fn holder_other_player_rejects_immediately_even_during_grace() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 6;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    let other = alchemy_protocol::entity_holder_from_slot(1);
    owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0));
    let (out, mode) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(1.0, 0.0, 0.0),
            Some(other),
            Some(mine),
            Some(1),
        )
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!((out.x - 1.0).abs() < 1e-5);
    assert!(owned.take_grab_rejected());
    assert!(owned.held_entity.is_none());
}

#[test]
fn holder_none_after_host_confirmed_rejects_immediately() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 6;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    // Frame 1: host confirms hold.
    let (_, mode1) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(mine),
            Some(mine),
            Some(1),
        )
        .unwrap();
    assert_eq!(mode1, ReconcileMode::Keep);
    // Frame 2 (still inside grace=6): host clears holder -> immediate Snap/reject.
    owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    let (_, mode2) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(2),
        )
        .unwrap();
    assert_eq!(mode2, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
    assert!(owned.held_entity.is_none());
}

#[test]
fn holder_none_before_confirm_respects_grace_then_rejects() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 2;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    // Frames 1..=2: waiting for host ack -> optimistic Keep.
    for tick in 1..=2 {
        owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
        let (_, mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(tick),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Keep);
        assert!(!owned.has_pending_reject());
    }
    // Frame 3 (> grace): still NONE -> reject Snap.
    owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    let (_, mode) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(3),
        )
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
    assert!(owned.held_entity.is_none());
}

#[test]
fn holder_unavailable_falls_back_to_distance_heuristic() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 1;
    owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    // Frame 1: grace keeps even when local_holder is None.
    let (_, mode1) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::entity_holder_from_slot(0)),
            None,
            Some(1),
        )
        .unwrap();
    assert_eq!(mode1, ReconcileMode::Keep);
    // Frame 2: past grace and far -> fallback heuristic rejects.
    owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    let (_, mode2) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::entity_holder_from_slot(0)),
            None,
            Some(2),
        )
        .unwrap();
    assert_eq!(mode2, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn same_tick_multi_cell_reconcile_consumes_only_one_grace_frame() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 2;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    owned.begin_held(42, PredictionPose::xyz(0.0, 0.0, 0.0));
    // 10 cell frames on the same net tick (e.g. Moore 3x3x3 cell merge) count as 1 tick.
    for _ in 0..10 {
        let (_, mode) = owned
            .reconcile_held_with_holder(
                PredictionPose::xyz(0.0, 0.0, 0.0),
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(100),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Keep);
        assert!(!owned.has_pending_reject());
    }
    assert_eq!(owned.held_auth_frames, 1);
    // Tick 101 still inside grace (count=2); tick 102 exceeds grace -> Snap.
    let (_, mode_101) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(101),
        )
        .unwrap();
    assert_eq!(mode_101, ReconcileMode::Keep);
    assert_eq!(owned.held_auth_frames, 2);
    let (_, mode_102) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(102),
        )
        .unwrap();
    assert_eq!(mode_102, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn same_tick_multi_cell_reconcile_does_not_reapply_blend() {
    let mut owned = OwnedPrediction::new();
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    // err = 0.2m is inside (keep_threshold_m, blend_threshold_m].
    owned.begin_held(42, PredictionPose::xyz(0.2, 0.0, 0.0));
    let (first_out, first_mode) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(mine),
            Some(mine),
            Some(50),
        )
        .unwrap();
    assert_eq!(first_mode, ReconcileMode::Blend);
    // Same net tick arriving from another cell must Keep instead of compounding Blend.
    let (second_out, second_mode) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(mine),
            Some(mine),
            Some(50),
        )
        .unwrap();
    assert_eq!(second_mode, ReconcileMode::Keep);
    assert!((second_out.x - first_out.x).abs() < 1e-6);
}

#[test]
fn invalid_local_holder_zero_or_oob_never_fails_open() {
    let oob_holder = alchemy_protocol::USER_ROOT_SLOTS_MAX as u32 + 1;
    assert!(!grab_accepted_by_holder(
        alchemy_protocol::ENTITY_HOLDER_NONE,
        alchemy_protocol::ENTITY_HOLDER_NONE,
        false,
        1,
        6
    ));
    assert!(!grab_accepted_by_holder(
        oob_holder, oob_holder, false, 1, 6
    ));

    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 6;
    owned.begin_held(42, PredictionPose::xyz(0.0, 0.0, 0.0));
    let (_, mode) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(1),
        )
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn wire_holder_none_with_local_holder_falls_back_to_distance_heuristic() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 1;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    owned.begin_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    let (_, mode1) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            None,
            Some(mine),
            Some(1),
        )
        .unwrap();
    assert_eq!(mode1, ReconcileMode::Keep);
    owned.predict_held(42, PredictionPose::xyz(2.0, 0.0, 0.0));
    let (_, mode2) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            None,
            Some(mine),
            Some(2),
        )
        .unwrap();
    assert_eq!(mode2, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn reject_grace_frames_zero_rejects_unconfirmed_none_immediately() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 0;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    owned.begin_held(42, PredictionPose::xyz(0.0, 0.0, 0.0));
    let (_, mode) = owned
        .reconcile_held_with_holder(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(1),
        )
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn regrab_ignores_stale_ack_confirm_and_stale_release_none() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 2;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    let pred = PredictionPose::xyz(3.0, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

    // Fresh re-grab after release (seq 10 was release; seq 11 is the new grab).
    assert!(owned.begin_held(42, pred));
    owned.note_grab_intent_seq(42, 11);

    // Stale frame (acked=9) still shows wire_holder == mine from the previous grab.
    // Must NOT set held_host_confirmed or advance grace.
    let (_, m1) = owned
        .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(100), Some(9))
        .unwrap();
    assert_eq!(m1, ReconcileMode::Keep);
    assert_eq!(owned.held_auth_frames, 0);

    // Stale release frame (acked=10) shows NONE. Because acked < 11, must NOT Snap.
    let (_, m2) = owned
        .reconcile_held_with_holder_and_ack(
            auth,
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(101),
            Some(10),
        )
        .unwrap();
    assert_eq!(m2, ReconcileMode::Keep);
    assert!(!owned.has_pending_reject());
    assert_eq!(owned.held_auth_frames, 0);

    // Fresh frame (acked=11) confirms our new grab.
    let (_, m3) = owned
        .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(102), Some(11))
        .unwrap();
    assert_eq!(m3, ReconcileMode::Keep);
    assert_eq!(owned.held_auth_frames, 1);

    // Subsequent host release (acked=12, NONE) after confirmation Snaps immediately.
    let (_, m4) = owned
        .reconcile_held_with_holder_and_ack(
            auth,
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(103),
            Some(12),
        )
        .unwrap();
    assert_eq!(m4, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn stale_ack_still_snaps_immediately_when_another_slot_holds_entity() {
    let mut owned = OwnedPrediction::new();
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    let other = alchemy_protocol::entity_holder_from_slot(1);
    assert!(owned.begin_held(42, PredictionPose::xyz(1.0, 0.0, 0.0)));
    owned.note_grab_intent_seq(42, 11);

    let (_, mode) = owned
        .reconcile_held_with_holder_and_ack(
            PredictionPose::xyz(0.0, 0.0, 0.0),
            Some(other),
            Some(mine),
            Some(100),
            Some(9),
        )
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn begin_held_with_min_seq_blocks_stale_frames_before_first_input_publish() {
    let mut owned = OwnedPrediction::new();
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    let pred = PredictionPose::xyz(3.0, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

    // Immediate min_seq floor (= last_intent_seq + 1 = 11) before input thread publishes.
    assert!(owned.begin_held_with_min_seq(42, pred, Some(11)));
    // note_grab_intent_seq with 0, wrong entity, or below-floor stale seq must be ignored.
    owned.note_grab_intent_seq(42, 0);
    owned.note_grab_intent_seq(99, 20);
    owned.note_grab_intent_seq(42, 10);

    // Stale frame (acked=10, NONE) arrives before input publish -> ignored (Keep).
    let (_, m1) = owned
        .reconcile_held_with_holder_and_ack(
            auth,
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(100),
            Some(10),
        )
        .unwrap();
    assert_eq!(m1, ReconcileMode::Keep);
    assert_eq!(owned.held_auth_frames, 0);

    // First real Grab Intent publishes at seq=12 (e.g. a non-grab Intent took seq=11),
    // raising the floor from 11 to 12; a subsequent seq=20 must not overwrite it.
    owned.note_grab_intent_seq(42, 12);
    owned.note_grab_intent_seq(42, 20);
    let (_, m1b) = owned
        .reconcile_held_with_holder_and_ack(
            auth,
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(101),
            Some(11),
        )
        .unwrap();
    assert_eq!(m1b, ReconcileMode::Keep);
    assert_eq!(owned.held_auth_frames, 0);

    // Missing acked_intent_seq (None, e.g. fallback without Room ack) runs normal holder check.
    let (_, m2) = owned
        .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(102), None)
        .unwrap();
    assert_eq!(m2, ReconcileMode::Keep);
    assert_eq!(owned.held_auth_frames, 1);
}

#[test]
fn stale_ack_cap_falls_through_to_normal_holder_reconcile() {
    let mut owned = OwnedPrediction::new();
    owned.reject_grace_frames = 0;
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    let pred = PredictionPose::xyz(3.0, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

    assert!(owned.begin_held_with_min_seq(42, pred, Some(10)));
    for tick in 1..=u64::from(DEFAULT_STALE_ACK_MAX_FRAMES) {
        let (_, mode) = owned
            .reconcile_held_with_holder_and_ack(
                auth,
                Some(alchemy_protocol::ENTITY_HOLDER_NONE),
                Some(mine),
                Some(tick),
                Some(9),
            )
            .unwrap();
        assert_eq!(mode, ReconcileMode::Keep);
    }
    // Once the stale-ack cap is exhausted, normal holder reconcile runs and Snaps.
    let (_, mode) = owned
        .reconcile_held_with_holder_and_ack(
            auth,
            Some(alchemy_protocol::ENTITY_HOLDER_NONE),
            Some(mine),
            Some(u64::from(DEFAULT_STALE_ACK_MAX_FRAMES) + 1),
            Some(9),
        )
        .unwrap();
    assert_eq!(mode, ReconcileMode::Snap);
    assert!(owned.take_grab_rejected());
}

#[test]
fn same_tick_cell_stale_ack_does_not_suppress_room_fresh_ack() {
    let mut owned = OwnedPrediction::new();
    let mine = alchemy_protocol::entity_holder_from_slot(0);
    let pred = PredictionPose::xyz(0.2, 0.0, 0.0);
    let auth = PredictionPose::xyz(0.0, 0.0, 0.0);

    assert!(owned.begin_held_with_min_seq(42, pred, Some(10)));
    owned.note_grab_intent_seq(42, 10);

    // Cell frame (same tick 50) arrives with cached stale ack=9 -> Keep, does not set last_reconciled_tick.
    let (_, cell_mode) = owned
        .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(50), Some(9))
        .unwrap();
    assert_eq!(cell_mode, ReconcileMode::Keep);
    assert_eq!(owned.held_auth_frames, 0);

    // Room frame (same tick 50) arrives with fresh ack=10 -> must advance held_auth_frames & Blend.
    let (_, room_mode) = owned
        .reconcile_held_with_holder_and_ack(auth, Some(mine), Some(mine), Some(50), Some(10))
        .unwrap();
    assert_eq!(room_mode, ReconcileMode::Blend);
    assert_eq!(owned.held_auth_frames, 1);
    assert!(owned.is_host_confirmed_for(42));
}
