//! Tests for target change invalidation, late-response discard across all 6 lifecycle
//! boundaries, consent revocation / process reaping, and non-blocking stop resilience (s-998).

use std::time::{Duration, Instant};

use alchemy_shared_sim::scene_store::{ComponentKind, CrdtOp};

use super::*;

fn mock_explain_ok(request_id: &str) -> AiTransportEvent {
    AiTransportEvent::Response(AiServerResponse::ExplainOk {
        request_id: request_id.to_string(),
        candidate_id: "missing_rigid_body".to_string(),
        mock: true,
        slow: true,
        summary: "No active RigidBody was observed on the box or its parent.".to_string(),
        checks: vec!["Inspect whether a RigidBody component is attached to this box.".to_string()],
    })
}

struct InFlightFixture {
    ctrl: AiConsentController,
    state: Arc<Mutex<RecordedTransportState>>,
    store: alchemy_shared_sim::scene_store::SceneStore,
    box_id: u32,
    sibling_id: u32,
    req_id: String,
}

fn setup_in_flight_controller() -> Result<InFlightFixture, String> {
    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();
    let (store, box_id, sibling_id) = make_test_box_scene(true, false, false)?;

    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    ctrl.set_user_consent(true)
        .map_err(|e| format!("consent: {e:?}"))?;
    ctrl.update_selection(Some(box_id), self_provenance());
    ctrl.prepare_confirmation(&store, QuestionId::SlowMockExplain)
        .map_err(|e| format!("prepare: {e:?}"))?;
    let req_id = ctrl
        .confirm_and_send(&store)
        .map_err(|e| format!("send: {e:?}"))?;
    Ok(InFlightFixture {
        ctrl,
        state,
        store,
        box_id,
        sibling_id,
        req_id,
    })
}

#[test]
fn target_change_after_confirmation_blocks_send_and_requires_new_preview() -> Result<(), String> {
    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();
    let (mut store, box_id, _) = make_test_box_scene(true, false, false)?;

    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    ctrl.set_user_consent(true)
        .map_err(|e| format!("consent: {e:?}"))?;
    ctrl.update_selection(Some(box_id), self_provenance());
    ctrl.prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .map_err(|e| format!("prepare: {e:?}"))?;

    // Mutate the box (attach RigidBody) after confirmation preview, before send.
    apply_op(
        &mut store,
        CrdtOp::AttachComponent {
            ts: ts(99),
            component_id: 999,
            owner: box_id,
            kind: ComponentKind::RigidBody,
        },
    )?;

    assert_eq!(
        ctrl.confirm_and_send(&store),
        Err(AiConsentStatus::TargetChangedNeedsReconfirm)
    );
    assert!(ctrl.pending_confirmation().is_none());
    let st = state.lock().map_err(|_| "lock".to_string())?;
    assert_eq!(st.spawn_count, 0);
    assert!(st.sent_explain_frames.is_empty());
    Ok(())
}

#[test]
fn late_response_discarded_on_selection_a_b_a() -> Result<(), String> {
    let InFlightFixture {
        mut ctrl,
        state,
        store,
        box_id: box_a,
        sibling_id: box_b,
        req_id,
    } = setup_in_flight_controller()?;

    // Selection A -> B -> A while request for A is still in flight.
    ctrl.update_selection(Some(box_b), self_provenance());
    ctrl.update_selection(Some(box_a), self_provenance());

    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(mock_explain_ok(&req_id));
    let changed = ctrl.poll_events(Some(&store));
    assert!(!changed);
    assert!(ctrl.last_response().is_none());
    Ok(())
}

#[test]
fn late_response_discarded_on_subject_mutation() -> Result<(), String> {
    let InFlightFixture {
        mut ctrl,
        state,
        mut store,
        box_id,
        req_id,
        ..
    } = setup_in_flight_controller()?;

    // Mutate box while request is in flight.
    apply_op(
        &mut store,
        CrdtOp::AttachComponent {
            ts: ts(120),
            component_id: 888,
            owner: box_id,
            kind: ComponentKind::RigidBody,
        },
    )?;

    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(mock_explain_ok(&req_id));
    let changed = ctrl.poll_events(Some(&store));
    assert!(changed);
    assert!(ctrl.last_response().is_none());
    assert!(!ctrl.is_in_flight());
    assert_eq!(ctrl.status(), &AiConsentStatus::TargetChangedNeedsReconfirm);
    Ok(())
}

#[test]
fn permission_lapse_in_room_revokes_consent_and_blocks_silent_reactivation() -> Result<(), String> {
    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();
    let (store, box_id, _) = make_test_box_scene(true, false, false)?;

    ctrl.update_trusted_context(
        ctx.clone(),
        op_perm.clone(),
        owner_perm.clone(),
        room_excl.clone(),
    );
    ctrl.set_user_consent(true)
        .map_err(|e| format!("consent: {e:?}"))?;
    ctrl.update_selection(Some(box_id), self_provenance());

    // Operator revokes AI permission while staying in the same room.
    ctrl.update_trusted_context(
        ctx.clone(),
        OperatorAiPermission::Denied,
        owner_perm.clone(),
        room_excl.clone(),
    );
    assert!(!ctrl.user_consent().is_granted());
    assert_eq!(
        ctrl.status(),
        &AiConsentStatus::Denied(AiEligibilityDenyReason::OperatorPermissionDenied)
    );

    // Operator re-enables permission later: consent must remain OFF until user explicitly re-grants,
    // while stale Denied status clears back to Disabled.
    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    assert!(!ctrl.user_consent().is_granted());
    assert_eq!(ctrl.status(), &AiConsentStatus::Disabled);
    assert!(ctrl
        .prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .is_err());
    assert_eq!(state.lock().map_err(|_| "lock".to_string())?.spawn_count, 0);
    Ok(())
}

#[test]
fn late_response_discarded_on_consent_revoke_and_regrant() -> Result<(), String> {
    let InFlightFixture {
        mut ctrl,
        state,
        store,
        req_id,
        ..
    } = setup_in_flight_controller()?;

    ctrl.set_user_consent(false)
        .map_err(|e| format!("revoke: {e:?}"))?;
    ctrl.set_user_consent(true)
        .map_err(|e| format!("regrant: {e:?}"))?;

    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(mock_explain_ok(&req_id));
    let changed = ctrl.poll_events(Some(&store));
    assert!(!changed);
    assert!(ctrl.last_response().is_none());
    Ok(())
}

#[test]
fn late_response_discarded_on_room_leave_and_reenter() -> Result<(), String> {
    let InFlightFixture {
        mut ctrl,
        state,
        store,
        req_id,
        ..
    } = setup_in_flight_controller()?;
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();

    ctrl.on_room_boundary();
    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    ctrl.set_user_consent(true)
        .map_err(|e| format!("regrant: {e:?}"))?;

    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(mock_explain_ok(&req_id));
    let changed = ctrl.poll_events(Some(&store));
    assert!(!changed);
    assert!(ctrl.last_response().is_none());
    Ok(())
}

#[test]
fn late_response_discarded_on_operator_and_member_switch() -> Result<(), String> {
    // Operator switch:
    {
        let InFlightFixture {
            mut ctrl,
            state,
            store,
            req_id,
            ..
        } = setup_in_flight_controller()?;
        ctrl.on_operator_switch();
        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(mock_explain_ok(&req_id));
        assert!(!ctrl.poll_events(Some(&store)));
        assert!(ctrl.last_response().is_none());
    }

    // Member switch:
    {
        let InFlightFixture {
            mut ctrl,
            state,
            store,
            req_id,
            ..
        } = setup_in_flight_controller()?;
        ctrl.on_member_switch();
        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(mock_explain_ok(&req_id));
        assert!(!ctrl.poll_events(Some(&store)));
        assert!(ctrl.last_response().is_none());
    }

    Ok(())
}

#[test]
fn valid_response_accepted_when_all_epochs_and_subject_unchanged() -> Result<(), String> {
    let InFlightFixture {
        mut ctrl,
        state,
        store,
        req_id,
        ..
    } = setup_in_flight_controller()?;
    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(mock_explain_ok(&req_id));
    assert!(ctrl.poll_events(Some(&store)));
    let resp = ctrl
        .last_response()
        .ok_or_else(|| "expected accepted response".to_string())?;
    assert_eq!(resp.candidate_id, "missing_rigid_body");
    assert!(resp.mock);
    assert_eq!(ctrl.status(), &AiConsentStatus::Completed);
    Ok(())
}

#[test]
fn protocol_error_without_request_id_clears_in_flight_and_never_stalls() -> Result<(), String> {
    let InFlightFixture {
        mut ctrl,
        state,
        store,
        ..
    } = setup_in_flight_controller()?;

    // Preparing or re-sending while in-flight must NOT overwrite `InFlight` status.
    assert_eq!(
        ctrl.prepare_confirmation(&store, QuestionId::WhyBoxNotFalling),
        Err(AiConsentStatus::InFlight)
    );
    assert_eq!(ctrl.status(), &AiConsentStatus::InFlight);
    assert_eq!(
        ctrl.confirm_and_send(&store),
        Err(AiConsentStatus::InFlight)
    );
    assert_eq!(ctrl.status(), &AiConsentStatus::InFlight);

    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(AiTransportEvent::Response(AiServerResponse::Error {
            request_id: None,
            code: "invalid_json".into(),
            message: "malformed frame".into(),
        }));
    assert!(ctrl.poll_events(Some(&store)));
    assert!(!ctrl.is_in_flight());
    assert!(matches!(ctrl.status(), AiConsentStatus::Error(_)));
    Ok(())
}

#[test]
fn turning_off_stops_future_sends_cancels_in_flight_and_reaps_child() -> Result<(), String> {
    let InFlightFixture {
        mut ctrl,
        state,
        store,
        req_id,
        ..
    } = setup_in_flight_controller()?;

    ctrl.set_user_consent(false)
        .map_err(|e| format!("off: {e:?}"))?;

    assert!(!ctrl.is_in_flight());
    assert!(!ctrl.is_process_running());
    assert_eq!(ctrl.status(), &AiConsentStatus::Disabled);

    {
        let st = state.lock().map_err(|_| "lock".to_string())?;
        assert_eq!(st.sent_cancels.len(), 1);
        assert_eq!(st.sent_cancels[0].1, req_id);
        assert!(st.shutdown_count >= 1);
        assert!(!st.running);
    }

    // Subsequent preview/send must be blocked.
    assert!(ctrl
        .prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .is_err());
    assert!(ctrl.confirm_and_send(&store).is_err());
    Ok(())
}

#[test]
fn non_blocking_shutdown_even_when_child_ignores_eof_or_stalls() -> Result<(), String> {
    // Launch a real OS child process that sleeps and ignores stdin/stdout to verify
    // `StdioAiTransport::shutdown()` returns immediately without stalling the UI thread.
    #[cfg(windows)]
    let cmd = AiProcessCommand {
        program: std::path::PathBuf::from("powershell.exe"),
        args: vec![
            "-NoProfile".into(),
            "-Command".into(),
            "Start-Sleep -Seconds 15".into(),
        ],
        current_dir: None,
    };
    #[cfg(not(windows))]
    let cmd = AiProcessCommand {
        program: std::path::PathBuf::from("sleep"),
        args: vec!["15".into()],
        current_dir: None,
    };

    let mut transport = StdioAiTransport::new(Some(cmd));
    let payload = ApprovedExplainPayload {
        question_id: QuestionId::SlowMockExplain,
        subject: ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::None,
        },
    };
    transport.send_explain("req-stall-1".into(), payload)?;
    assert!(transport.is_running());

    // Calling shutdown must NOT block waiting for the 15s child process.
    let reaped_flag = transport
        .last_reap_flag()
        .ok_or_else(|| "expected reap flag after spawn".to_string())?;
    let started = Instant::now();
    transport.shutdown();
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(100),
        "shutdown blocked UI thread for {elapsed:?}"
    );
    assert!(!transport.is_running());

    // Verify background supervisor actually kills and reaps the child within the 2s grace budget.
    let wait_deadline = Instant::now() + Duration::from_secs(4);
    while !reaped_flag.load(std::sync::atomic::Ordering::Acquire) {
        if Instant::now() >= wait_deadline {
            return Err("background supervisor failed to reap stalled child process".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}
