//! 親子間 JSON メッセージのデコード・エンコード実装。

use serde::{Deserialize, Serialize};

/// プロトコル版（現行固定）。
pub const PROTOCOL_VERSION: u32 = 1;

/// 許可された質問識別子。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionId {
    WhyBoxNotFalling,
}

/// 許可された対象形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Box,
}

/// 観察された Collider 状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColliderState {
    Present,
    None,
    Unknown,
}

/// 観察された RigidBody 状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RigidBodyState {
    SelfScope,
    Parent,
    None,
    Unknown,
}

// `self` は Rust 予約語のため明示デシリアライズ用の補助型を使う。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubject {
    shape: ShapeKind,
    collider: ColliderState,
    rigid_body: RawRigidBody,
}

#[derive(Debug, Deserialize)]
enum RawRigidBody {
    #[serde(rename = "self")]
    SelfScope,
    #[serde(rename = "parent")]
    Parent,
    #[serde(rename = "none")]
    None,
    #[serde(rename = "unknown")]
    Unknown,
}

impl From<RawRigidBody> for RigidBodyState {
    fn from(value: RawRigidBody) -> Self {
        match value {
            RawRigidBody::SelfScope => Self::SelfScope,
            RawRigidBody::Parent => Self::Parent,
            RawRigidBody::None => Self::None,
            RawRigidBody::Unknown => Self::Unknown,
        }
    }
}

/// 正規化済みの対象観察データ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubjectObservation {
    pub shape: ShapeKind,
    pub collider: ColliderState,
    pub rigid_body: RigidBodyState,
}

/// 正規化済みの推論入力。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplainInput {
    pub question_id: QuestionId,
    pub subject: SubjectObservation,
}

/// 許可された説明候補識別子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateId {
    MissingRigidBody,
    RigidBodyUnknown,
    CheckRigidBodyConstraints,
}

impl CandidateId {
    /// ワイヤ上の識別子文字列を返す。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingRigidBody => "missing_rigid_body",
            Self::RigidBodyUnknown => "rigid_body_unknown",
            Self::CheckRigidBodyConstraints => "check_rigid_body_constraints",
        }
    }

    /// 候補に対応する静的サマリを返す。
    pub const fn summary(self) -> &'static str {
        match self {
            Self::MissingRigidBody => "No active RigidBody was observed on the box or its parent.",
            Self::RigidBodyUnknown => {
                "RigidBody state could not be confirmed from the provided observation."
            }
            Self::CheckRigidBodyConstraints => {
                "An active RigidBody was observed; check kinematic or gravity constraints."
            }
        }
    }

    /// 候補に対応する確認項目一覧を返す。
    pub fn checks(self, collider: ColliderState) -> [&'static str; 2] {
        let primary = match self {
            Self::MissingRigidBody => {
                "Inspect whether a RigidBody component is attached to this box."
            }
            Self::RigidBodyUnknown => {
                "Confirm whether RigidBody is enabled on the box or an ancestor slot."
            }
            Self::CheckRigidBodyConstraints => {
                "Verify that the RigidBody is not kinematic or locked on the vertical axis."
            }
        };
        let secondary = match collider {
            ColliderState::Present => "Collider is present; check if it rests on another surface.",
            ColliderState::None => "No Collider was observed; attach one if contact is expected.",
            ColliderState::Unknown => {
                "Collider state is unknown; inspect Collider settings locally."
            }
        };
        [primary, secondary]
    }
}

/// 推論成功結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplainResult {
    pub candidate_id: CandidateId,
    pub model_id: String,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub subject: SubjectObservation,
}

/// ワイヤ上の静的エラーコード。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidUtf8,
    InvalidJson,
    UnsupportedVersion,
    UnsupportedKind,
    UnknownField,
    InvalidRequest,
    InputTokenLimitExceeded,
    OutputTokenLimitExceeded,
    InferenceFailed,
}

impl ErrorCode {
    /// ワイヤ上のエラーコード文字列。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidUtf8 => "invalid_utf8",
            Self::InvalidJson => "invalid_json",
            Self::UnsupportedVersion => "unsupported_version",
            Self::UnsupportedKind => "unsupported_kind",
            Self::UnknownField => "unknown_field",
            Self::InvalidRequest => "invalid_request",
            Self::InputTokenLimitExceeded => "input_token_limit_exceeded",
            Self::OutputTokenLimitExceeded => "output_token_limit_exceeded",
            Self::InferenceFailed => "inference_failed",
        }
    }

    /// 静的メッセージ（入力本文をエコーしない）。
    pub const fn message(self) -> &'static str {
        match self {
            Self::InvalidUtf8 => "frame payload must be valid UTF-8",
            Self::InvalidJson => "frame payload must be valid JSON",
            Self::UnsupportedVersion => "unsupported protocol version",
            Self::UnsupportedKind => "unsupported message kind",
            Self::UnknownField => "unknown field in request",
            Self::InvalidRequest => "request does not satisfy protocol contract",
            Self::InputTokenLimitExceeded => "prompt exceeds configured input token limit",
            Self::OutputTokenLimitExceeded => "generation exceeds configured output token limit",
            Self::InferenceFailed => "local inference execution failed",
        }
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.as_str(), self.message())
    }
}

impl std::error::Error for ErrorCode {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExplainPayload {
    question_id: QuestionId,
    subject: RawSubject,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRequest {
    #[serde(rename = "version")]
    _version: u32,
    #[serde(rename = "kind")]
    _kind: String,
    payload: RawExplainPayload,
}

/// UTF-8 JSON バイト列を厳格に検証し、正規化済み `ExplainInput` を返す。
pub fn decode_explain_request(bytes: &[u8]) -> Result<ExplainInput, ErrorCode> {
    let text = std::str::from_utf8(bytes).map_err(|_| ErrorCode::InvalidUtf8)?;
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|_| ErrorCode::InvalidJson)?;

    let obj = value.as_object().ok_or(ErrorCode::InvalidRequest)?;

    // バージョン・kind・未知フィールドを明示的に区別する（負の整数も UnsupportedVersion）。
    match obj.get("version") {
        Some(v) if v.as_u64() == Some(u64::from(PROTOCOL_VERSION)) => {}
        Some(v) if v.is_i64() || v.is_u64() => return Err(ErrorCode::UnsupportedVersion),
        _ => return Err(ErrorCode::InvalidRequest),
    }

    for key in obj.keys() {
        if !matches!(key.as_str(), "version" | "kind" | "payload") {
            return Err(ErrorCode::UnknownField);
        }
    }

    match obj.get("kind").and_then(serde_json::Value::as_str) {
        Some("explain") => {}
        Some(_) => return Err(ErrorCode::UnsupportedKind),
        None => return Err(ErrorCode::InvalidRequest),
    }

    let payload_obj = obj
        .get("payload")
        .and_then(serde_json::Value::as_object)
        .ok_or(ErrorCode::InvalidRequest)?;

    for key in payload_obj.keys() {
        if !matches!(key.as_str(), "question_id" | "subject") {
            return Err(ErrorCode::UnknownField);
        }
    }

    if let Some(subject_obj) = payload_obj
        .get("subject")
        .and_then(serde_json::Value::as_object)
    {
        for key in subject_obj.keys() {
            if !matches!(key.as_str(), "shape" | "collider" | "rigid_body") {
                return Err(ErrorCode::UnknownField);
            }
        }
    }

    let raw: RawRequest = serde_json::from_value(value).map_err(|_| ErrorCode::InvalidRequest)?;

    Ok(ExplainInput {
        question_id: raw.payload.question_id,
        subject: SubjectObservation {
            shape: raw.payload.subject.shape,
            collider: raw.payload.subject.collider,
            rigid_body: raw.payload.subject.rigid_body.into(),
        },
    })
}

#[derive(Serialize)]
struct ExplainResponseWire<'a> {
    version: u32,
    kind: &'static str,
    status: &'static str,
    result: ExplainResultWire<'a>,
}

#[derive(Serialize)]
struct ExplainResultWire<'a> {
    candidate_id: &'static str,
    mock: bool,
    model_id: &'a str,
    input_tokens: usize,
    output_tokens: usize,
    summary: &'static str,
    checks: [&'static str; 2],
}

/// 推論成功応答を JSON バイト列へエンコードする。
pub fn encode_explain_response(result: &ExplainResult) -> Result<Vec<u8>, ErrorCode> {
    let wire = ExplainResponseWire {
        version: PROTOCOL_VERSION,
        kind: "explain_result",
        status: "ok",
        result: ExplainResultWire {
            candidate_id: result.candidate_id.as_str(),
            mock: false,
            model_id: &result.model_id,
            input_tokens: result.input_tokens,
            output_tokens: result.output_tokens,
            summary: result.candidate_id.summary(),
            checks: result.candidate_id.checks(result.subject.collider),
        },
    };
    serde_json::to_vec(&wire).map_err(|_| ErrorCode::InferenceFailed)
}

#[derive(Serialize)]
struct ErrorResponseWire {
    version: u32,
    kind: &'static str,
    status: &'static str,
    error: ErrorBodyWire,
}

#[derive(Serialize)]
struct ErrorBodyWire {
    code: &'static str,
    message: &'static str,
}

/// 静的エラー応答を JSON バイト列へエンコードする。
pub fn encode_error_response(code: ErrorCode) -> Vec<u8> {
    let wire = ErrorResponseWire {
        version: PROTOCOL_VERSION,
        kind: "error",
        status: "error",
        error: ErrorBodyWire {
            code: code.as_str(),
            message: code.message(),
        },
    };
    serde_json::to_vec(&wire).unwrap_or_else(|_| {
        b"{\"version\":1,\"kind\":\"error\",\"status\":\"error\",\"error\":{\"code\":\"inference_failed\",\"message\":\"local inference execution failed\"}}".to_vec()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
