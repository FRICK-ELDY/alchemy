//! Length-prefixed UTF-8 JSON framing and strict wire contract for `ai-server` (s-998).
//!
//! # Guarantees
//! - Matches `AiServer.Framing` (`<<len::u32-be, utf8_json::[u8; len]>>`, `1..=16_384` bytes).
//! - Validates length header **before** allocating payload buffer.
//! - Serializes only the minimal allowed fields for `explain` and `cancel` requests.
//!   Structurally incapable of emitting entity names, parent trees, other slots,
//!   operator/member/room IDs, credentials, chat/voice, or asset URIs.
//! - Validates response schema (`version == 1`, known `kind`/`status`) fail-closed.
//!
//! # Non-guarantees
//! - Stream resynchronization after framing errors (caller must close transport).

use std::io::{self, Read};

use serde::{Deserialize, Serialize};

use super::observe::ApprovedExplainPayload;

/// Protocol version matching `AiServer.Protocol.version/0`.
pub const PROTOCOL_VERSION: u32 = 1;
/// Maximum frame payload length in bytes (16 KiB, matching `AiServer.Framing`).
pub const MAX_FRAME_BYTES: usize = 16_384;
const MAX_REQUEST_ID_BYTES: usize = 128;
const MAX_MODEL_ID_BYTES: usize = 128;

const ALLOWED_STATIC_SUMMARIES: &[&str] = &[
    "No active RigidBody was observed on the box or its parent.",
    "RigidBody state could not be confirmed from the provided observation.",
    "An active RigidBody was observed; check kinematic or gravity constraints.",
];

const ALLOWED_STATIC_CHECKS: &[&str] = &[
    "Inspect whether a RigidBody component is attached to this box.",
    "Confirm whether RigidBody is enabled on the box or an ancestor slot.",
    "Verify that the RigidBody is not kinematic or locked on the vertical axis.",
    "Collider is present; check if it rests on another surface.",
    "No Collider was observed; attach one if contact is expected.",
    "Collider state is unknown; inspect Collider settings locally.",
];

/// Closed allowlist of explanation candidate identifiers accepted from `ai-server`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplanationCandidateId {
    MissingRigidBody,
    RigidBodyUnknown,
    CheckRigidBodyConstraints,
}

impl ExplanationCandidateId {
    /// Parses a wire candidate ID string strictly against the closed allowlist.
    pub fn parse(raw: &str) -> Result<Self, WireError> {
        match raw {
            "missing_rigid_body" => Ok(Self::MissingRigidBody),
            "rigid_body_unknown" => Ok(Self::RigidBodyUnknown),
            "check_rigid_body_constraints" => Ok(Self::CheckRigidBodyConstraints),
            _ => Err(WireError::InvalidResponse(
                "unknown or disallowed candidate_id".into(),
            )),
        }
    }

    /// Canonical wire string for this candidate identifier.
    #[inline]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::MissingRigidBody => "missing_rigid_body",
            Self::RigidBodyUnknown => "rigid_body_unknown",
            Self::CheckRigidBodyConstraints => "check_rigid_body_constraints",
        }
    }
}

/// Verified backend source reported in an `explain_result` response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExplanationBackend {
    /// Deterministic test mock (`mock: true`).
    Mock { slow: bool },
    /// Local Pure-Rust CPU model (`mock: false`).
    LocalModel {
        model_id: String,
        input_tokens: usize,
        output_tokens: usize,
    },
}

impl ExplanationBackend {
    /// Short display label distinguishing real local model responses from Mock responses.
    pub fn display_label(&self) -> String {
        match self {
            Self::Mock { .. } => "Local Mock (test only)".to_string(),
            Self::LocalModel { model_id, .. } => format!("Local Model ({model_id})"),
        }
    }

    /// Returns true if this response came from a real local model rather than Mock.
    #[cfg(test)]
    #[inline]
    pub const fn is_real_model(&self) -> bool {
        matches!(self, Self::LocalModel { .. })
    }
}

/// Framing or protocol error on the local stdio channel.
#[derive(Debug)]
pub enum WireError {
    EmptyFrame,
    FrameTooLarge { len: usize },
    TruncatedFrame,
    InvalidRequestId,
    InvalidUtf8,
    InvalidJson(String),
    InvalidResponse(String),
    Io(io::Error),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFrame => write!(f, "empty frame (length 0)"),
            Self::FrameTooLarge { len } => {
                write!(f, "frame length {len} exceeds limit {MAX_FRAME_BYTES}")
            }
            Self::TruncatedFrame => write!(f, "truncated frame before EOF"),
            Self::InvalidRequestId => write!(f, "request_id violates protocol contract"),
            Self::InvalidUtf8 => write!(f, "frame payload is not valid UTF-8"),
            Self::InvalidJson(msg) => write!(f, "invalid JSON payload: {msg}"),
            Self::InvalidResponse(msg) => write!(f, "invalid response schema: {msg}"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
        }
    }
}

impl std::error::Error for WireError {}

#[derive(Serialize)]
struct WireExplainRequest<'a> {
    version: u32,
    request_id: &'a str,
    kind: &'static str,
    payload: WireExplainPayload<'a>,
}

#[derive(Serialize)]
struct WireExplainPayload<'a> {
    question_id: &'a str,
    subject: WireSubject<'a>,
}

#[derive(Serialize)]
struct WireSubject<'a> {
    shape: &'a str,
    collider: &'a str,
    rigid_body: &'a str,
}

#[derive(Serialize)]
struct WireCancelRequest<'a> {
    version: u32,
    request_id: &'a str,
    kind: &'static str,
    payload: WireCancelPayload<'a>,
}

#[derive(Serialize)]
struct WireCancelPayload<'a> {
    target_request_id: &'a str,
}

/// Decoded response from `ai-server`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiServerResponse {
    ExplainOk {
        request_id: String,
        candidate_id: ExplanationCandidateId,
        backend: ExplanationBackend,
    },
    CancelOk {
        request_id: String,
        target_request_id: String,
        cancelled: bool,
    },
    Error {
        request_id: Option<String>,
        code: String,
        message: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawResponseEnvelope {
    version: u32,
    request_id: Option<String>,
    kind: String,
    status: String,
    result: Option<serde_json::Value>,
    error: Option<RawErrorBody>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExplainResult {
    candidate_id: String,
    mock: bool,
    slow: Option<bool>,
    model_id: Option<String>,
    input_tokens: Option<usize>,
    output_tokens: Option<usize>,
    summary: Option<String>,
    checks: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCancelResult {
    target_request_id: String,
    cancelled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawErrorBody {
    code: String,
    message: String,
}

fn valid_request_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_REQUEST_ID_BYTES && !id.bytes().any(|b| b < 0x20 || b == 0x7F)
}

fn valid_model_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_MODEL_ID_BYTES && !id.bytes().any(|b| b < 0x20 || b == 0x7F)
}

/// Rejects any response containing unapproved free-form text or editing/operation commands.
fn validate_no_unapproved_free_text(
    summary: Option<&str>,
    checks: Option<&[String]>,
) -> Result<(), WireError> {
    if let Some(s) = summary {
        if !ALLOWED_STATIC_SUMMARIES.contains(&s) {
            return Err(WireError::InvalidResponse(
                "unapproved free-form text or command in summary".into(),
            ));
        }
    }
    if let Some(items) = checks {
        for item in items {
            if !ALLOWED_STATIC_CHECKS.contains(&item.as_str()) {
                return Err(WireError::InvalidResponse(
                    "unapproved free-form text or command in checks".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Wraps a UTF-8 JSON payload in a 4-byte big-endian length-prefixed frame.
pub fn encode_frame(payload: &[u8]) -> Result<Vec<u8>, WireError> {
    let len = payload.len();
    if len == 0 {
        return Err(WireError::EmptyFrame);
    }
    if len > MAX_FRAME_BYTES {
        return Err(WireError::FrameTooLarge { len });
    }
    let len_u32 = u32::try_from(len).map_err(|_| WireError::FrameTooLarge { len })?;
    let mut out = Vec::with_capacity(4 + len);
    out.extend_from_slice(&len_u32.to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Reads one length-prefixed frame from `reader`, returning `Ok(None)` on clean EOF.
///
/// Validates `1..=MAX_FRAME_BYTES` **before** allocating the payload buffer.
pub fn read_frame<R: Read>(reader: &mut R) -> Result<Option<Vec<u8>>, WireError> {
    let mut header = [0u8; 4];
    let mut read_header = 0usize;
    while read_header < 4 {
        match reader.read(&mut header[read_header..]) {
            Ok(0) => {
                if read_header == 0 {
                    return Ok(None);
                }
                return Err(WireError::TruncatedFrame);
            }
            Ok(n) => read_header += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(WireError::Io(err)),
        }
    }

    let len = u32::from_be_bytes(header) as usize;
    if len == 0 {
        return Err(WireError::EmptyFrame);
    }
    if len > MAX_FRAME_BYTES {
        return Err(WireError::FrameTooLarge { len });
    }

    let mut payload = vec![0u8; len];
    let mut offset = 0usize;
    while offset < len {
        match reader.read(&mut payload[offset..]) {
            Ok(0) => return Err(WireError::TruncatedFrame),
            Ok(n) => offset += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(WireError::Io(err)),
        }
    }
    Ok(Some(payload))
}

/// Encodes an `explain` request strictly from [`ApprovedExplainPayload`] and an opaque `request_id`.
pub fn encode_explain_request(
    request_id: &str,
    payload: &ApprovedExplainPayload,
) -> Result<Vec<u8>, WireError> {
    if !valid_request_id(request_id) {
        return Err(WireError::InvalidRequestId);
    }
    let req = WireExplainRequest {
        version: PROTOCOL_VERSION,
        request_id,
        kind: "explain",
        payload: WireExplainPayload {
            question_id: payload.question_id.as_wire_str(),
            subject: WireSubject {
                shape: payload.subject.shape.as_wire_str(),
                collider: payload.subject.collider.as_wire_str(),
                rigid_body: payload.subject.rigid_body.as_wire_str(),
            },
        },
    };
    serde_json::to_vec(&req).map_err(|e| WireError::InvalidJson(e.to_string()))
}

/// Encodes a `cancel` request for an in-flight `explain` request.
pub fn encode_cancel_request(
    request_id: &str,
    target_request_id: &str,
) -> Result<Vec<u8>, WireError> {
    if !valid_request_id(request_id) || !valid_request_id(target_request_id) {
        return Err(WireError::InvalidRequestId);
    }
    let req = WireCancelRequest {
        version: PROTOCOL_VERSION,
        request_id,
        kind: "cancel",
        payload: WireCancelPayload { target_request_id },
    };
    serde_json::to_vec(&req).map_err(|e| WireError::InvalidJson(e.to_string()))
}

/// Decodes and validates a response JSON frame from `ai-server`.
pub fn decode_response(bytes: &[u8]) -> Result<AiServerResponse, WireError> {
    if std::str::from_utf8(bytes).is_err() {
        return Err(WireError::InvalidUtf8);
    }
    let env: RawResponseEnvelope = serde_json::from_slice(bytes).map_err(|e| {
        if e.is_data() {
            WireError::InvalidResponse(e.to_string())
        } else {
            WireError::InvalidJson(e.to_string())
        }
    })?;
    if env.version != PROTOCOL_VERSION {
        return Err(WireError::InvalidResponse(format!(
            "unsupported response version {}",
            env.version
        )));
    }

    match (env.kind.as_str(), env.status.as_str()) {
        ("explain_result", "ok") => {
            if env.error.is_some() {
                return Err(WireError::InvalidResponse(
                    "explain_result must not carry error field".into(),
                ));
            }
            let req_id = env.request_id.ok_or_else(|| {
                WireError::InvalidResponse("missing request_id on explain_result".into())
            })?;
            if !valid_request_id(&req_id) {
                return Err(WireError::InvalidRequestId);
            }
            let result_val = env.result.ok_or_else(|| {
                WireError::InvalidResponse("missing result on explain_result".into())
            })?;
            let parsed: RawExplainResult = serde_json::from_value(result_val)
                .map_err(|e| WireError::InvalidResponse(e.to_string()))?;
            let candidate_id = ExplanationCandidateId::parse(&parsed.candidate_id)?;
            validate_no_unapproved_free_text(parsed.summary.as_deref(), parsed.checks.as_deref())?;

            let backend = if parsed.mock {
                if parsed.model_id.is_some()
                    || parsed.input_tokens.is_some()
                    || parsed.output_tokens.is_some()
                {
                    return Err(WireError::InvalidResponse(
                        "mock response must not carry real-model metadata".into(),
                    ));
                }
                let slow = parsed.slow.ok_or_else(|| {
                    WireError::InvalidResponse("mock response missing slow flag".into())
                })?;
                ExplanationBackend::Mock { slow }
            } else {
                if parsed.slow.is_some() {
                    return Err(WireError::InvalidResponse(
                        "real-model response must not carry mock slow flag".into(),
                    ));
                }
                let model_id = parsed.model_id.ok_or_else(|| {
                    WireError::InvalidResponse("real-model response missing model_id".into())
                })?;
                if !valid_model_id(&model_id) {
                    return Err(WireError::InvalidResponse(
                        "real-model response has invalid model_id".into(),
                    ));
                }
                let input_tokens = parsed.input_tokens.ok_or_else(|| {
                    WireError::InvalidResponse("real-model response missing input_tokens".into())
                })?;
                let output_tokens = parsed.output_tokens.ok_or_else(|| {
                    WireError::InvalidResponse("real-model response missing output_tokens".into())
                })?;
                ExplanationBackend::LocalModel {
                    model_id,
                    input_tokens,
                    output_tokens,
                }
            };

            Ok(AiServerResponse::ExplainOk {
                request_id: req_id,
                candidate_id,
                backend,
            })
        }
        ("cancel_result", "ok") => {
            if env.error.is_some() {
                return Err(WireError::InvalidResponse(
                    "cancel_result must not carry error field".into(),
                ));
            }
            let req_id = env.request_id.ok_or_else(|| {
                WireError::InvalidResponse("missing request_id on cancel_result".into())
            })?;
            if !valid_request_id(&req_id) {
                return Err(WireError::InvalidRequestId);
            }
            let result_val = env.result.ok_or_else(|| {
                WireError::InvalidResponse("missing result on cancel_result".into())
            })?;
            let parsed: RawCancelResult = serde_json::from_value(result_val)
                .map_err(|e| WireError::InvalidResponse(e.to_string()))?;
            if !valid_request_id(&parsed.target_request_id) {
                return Err(WireError::InvalidRequestId);
            }
            Ok(AiServerResponse::CancelOk {
                request_id: req_id,
                target_request_id: parsed.target_request_id,
                cancelled: parsed.cancelled,
            })
        }
        ("error", "error") => {
            if env.result.is_some() {
                return Err(WireError::InvalidResponse(
                    "error response must not carry result field".into(),
                ));
            }
            if let Some(ref req_id) = env.request_id {
                if !valid_request_id(req_id) {
                    return Err(WireError::InvalidRequestId);
                }
            }
            let err = env
                .error
                .ok_or_else(|| WireError::InvalidResponse("missing error body".into()))?;
            Ok(AiServerResponse::Error {
                request_id: env.request_id,
                code: err.code,
                message: err.message,
            })
        }
        (kind, status) => Err(WireError::InvalidResponse(format!(
            "unexpected kind/status: {kind}/{status}"
        ))),
    }
}
