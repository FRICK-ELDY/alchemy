//! Unit tests for `wire.rs` 4-byte BE framing and strict JSON contract with `ai-server` (s-998).

use std::io::Cursor;

use super::super::wire::{
    decode_response, encode_cancel_request, encode_explain_request, encode_frame, read_frame,
    AiServerResponse, ExplanationBackend, ExplanationCandidateId, WireError, MAX_FRAME_BYTES,
};
use super::{
    full_trusted_context, make_test_box_scene, self_provenance, AiConsentController,
    ApprovedExplainPayload, ObservedBoxSubject, ObservedCollider, ObservedRigidBodyScope,
    ObservedShape, QuestionId, StubTransport,
};

#[test]
fn framing_roundtrip_and_boundary_rejections() -> Result<(), String> {
    // Valid roundtrip.
    let payload = br#"{"ok":true}"#;
    let frame = encode_frame(payload).map_err(|e| e.to_string())?;
    assert_eq!(&frame[..4], &(payload.len() as u32).to_be_bytes());
    let mut cursor = Cursor::new(frame);
    let decoded = read_frame(&mut cursor).map_err(|e| e.to_string())?;
    assert_eq!(decoded, Some(payload.to_vec()));
    assert_eq!(read_frame(&mut cursor).map_err(|e| e.to_string())?, None);

    // Zero-length frame is rejected on both encode and decode.
    assert!(matches!(encode_frame(&[]), Err(WireError::EmptyFrame)));
    let mut zero_cursor = Cursor::new(0u32.to_be_bytes());
    assert!(matches!(
        read_frame(&mut zero_cursor),
        Err(WireError::EmptyFrame)
    ));

    // Oversized frame (> 16 KiB) is rejected BEFORE allocation.
    let oversized = vec![b'x'; MAX_FRAME_BYTES + 1];
    assert!(matches!(
        encode_frame(&oversized),
        Err(WireError::FrameTooLarge { .. })
    ));
    let mut huge_hdr = Cursor::new(((MAX_FRAME_BYTES as u32) + 1).to_be_bytes());
    assert!(matches!(
        read_frame(&mut huge_hdr),
        Err(WireError::FrameTooLarge { .. })
    ));

    // Truncated header or body returns TruncatedFrame.
    let mut short_hdr = Cursor::new([0u8, 0, 1]);
    assert!(matches!(
        read_frame(&mut short_hdr),
        Err(WireError::TruncatedFrame)
    ));
    let mut short_body = Cursor::new([0u8, 0, 0, 10, b'a', b'b']);
    assert!(matches!(
        read_frame(&mut short_body),
        Err(WireError::TruncatedFrame)
    ));

    Ok(())
}

#[test]
fn cancel_request_encoding_matches_ai_server_contract() -> Result<(), String> {
    let raw = encode_cancel_request("cancel-1", "req-42").map_err(|e| e.to_string())?;
    let val: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    assert_eq!(val["version"], 1);
    assert_eq!(val["kind"], "cancel");
    assert_eq!(val["request_id"], "cancel-1");
    assert_eq!(val["payload"]["target_request_id"], "req-42");
    assert_eq!(val.as_object().map(|o| o.len()), Some(4));
    assert_eq!(val["payload"].as_object().map(|o| o.len()), Some(1));

    // Invalid explain request_id rejected.
    let payload = ApprovedExplainPayload {
        question_id: QuestionId::WhyBoxNotFalling,
        subject: ObservedBoxSubject {
            shape: ObservedShape::Box,
            collider: ObservedCollider::Present,
            rigid_body: ObservedRigidBodyScope::None,
        },
    };
    assert!(encode_explain_request("", &payload).is_err());
    assert!(encode_cancel_request("", "req-42").is_err());
    Ok(())
}

#[test]
fn decode_response_matches_ai_server_fixtures_and_rejects_malformed() -> Result<(), String> {
    // 1. Valid `explain_result` ok response matching `ai-server/testdata/fixtures.json`.
    let explain_json = br#"{
        "version": 1,
        "kind": "explain_result",
        "request_id": "req-missing-rb",
        "status": "ok",
        "result": {
            "candidate_id": "missing_rigid_body",
            "mock": true,
            "slow": false,
            "summary": "No active RigidBody was observed on the box or its parent.",
            "checks": ["Inspect whether a RigidBody component is attached to this box."]
        }
    }"#;
    let decoded = decode_response(explain_json).map_err(|e| e.to_string())?;
    assert!(matches!(
        decoded,
        AiServerResponse::ExplainOk {
            ref request_id,
            candidate_id: ExplanationCandidateId::MissingRigidBody,
            backend: ExplanationBackend::Mock { slow: false },
        } if request_id == "req-missing-rb"
    ));

    // 2. Valid `cancel_result` ok response.
    let cancel_json = br#"{
        "version": 1,
        "kind": "cancel_result",
        "request_id": "cancel-1",
        "status": "ok",
        "result": {
            "target_request_id": "req-1",
            "cancelled": true
        }
    }"#;
    assert!(matches!(
        decode_response(cancel_json).map_err(|e| e.to_string())?,
        AiServerResponse::CancelOk {
            cancelled: true,
            ..
        }
    ));

    // 3. Valid error response.
    let err_json = br#"{
        "version": 1,
        "kind": "error",
        "request_id": "req-bad",
        "status": "error",
        "error": {
            "code": "forbidden_field",
            "message": "unexpected field in request"
        }
    }"#;
    assert!(matches!(
        decode_response(err_json).map_err(|e| e.to_string())?,
        AiServerResponse::Error { ref code, .. } if code == "forbidden_field"
    ));

    // 4. Accept valid real-model (`mock: false`) response with required metadata, and reject
    // malformed `mock: false` responses missing `model_id` / tokens or carrying `slow`.
    let valid_real_model_json = br#"{
        "version": 1,
        "kind": "explain_result",
        "request_id": "req-real-1",
        "status": "ok",
        "result": {
            "candidate_id": "missing_rigid_body",
            "mock": false,
            "model_id": "SmolLM2-135M-Instruct-Q4_K_M.gguf",
            "input_tokens": 60,
            "output_tokens": 1,
            "summary": "No active RigidBody was observed on the box or its parent.",
            "checks": ["Inspect whether a RigidBody component is attached to this box."]
        }
    }"#;
    assert!(matches!(
        decode_response(valid_real_model_json).map_err(|e| e.to_string())?,
        AiServerResponse::ExplainOk {
            ref request_id,
            candidate_id: ExplanationCandidateId::MissingRigidBody,
            backend: ExplanationBackend::LocalModel {
                ref model_id,
                input_tokens: 60,
                output_tokens: 1,
            },
        } if request_id == "req-real-1" && model_id == "SmolLM2-135M-Instruct-Q4_K_M.gguf"
    ));

    let bad_real_model_json = br#"{
        "version": 1,
        "kind": "explain_result",
        "request_id": "req-1",
        "status": "ok",
        "result": {
            "candidate_id": "missing_rigid_body",
            "mock": false,
            "slow": false,
            "summary": "No active RigidBody was observed on the box or its parent.",
            "checks": []
        }
    }"#;
    assert!(decode_response(bad_real_model_json).is_err());

    // 5. Reject unknown fields (`deny_unknown_fields`).
    let unknown_field_json = br#"{
        "version": 1,
        "kind": "explain_result",
        "request_id": "req-1",
        "status": "ok",
        "extra": 123,
        "result": {
            "candidate_id": "missing_rigid_body",
            "mock": true,
            "slow": false,
            "summary": "x",
            "checks": []
        }
    }"#;
    assert!(decode_response(unknown_field_json).is_err());

    // 6. Reject mixed `status: "ok"` with `error` present.
    let mixed_json = br#"{
        "version": 1,
        "kind": "explain_result",
        "request_id": "req-1",
        "status": "ok",
        "result": {
            "candidate_id": "missing_rigid_body",
            "mock": true,
            "slow": false,
            "summary": "x",
            "checks": []
        },
        "error": { "code": "x", "message": "y" }
    }"#;
    assert!(decode_response(mixed_json).is_err());

    Ok(())
}

#[test]
fn decode_shared_ai_server_fixtures_json_directly() -> Result<(), String> {
    const FIXTURES_RAW: &str = include_str!("../../../../../ai-server/testdata/fixtures.json");
    let fixtures: serde_json::Value =
        serde_json::from_str(FIXTURES_RAW).map_err(|e| format!("parse fixtures.json: {e}"))?;
    let cases = fixtures
        .get("cases")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "fixtures.json missing cases object".to_string())?;

    for case_name in ["normal_explain", "slow_explain"] {
        let expected = cases
            .get(case_name)
            .and_then(|c| c.get("expected_response"))
            .ok_or_else(|| format!("missing expected_response in {case_name}"))?;
        let bytes = serde_json::to_vec(expected).map_err(|e| e.to_string())?;
        let decoded = decode_response(&bytes).map_err(|e| format!("{case_name}: {e}"))?;
        assert!(matches!(
            decoded,
            AiServerResponse::ExplainOk {
                backend: ExplanationBackend::Mock { .. },
                ..
            }
        ));
    }

    let cancel_expected = cases
        .get("cancel_in_flight")
        .and_then(|c| c.get("expected_cancel_response"))
        .ok_or_else(|| "missing expected_cancel_response in cancel_in_flight".to_string())?;
    let cancel_bytes = serde_json::to_vec(cancel_expected).map_err(|e| e.to_string())?;
    let decoded_cancel = decode_response(&cancel_bytes).map_err(|e| e.to_string())?;
    assert!(matches!(
        decoded_cancel,
        AiServerResponse::CancelOk {
            cancelled: true,
            ..
        }
    ));

    Ok(())
}

#[test]
fn mock_payload_matches_confirmation_snapshot_and_omits_all_forbidden_fields() -> Result<(), String>
{
    let (transport, state) = StubTransport::pair();
    let mut ctrl = AiConsentController::new(transport);
    let (ctx, op_perm, owner_perm, room_excl) = full_trusted_context();
    let (store, box_id, _) = make_test_box_scene(true, false, false)?;

    ctrl.update_trusted_context(ctx, op_perm, owner_perm, room_excl);
    ctrl.set_user_consent(true)
        .map_err(|e| format!("consent failed: {e:?}"))?;
    ctrl.update_selection(Some(box_id), self_provenance());

    let snapshot = *ctrl
        .prepare_confirmation(&store, QuestionId::WhyBoxNotFalling)
        .map_err(|e| format!("prepare failed: {e:?}"))?;
    let preview = snapshot.preview_lines().join("\n");
    assert!(preview.contains("Why is this box not falling?"));
    assert!(preview.contains("Shape: box"));
    assert!(preview.contains("Collider: present"));
    assert!(preview.contains("RigidBody scope: none"));

    // Preview alone must not spawn or send.
    assert_eq!(state.lock().map_err(|_| "lock".to_string())?.spawn_count, 0);

    let req_id = ctrl
        .confirm_and_send(&store)
        .map_err(|e| format!("send failed: {e:?}"))?;

    let st = state.lock().map_err(|_| "lock".to_string())?;
    assert_eq!(st.spawn_count, 1);
    assert_eq!(st.sent_explain_frames.len(), 1);
    let (sent_req_id, raw_bytes) = &st.sent_explain_frames[0];
    assert_eq!(sent_req_id, &req_id);

    let raw_str = std::str::from_utf8(raw_bytes).map_err(|e| e.to_string())?;
    // Canary leak checks: none of these may ever appear in wire payload.
    for forbidden in [
        "SECRET_PARENT_NAME_CANARY",
        "SECRET_BOX_NAME_CANARY",
        "SECRET_OTHER_SLOT_CANARY",
        "secret-uri-canary",
        "alch://",
        "op-test-canary-01",
        "room-private-canary-99",
        "user-self-canary-42",
        "world.example.test",
    ] {
        assert!(
            !raw_str.contains(forbidden),
            "forbidden canary `{forbidden}` leaked into wire payload: {raw_str}"
        );
    }

    // Exact schema key verification.
    let val: serde_json::Value =
        serde_json::from_slice(raw_bytes).map_err(|e| format!("json parse: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "top-level must be object".to_string())?;
    assert_eq!(obj.len(), 4);
    assert_eq!(obj.get("version").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(obj.get("kind").and_then(|v| v.as_str()), Some("explain"));
    assert_eq!(
        obj.get("request_id").and_then(|v| v.as_str()),
        Some(req_id.as_str())
    );

    let payload = obj
        .get("payload")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "payload must be object".to_string())?;
    assert_eq!(payload.len(), 2);
    assert_eq!(
        payload.get("question_id").and_then(|v| v.as_str()),
        Some(snapshot.payload.question_id.as_wire_str())
    );

    let subject = payload
        .get("subject")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "subject must be object".to_string())?;
    assert_eq!(subject.len(), 3);
    assert_eq!(
        subject.get("shape").and_then(|v| v.as_str()),
        Some(snapshot.payload.subject.shape.as_wire_str())
    );
    assert_eq!(
        subject.get("collider").and_then(|v| v.as_str()),
        Some(snapshot.payload.subject.collider.as_wire_str())
    );
    assert_eq!(
        subject.get("rigid_body").and_then(|v| v.as_str()),
        Some(snapshot.payload.subject.rigid_body.as_wire_str())
    );

    Ok(())
}
