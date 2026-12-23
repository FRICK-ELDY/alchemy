//! 承認済み実モデル（SmolLM2-135M-Instruct-Q4_K_M.gguf）を使った実推論スモークテスト。
//!
//! 実行時ダウンロードは行わず、環境変数 `AI_INFERENCE_REAL_MODEL_PATH` および
//! `AI_INFERENCE_REAL_MODEL_SHA256` で事前配置済みモデルを指定した場合にのみ実行する。

use std::path::PathBuf;

use ai_inference::inference::{InferenceEngine, InferenceLimits};
use ai_inference::model::{DEFAULT_MAX_MODEL_BYTES, ModelSpec, verify_and_open_gguf};
use ai_inference::protocol::{
    CandidateId, ColliderState, ExplainInput, QuestionId, RigidBodyState, ShapeKind,
    SubjectObservation,
};

#[test]
#[ignore = "requires pre-staged approved GGUF model via AI_INFERENCE_REAL_MODEL_PATH"]
fn real_model_distinguishes_all_three_rigid_body_candidates()
-> Result<(), Box<dyn std::error::Error>> {
    let path = PathBuf::from(std::env::var("AI_INFERENCE_REAL_MODEL_PATH")?);
    let sha = std::env::var("AI_INFERENCE_REAL_MODEL_SHA256")?;

    let verified = verify_and_open_gguf(&ModelSpec {
        path,
        expected_sha256: sha,
        max_bytes: DEFAULT_MAX_MODEL_BYTES,
    })?;
    let mut engine = InferenceEngine::from_verified_gguf(verified, InferenceLimits::default())?;

    let cases = [
        (RigidBodyState::None, CandidateId::MissingRigidBody),
        (RigidBodyState::Unknown, CandidateId::RigidBodyUnknown),
        (
            RigidBodyState::SelfScope,
            CandidateId::CheckRigidBodyConstraints,
        ),
        (
            RigidBodyState::Parent,
            CandidateId::CheckRigidBodyConstraints,
        ),
    ];

    for (rb, expected) in cases {
        let res = engine.explain(ExplainInput {
            question_id: QuestionId::WhyBoxNotFalling,
            subject: SubjectObservation {
                shape: ShapeKind::Box,
                collider: ColliderState::Present,
                rigid_body: rb,
            },
        })?;
        eprintln!(
            "real_model rb={rb:?} -> candidate={:?} (expected={expected:?}) tokens={}/{}",
            res.candidate_id, res.input_tokens, res.output_tokens
        );
        assert_eq!(res.candidate_id, expected);
    }

    Ok(())
}
