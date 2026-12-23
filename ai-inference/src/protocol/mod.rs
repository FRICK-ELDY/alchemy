//! `ai-server` ↔ `ai-inference` 間の厳格な JSON プロトコル契約。
//!
//! ## 保証する
//! - `version`（`1` のみ）、`kind`（`"explain"` のみ）、および許可列挙値のみを受理し、
//!   トップレベル・ネスト内の未知フィールドをすべて拒否する（fail-closed）。
//! - エラー応答の `message` には静的文言のみを使用し、入力本文をエコーしない。
//!
//! ## 保証しない
//! - フレーム境界・最大バイト長の検証（`framing` モジュールの責務）。
//! - 認証・同意・編集権限（呼び出し側および上位層の責務）。

mod schema;

pub use schema::{
    CandidateId, ColliderState, ErrorCode, ExplainInput, ExplainResult, QuestionId, RigidBodyState,
    ShapeKind, SubjectObservation, decode_explain_request, encode_error_response,
    encode_explain_response,
};
