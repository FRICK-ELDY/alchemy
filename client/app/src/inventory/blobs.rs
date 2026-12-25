//! Authenticated CAS blob upload (`POST /api/v1/blobs`) and standalone `SpawnTicket`
//! issuance (`POST /api/v1/spawn_tickets`) for `assets-server` (s-1153).
//!
//! # Guarantees
//! - Disables HTTP redirects (`redirects(0)`) so Bearer tokens are never forwarded across hosts.
//! - Verifies that the server-returned `blake3` matches the locally computed BLAKE3 digest
//!   fail-closed.
//! - Never includes Bearer JWTs, `Authorization` headers, or raw server error bodies that could
//!   echo credentials in returned error values.
//!
//! # Non-guarantees
//! - Runtime `AssetsOperatorGate` checks (callers must enforce `AssetsOperatorGate` before
//!   invoking these HTTP helpers).

#![forbid(unsafe_code)]

use std::fmt;
use std::io::Read;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::json;

const UPLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const UPLOAD_IO_TIMEOUT: Duration = Duration::from_secs(60);
const TICKET_IO_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_JSON_BYTES: usize = 64 * 1024;

/// Successful response from `POST /api/v1/blobs`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UploadedBlobDto {
    pub blake3: String,
    pub size: u64,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub status: String,
}

/// Fail-closed error from `POST /api/v1/blobs` (guaranteed free of JWT secrets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobUploadError {
    InvalidInput(&'static str),
    Unauthorized,
    Forbidden,
    QuotaExceeded,
    TooLarge,
    Quarantine(String),
    RateLimited,
    DigestMismatch,
    HttpStatus(u16),
    Transport,
    InvalidResponse,
}

impl fmt::Display for BlobUploadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid upload input: {msg}"),
            Self::Unauthorized => write!(f, "upload unauthorized (sign in required)"),
            Self::Forbidden => write!(f, "upload forbidden (insufficient permission)"),
            Self::QuotaExceeded => write!(f, "assets storage quota exceeded"),
            Self::TooLarge => write!(f, "asset exceeds server upload size limit"),
            Self::Quarantine(reason) => write!(f, "asset rejected by quarantine ({reason})"),
            Self::RateLimited => write!(f, "upload rate-limited, try again shortly"),
            Self::DigestMismatch => write!(f, "server returned mismatched blake3 digest"),
            Self::HttpStatus(code) => write!(f, "assets upload failed (HTTP {code})"),
            Self::Transport => write!(f, "assets server unreachable"),
            Self::InvalidResponse => write!(f, "invalid response from assets server"),
        }
    }
}

impl std::error::Error for BlobUploadError {}

/// Fail-closed error from `POST /api/v1/spawn_tickets` (guaranteed free of JWT secrets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnTicketError {
    InvalidInput(&'static str),
    Unauthorized,
    Forbidden,
    RateLimited,
    HttpStatus(u16),
    Transport,
    InvalidResponse,
}

impl fmt::Display for SpawnTicketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "invalid spawn ticket request: {msg}"),
            Self::Unauthorized => write!(f, "spawn ticket unauthorized (sign in required)"),
            Self::Forbidden => write!(f, "spawn ticket denied (missing blob grant)"),
            Self::RateLimited => write!(f, "spawn ticket rate-limited, try again shortly"),
            Self::HttpStatus(code) => write!(f, "spawn ticket failed (HTTP {code})"),
            Self::Transport => write!(f, "assets server unreachable"),
            Self::InvalidResponse => write!(f, "invalid spawn ticket response"),
        }
    }
}

impl std::error::Error for SpawnTicketError {}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: String,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
struct SpawnTicketResponse {
    spawn_ticket: String,
}

fn sanitize_short_reason(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "rejected".to_string();
    }
    trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect()
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_bounded_json<T: DeserializeOwned>(resp: ureq::Response) -> Option<T> {
    let mut buf = Vec::new();
    let limit = (MAX_RESPONSE_JSON_BYTES as u64).saturating_add(1);
    resp.into_reader().take(limit).read_to_end(&mut buf).ok()?;
    if buf.len() > MAX_RESPONSE_JSON_BYTES {
        return None;
    }
    serde_json::from_slice(&buf).ok()
}

/// Upload raw bytes to `POST {assets_url}/api/v1/blobs` and verify the returned `blake3` digest.
pub fn upload_blob(
    assets_url: &str,
    access_token: &str,
    bytes: &[u8],
    mime: &str,
) -> Result<UploadedBlobDto, BlobUploadError> {
    let base = assets_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(BlobUploadError::InvalidInput("empty assets_url"));
    }
    if access_token.trim().is_empty() {
        return Err(BlobUploadError::Unauthorized);
    }
    if bytes.is_empty() {
        return Err(BlobUploadError::InvalidInput("empty blob"));
    }
    let expected_blake3 = blake3::hash(bytes).to_hex().to_string();
    let url = format!("{base}/api/v1/blobs");
    let authz = format!("Bearer {access_token}");
    let content_type = if mime.trim().is_empty() {
        "application/octet-stream"
    } else {
        mime
    };

    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(UPLOAD_CONNECT_TIMEOUT)
        .timeout_read(UPLOAD_IO_TIMEOUT)
        .timeout_write(UPLOAD_IO_TIMEOUT)
        .build();

    match agent
        .post(&url)
        .set("authorization", &authz)
        .set("content-type", content_type)
        .send_bytes(bytes)
    {
        Ok(resp) => {
            let status = resp.status();
            if status != 200 && status != 201 {
                return Err(BlobUploadError::HttpStatus(status));
            }
            let dto: UploadedBlobDto =
                read_bounded_json(resp).ok_or(BlobUploadError::InvalidResponse)?;
            if !dto.blake3.eq_ignore_ascii_case(&expected_blake3) {
                return Err(BlobUploadError::DigestMismatch);
            }
            Ok(UploadedBlobDto {
                blake3: expected_blake3,
                ..dto
            })
        }
        Err(ureq::Error::Status(code, resp)) => {
            let parsed = read_bounded_json::<ErrorBody>(resp);
            let err_code = parsed.as_ref().map(|b| b.error.as_str()).unwrap_or("");
            match (code, err_code) {
                (401, _) => Err(BlobUploadError::Unauthorized),
                (403, _) => Err(BlobUploadError::Forbidden),
                (413, "quota_exceeded") => Err(BlobUploadError::QuotaExceeded),
                (413, _) => Err(BlobUploadError::TooLarge),
                (422, "quarantine") => {
                    let reason = parsed
                        .as_ref()
                        .map(|b| sanitize_short_reason(&b.reason))
                        .unwrap_or_else(|| "quarantine".to_string());
                    Err(BlobUploadError::Quarantine(reason))
                }
                (429, _) => Err(BlobUploadError::RateLimited),
                _ => Err(BlobUploadError::HttpStatus(code)),
            }
        }
        Err(ureq::Error::Transport(_)) => Err(BlobUploadError::Transport),
    }
}

/// Request a `SpawnTicket` from `POST {assets_url}/api/v1/spawn_tickets` covering `blake3s` in `room_id`.
pub fn issue_spawn_ticket(
    assets_url: &str,
    access_token: &str,
    room_id: &str,
    blake3s: &[&str],
) -> Result<String, SpawnTicketError> {
    let base = assets_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(SpawnTicketError::InvalidInput("empty assets_url"));
    }
    if access_token.trim().is_empty() {
        return Err(SpawnTicketError::Unauthorized);
    }
    if room_id.trim().is_empty() {
        return Err(SpawnTicketError::InvalidInput("empty room_id"));
    }
    if blake3s.is_empty() || blake3s.iter().any(|b| !is_hex64(b)) {
        return Err(SpawnTicketError::InvalidInput("invalid blake3 list"));
    }

    let url = format!("{base}/api/v1/spawn_tickets");
    let authz = format!("Bearer {access_token}");
    let body = json!({
        "room_id": room_id,
        "blake3s": blake3s,
    });

    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(UPLOAD_CONNECT_TIMEOUT)
        .timeout_read(TICKET_IO_TIMEOUT)
        .timeout_write(TICKET_IO_TIMEOUT)
        .build();

    match agent
        .post(&url)
        .set("authorization", &authz)
        .set("content-type", "application/json")
        .send_json(&body)
    {
        Ok(resp) => {
            if resp.status() != 200 {
                return Err(SpawnTicketError::HttpStatus(resp.status()));
            }
            let parsed: SpawnTicketResponse =
                read_bounded_json(resp).ok_or(SpawnTicketError::InvalidResponse)?;
            if parsed.spawn_ticket.trim().is_empty() {
                return Err(SpawnTicketError::InvalidResponse);
            }
            Ok(parsed.spawn_ticket)
        }
        Err(ureq::Error::Status(code, _resp)) => match code {
            401 => Err(SpawnTicketError::Unauthorized),
            403 => Err(SpawnTicketError::Forbidden),
            429 => Err(SpawnTicketError::RateLimited),
            _ => Err(SpawnTicketError::HttpStatus(code)),
        },
        Err(ureq::Error::Transport(_)) => Err(SpawnTicketError::Transport),
    }
}
