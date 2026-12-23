//! Unit tests for `ai-inference` protocol schema validation.

use super::schema::{
    ColliderState, ErrorCode, InferenceRequest, ProposalId, ProposeBoxRowInput, QuestionId,
    RigidBodyState, ShapeKind, decode_explain_request, decode_request,
};

#[test]
fn decodes_valid_explain_request() -> Result<(), ErrorCode> {
    let json = br#"{"version":1,"kind":"explain","payload":{"question_id":"why_box_not_falling","subject":{"shape":"box","collider":"present","rigid_body":"none"}}}"#;
    let input = decode_explain_request(json)?;
    assert_eq!(input.question_id, QuestionId::WhyBoxNotFalling);
    assert_eq!(input.subject.shape, ShapeKind::Box);
    assert_eq!(input.subject.collider, ColliderState::Present);
    assert_eq!(input.subject.rigid_body, RigidBodyState::None);
    Ok(())
}

#[test]
fn rejects_unknown_field_and_bad_version() {
    let unknown = br#"{"version":1,"kind":"explain","extra":1,"payload":{"question_id":"why_box_not_falling","subject":{"shape":"box","collider":"present","rigid_body":"none"}}}"#;
    assert_eq!(
        decode_explain_request(unknown),
        Err(ErrorCode::UnknownField)
    );

    let bad_ver = br#"{"version":2,"kind":"explain","payload":{"question_id":"why_box_not_falling","subject":{"shape":"box","collider":"present","rigid_body":"none"}}}"#;
    assert_eq!(
        decode_explain_request(bad_ver),
        Err(ErrorCode::UnsupportedVersion)
    );
}

#[test]
fn decodes_valid_propose_box_row_request_and_rejects_unknown_fields() -> Result<(), ErrorCode> {
    let json =
        br#"{"version":1,"kind":"propose_box_row","payload":{"proposal_id":"red_box_row_three"}}"#;
    let req = decode_request(json)?;
    assert_eq!(
        req,
        InferenceRequest::ProposeBoxRow(ProposeBoxRowInput {
            proposal_id: ProposalId::RedBoxRowThree
        })
    );

    let with_anchor = br#"{"version":1,"kind":"propose_box_row","payload":{"proposal_id":"red_box_row_three","anchor":[1,2,3]}}"#;
    assert_eq!(decode_request(with_anchor), Err(ErrorCode::UnknownField));

    let bad_id =
        br#"{"version":1,"kind":"propose_box_row","payload":{"proposal_id":"spawn_anything"}}"#;
    assert_eq!(decode_request(bad_id), Err(ErrorCode::InvalidRequest));
    Ok(())
}

#[test]
fn rejects_invalid_utf8_and_json() {
    assert_eq!(
        decode_explain_request(&[0xFF, 0xFE]),
        Err(ErrorCode::InvalidUtf8)
    );
    assert_eq!(
        decode_explain_request(b"{broken"),
        Err(ErrorCode::InvalidJson)
    );
}
