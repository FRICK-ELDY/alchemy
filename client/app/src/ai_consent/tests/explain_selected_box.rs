//! Tests for s-1001 (explain-selected-box): real-model candidate verification, rejection of
//! unknown/contradictory/free-text/command responses, inference-unavailable vs observation-deferred
//! distinction, read-only guarantee, manual-edit resilience, and optional real-model E2E.

use std::time::{Duration, Instant};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::scene_store::{
    entity_enclosing_rigid_body, ComponentKind, CrdtOp, PropValue, SceneStore, MAX_PARENT_HOPS,
};

use super::super::wire::{decode_response, WireError};
use super::physics_projection_parity::make_create_box_hierarchy;
use super::*;

fn real_model_explain_ok(
    request_id: &str,
    candidate_id: ExplanationCandidateId,
) -> AiTransportEvent {
    AiTransportEvent::Response(AiServerResponse::ExplainOk {
        request_id: request_id.to_string(),
        candidate_id,
        backend: ExplanationBackend::LocalModel {
            model_id: "SmolLM2-135M-Instruct-Q4_K_M.gguf".to_string(),
            input_tokens: 60,
            output_tokens: 1,
        },
    })
}

fn setup_and_send(
    store: &SceneStore,
    target: u32,
) -> Result<
    (
        AiConsentController,
        std::sync::Arc<std::sync::Mutex<RecordedTransportState>>,
        String,
    ),
    String,
> {
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();
    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    ctrl.set_user_consent(true).map_err(|e| format!("{e:?}"))?;
    ctrl.update_selection(Some(target), self_provenance());
    ctrl.prepare_confirmation(store, QuestionId::WhyBoxNotFalling)
        .map_err(|e| format!("{e:?}"))?;
    let req_id = ctrl.confirm_and_send(store).map_err(|e| format!("{e:?}"))?;
    Ok((ctrl, state, req_id))
}

#[test]
fn real_model_candidate_verification_separates_local_facts_and_rejects_contradictions(
) -> Result<(), String> {
    // Case A: rigid_body == None + missing_rigid_body -> Accepted; explains Collider vs RigidBody.
    {
        let (store, box_id, _) = make_test_box_scene(true, false, false)?;
        let (mut ctrl, state, req_id) = setup_and_send(&store, box_id)?;

        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(real_model_explain_ok(
                &req_id,
                ExplanationCandidateId::MissingRigidBody,
            ));
        assert!(ctrl.poll_events(Some(&store)));
        assert_eq!(ctrl.status(), &AiConsentStatus::Completed);
        let summary = ctrl.ui_summary();
        assert!(!summary.local_fact_lines.is_empty());
        assert!(summary.response_title.contains("Local Model"));
        assert!(summary.response_title.contains("missing_rigid_body"));
        let joined = summary.response_lines.join("\n");
        assert!(joined.contains("Collider"));
        assert!(joined.contains("RigidBody"));
    }

    // Case B: rigid_body == Parent + check_rigid_body_constraints -> parent scope guidance.
    {
        let (store, _, render_slot) = make_create_box_hierarchy(Some((true, None)), None)?;
        let (mut ctrl, state, req_id) = setup_and_send(&store, render_slot)?;

        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(real_model_explain_ok(
                &req_id,
                ExplanationCandidateId::CheckRigidBodyConstraints,
            ));
        assert!(ctrl.poll_events(Some(&store)));
        assert_eq!(ctrl.status(), &AiConsentStatus::Completed);
        let summary = ctrl.ui_summary();
        let joined = summary.response_lines.join("\n");
        assert!(joined.contains("parent"));
        assert!(joined.contains("Do not assume you need to attach a RigidBody"));
    }

    // Case C: Contradictory candidate (`check_rigid_body_constraints` when `rigid_body: none`) -> Rejected.
    {
        let (store, box_id, _) = make_test_box_scene(true, false, false)?;
        let (mut ctrl, state, req_id) = setup_and_send(&store, box_id)?;

        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(real_model_explain_ok(
                &req_id,
                ExplanationCandidateId::CheckRigidBodyConstraints,
            ));
        assert!(ctrl.poll_events(Some(&store)));
        assert!(matches!(
            ctrl.status(),
            AiConsentStatus::ResponseRejected(_)
        ));
        assert!(ctrl.last_response().is_none());
        let summary = ctrl.ui_summary();
        assert!(!summary.local_fact_lines.is_empty());
        assert!(summary.response_title.is_empty());
        assert!(summary.response_lines.is_empty());
    }

    // Case D: Wire-level rejection of unknown candidate ID, free-form text, and operation commands
    // (including unknown top-level envelope fields).
    for bad_json in [
        br#"{"version":1,"kind":"explain_result","request_id":"r1","status":"ok","result":{"candidate_id":"attach_rigid_body_now","mock":false,"model_id":"m","input_tokens":10,"output_tokens":1}}"#.as_slice(),
        br#"{"version":1,"kind":"explain_result","request_id":"r1","status":"ok","result":{"candidate_id":"missing_rigid_body","mock":false,"model_id":"m","input_tokens":10,"output_tokens":1,"summary":"I think gravity is disabled in this room."}}"#.as_slice(),
        br#"{"version":1,"kind":"explain_result","request_id":"r1","status":"ok","result":{"candidate_id":"missing_rigid_body","mock":false,"model_id":"m","input_tokens":10,"output_tokens":1,"checks":["EditProposal: AttachComponent(RigidBody)"]}}"#.as_slice(),
        br#"{"version":1,"kind":"explain_result","request_id":"r1","status":"ok","result":{"candidate_id":"missing_rigid_body","mock":false,"model_id":"m","input_tokens":10,"output_tokens":1,"edit_proposal":{"op":"save"}}}"#.as_slice(),
        br#"{"version":1,"kind":"explain_result","request_id":"r1","status":"ok","edit_proposal":{"op":"save"},"result":{"candidate_id":"missing_rigid_body","mock":false,"model_id":"m","input_tokens":10,"output_tokens":1}}"#.as_slice(),
    ] {
        assert!(
            matches!(decode_response(bad_json), Err(WireError::InvalidResponse(_))),
            "expected InvalidResponse for: {}",
            String::from_utf8_lossy(bad_json)
        );
    }

    // Case E: `invalid_backend_response` from ai-server is classified as `ResponseRejected`
    // (distinct from `InferenceUnavailable`).
    {
        let (store, box_id, _) = make_test_box_scene(true, false, false)?;
        let (mut ctrl, state, req_id) = setup_and_send(&store, box_id)?;
        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(AiTransportEvent::Response(AiServerResponse::Error {
                request_id: Some(req_id),
                code: "invalid_backend_response".to_string(),
                message: "backend returned unapproved text".to_string(),
            }));
        assert!(ctrl.poll_events(Some(&store)));
        assert!(matches!(
            ctrl.status(),
            AiConsentStatus::ResponseRejected(_)
        ));
    }

    Ok(())
}

#[test]
fn distinguishes_inference_unavailable_from_observation_deferred() -> Result<(), String> {
    // 1. Observation insufficient (`rigid_body: Unknown`) + `rigid_body_unknown` -> `ObservationDeferred`.
    {
        let mut deep_store = SceneStore::new();
        let total = (MAX_PARENT_HOPS as u32) + 2;
        let mut tick = 1u64;
        for i in 1..=total {
            let parent = if i == 1 { None } else { Some(i - 1) };
            apply_op(
                &mut deep_store,
                CrdtOp::SpawnNode {
                    ts: ts(tick),
                    node: i,
                    parent,
                },
            )?;
            tick += 1;
        }
        apply_op(
            &mut deep_store,
            CrdtOp::AttachComponent {
                ts: ts(tick),
                component_id: 9001,
                owner: total,
                kind: ComponentKind::BoxMesh,
            },
        )?;

        let (mut ctrl, state, req_id) = setup_and_send(&deep_store, total)?;

        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(real_model_explain_ok(
                &req_id,
                ExplanationCandidateId::RigidBodyUnknown,
            ));
        assert!(ctrl.poll_events(Some(&deep_store)));
        assert_eq!(ctrl.status(), &AiConsentStatus::ObservationDeferred);
        let resp = ctrl
            .last_response()
            .ok_or_else(|| "expected deferred explanation display".to_string())?;
        assert_eq!(resp.verdict, ExplanationVerdict::ObservationDeferred);
    }

    // 2. Real-model backend unavailable / timeout / crashed -> `InferenceUnavailable`.
    for err_code in ["inference_unavailable", "timeout", "worker_crashed"] {
        let (store, box_id, _) = make_test_box_scene(true, false, false)?;
        let (mut ctrl, state, req_id) = setup_and_send(&store, box_id)?;

        state
            .lock()
            .map_err(|_| "lock".to_string())?
            .incoming
            .push_back(AiTransportEvent::Response(AiServerResponse::Error {
                request_id: Some(req_id),
                code: err_code.to_string(),
                message: "backend error".to_string(),
            }));
        assert!(ctrl.poll_events(Some(&store)));
        assert!(
            matches!(ctrl.status(), AiConsentStatus::InferenceUnavailable(_)),
            "expected InferenceUnavailable for {err_code}, got {:?}",
            ctrl.status()
        );
        assert!(ctrl.last_response().is_none());
    }

    Ok(())
}

#[test]
fn read_only_guarantee_selection_change_and_manual_editing_full_lifecycle() -> Result<(), String> {
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();

    // Step 1: Create box WITHOUT AI (consent OFF, zero spawns).
    let (mut store, box_root, render_slot) = make_create_box_hierarchy(None, None)?;
    let rev_before_ai = store.mutation_rev();
    let entity_count_before_ai = store.entity_ids().len();

    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    ctrl.update_trusted_context(
        ctx.clone(),
        op_perm.clone(),
        owner_perm.clone(),
        room_excl.clone(),
    );
    assert!(!ctrl.user_consent().is_granted());
    assert_eq!(state.lock().map_err(|_| "lock".to_string())?.spawn_count, 0);

    // Step 2: Explicit consent -> consult real model on box A, switch selection to box B while waiting.
    let box_b = 200u32;
    apply_op(
        &mut store,
        CrdtOp::SpawnNode {
            ts: ts(500),
            node: box_b,
            parent: None,
        },
    )?;
    apply_op(
        &mut store,
        CrdtOp::SetProperty {
            ts: ts(501),
            node: box_b,
            prop_key: edit_field_id::EDIT_SCOPE_OWNER_SUB,
            value: PropValue::Bytes(b"user-self-canary-42".to_vec()),
        },
    )?;
    apply_op(
        &mut store,
        CrdtOp::AttachComponent {
            ts: ts(502),
            component_id: 2001,
            owner: box_b,
            kind: ComponentKind::BoxMesh,
        },
    )?;
    let rev_after_setup = store.mutation_rev();

    ctrl.set_user_consent(true).map_err(|e| format!("{e:?}"))?;
    ctrl.update_selection(Some(render_slot), self_provenance());
    ctrl.prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .map_err(|e| format!("{e:?}"))?;
    let stale_req_id = ctrl
        .confirm_and_send(&store)
        .map_err(|e| format!("{e:?}"))?;

    ctrl.update_selection(Some(box_b), self_provenance());
    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(real_model_explain_ok(
            &stale_req_id,
            ExplanationCandidateId::MissingRigidBody,
        ));
    assert!(!ctrl.poll_events(Some(&store)));
    assert!(ctrl.last_response().is_none());

    // Consult real model on box A again and receive verified response.
    ctrl.update_selection(Some(render_slot), self_provenance());
    ctrl.prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .map_err(|e| format!("{e:?}"))?;
    let ok_req_id = ctrl
        .confirm_and_send(&store)
        .map_err(|e| format!("{e:?}"))?;
    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(real_model_explain_ok(
            &ok_req_id,
            ExplanationCandidateId::MissingRigidBody,
        ));
    assert!(ctrl.poll_events(Some(&store)));
    assert_eq!(ctrl.status(), &AiConsentStatus::Completed);

    // Read-only guarantee: SceneStore mutation_rev did NOT change.
    assert_eq!(store.mutation_rev(), rev_after_setup);
    assert!(store.entity_ids().len() > entity_count_before_ai);
    assert!(rev_after_setup > rev_before_ai);

    // Step 3: Turn AI OFF -> reaps child process.
    ctrl.set_user_consent(false).map_err(|e| format!("{e:?}"))?;
    assert!(!ctrl.is_process_running());
    assert_eq!(ctrl.status(), &AiConsentStatus::Disabled);

    // Step 4: Manual editing continues with AI OFF.
    apply_op(
        &mut store,
        CrdtOp::AttachComponent {
            ts: ts(600),
            component_id: 3001,
            owner: box_root,
            kind: ComponentKind::RigidBody,
        },
    )?;
    assert_eq!(
        entity_enclosing_rigid_body(&store, render_slot),
        Some(box_root)
    );

    // Step 5: Explicit save & re-enter room WITHOUT AI.
    let saved_store = store.clone();
    ctrl.on_room_boundary();
    let mut restored_store = saved_store;
    assert_eq!(
        entity_enclosing_rigid_body(&restored_store, render_slot),
        Some(box_root)
    );
    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    assert!(!ctrl.user_consent().is_granted());
    assert!(!ctrl.is_process_running());

    // Step 6: Real model process stops unexpectedly -> InferenceUnavailable, manual editing unaffected.
    ctrl.set_user_consent(true).map_err(|e| format!("{e:?}"))?;
    ctrl.update_selection(Some(render_slot), self_provenance());
    ctrl.prepare_confirmation(&restored_store, QuestionId::WhyBoxNotFalling)
        .map_err(|e| format!("{e:?}"))?;
    let _ = ctrl
        .confirm_and_send(&restored_store)
        .map_err(|e| format!("{e:?}"))?;
    state
        .lock()
        .map_err(|_| "lock".to_string())?
        .incoming
        .push_back(AiTransportEvent::ProcessExited);
    assert!(ctrl.poll_events(Some(&restored_store)));
    assert!(matches!(
        ctrl.status(),
        AiConsentStatus::InferenceUnavailable(_)
    ));

    apply_op(
        &mut restored_store,
        CrdtOp::SetComponentProperty {
            ts: ts(700),
            component_id: 3001,
            prop_key: edit_field_id::RIGID_BODY_MASS,
            value: PropValue::F32(2.5),
        },
    )?;
    assert_eq!(
        entity_enclosing_rigid_body(&restored_store, render_slot),
        Some(box_root)
    );

    Ok(())
}

#[test]
#[ignore = "requires pre-staged real ai-server + ai-inference + GGUF via ALCHEMY_AI_SERVER_BIN"]
fn real_model_e2e_desktop_explain_selected_box_lifecycle() -> Result<(), String> {
    let cmd = AiProcessCommand::from_fixed_env()
        .ok_or_else(|| "ALCHEMY_AI_SERVER_BIN must be set for real-model E2E".to_string())?;
    let mut ctrl = AiConsentController::new(Box::new(StdioAiTransport::new(Some(cmd))));
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();

    // 1. Create box WITHOUT AI.
    let (mut store, box_root, render_slot) = make_create_box_hierarchy(None, None)?;
    let rev_before = store.mutation_rev();
    ctrl.update_trusted_context(
        ctx.clone(),
        op_perm.clone(),
        owner_perm.clone(),
        room_excl.clone(),
    );
    assert!(!ctrl.is_process_running());

    // 2. Consent ON & consult real local model via stdio -> ai-server -> ai-inference.
    ctrl.set_user_consent(true).map_err(|e| format!("{e:?}"))?;
    ctrl.update_selection(Some(render_slot), self_provenance());
    ctrl.prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .map_err(|e| format!("{e:?}"))?;
    let started = Instant::now();
    let _req_id = ctrl
        .confirm_and_send(&store)
        .map_err(|e| format!("{e:?}"))?;

    let deadline = Instant::now() + Duration::from_secs(30);
    while ctrl.is_in_flight() {
        ctrl.poll_events(Some(&store));
        if Instant::now() >= deadline {
            ctrl.shutdown();
            return Err("timed out waiting for real local model response".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let elapsed_ms = started.elapsed().as_millis();
    assert_eq!(ctrl.status(), &AiConsentStatus::Completed);
    let resp = ctrl
        .last_response()
        .ok_or_else(|| "expected real model response".to_string())?;
    assert!(resp.backend.is_real_model());
    assert_eq!(resp.candidate_id, ExplanationCandidateId::MissingRigidBody);
    assert_eq!(store.mutation_rev(), rev_before);
    eprintln!(
        "s-1001 real-model E2E: candidate={} backend={} elapsed_ms={elapsed_ms}",
        resp.candidate_id.as_wire_str(),
        resp.backend.display_label()
    );

    // 3. Turn AI OFF -> child reaped; manual edit -> explicit save -> re-enter without AI.
    ctrl.set_user_consent(false).map_err(|e| format!("{e:?}"))?;
    assert!(!ctrl.is_process_running());
    apply_op(
        &mut store,
        CrdtOp::AttachComponent {
            ts: ts(800),
            component_id: 4001,
            owner: box_root,
            kind: ComponentKind::RigidBody,
        },
    )?;
    let saved = store.clone();
    ctrl.on_room_boundary();
    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    assert!(!ctrl.user_consent().is_granted());
    assert!(!ctrl.is_process_running());
    assert_eq!(
        entity_enclosing_rigid_body(&saved, render_slot),
        Some(box_root)
    );
    Ok(())
}
