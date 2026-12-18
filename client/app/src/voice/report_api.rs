//! world-server voice-report HTTP helper (x0154).
//!
//! Wire contract: `world-server/lib/world_web/controllers/voice_report_controller.ex`
//! (`POST /api/v1/moderation/voice_reports?room_id&target_sub&reason&request_id`, Bearer auth JWT,
//! body = raw `VoiceReportClip` protobuf or empty for a report without audio).
//!
//! Guarantees:
//! - [`submit`] sends **exactly** the bytes it is given, once per call, with the caller's
//!   `request_id`. Reusing the same `request_id` and body is what makes a retry idempotent on the
//!   server (`(reporter_sub, request_id)` + content fingerprint); this module never regenerates
//!   either, so a retry cannot create a second case.
//! - The Bearer token goes only to the configured world URL; neither token nor body is logged or
//!   copied into an error message.
//! - A failure carries a short, user-showable summary and a `retryable` verdict: transport errors
//!   and `401/408/429/5xx` are retryable (the next attempt re-reads the token); other statuses
//!   are final for this content.
//! - A body above [`MAX_BODY_BYTES`] is refused locally, before any request.
//!
//! Non-guarantees: that a failed attempt was not in fact accepted (a lost response looks like a
//! transport error; the idempotent retry resolves that), token refresh, server-side rate limits.

use std::time::Duration;

use serde::Deserialize;

/// Matches the server's default `:voice_report_max_body_bytes` (4 MiB). A larger body would be
/// refused with 413 after being uploaded; refuse it before.
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// A clip of up to 60 s is a few hundred KiB; the budget covers a slow uplink without pinning the
/// worker thread forever.
const HTTP_TIMEOUT: Duration = Duration::from_secs(45);

/// Parameters of one report request (everything except the body).
#[derive(Clone, Copy)]
pub struct ReportRequest<'a> {
    pub world_url: &'a str,
    pub access_token: &'a str,
    pub room_id: &'a str,
    pub target_sub: &'a str,
    /// Wire reason string (see `crate::voice::report::Reason::wire`).
    pub reason: &'a str,
    /// Client-chosen idempotency key (8-64 chars `[A-Za-z0-9_.-]`).
    pub request_id: &'a str,
}

impl std::fmt::Debug for ReportRequest<'_> {
    // `access_token` is a bearer credential: it never reaches a log line.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReportRequest")
            .field("world_url", &self.world_url)
            .field("room_id", &self.room_id)
            .field("target_sub", &self.target_sub)
            .field("reason", &self.reason)
            .field("request_id", &self.request_id)
            .finish_non_exhaustive()
    }
}

/// What the server answered for an accepted report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub report_id: Option<String>,
    pub has_clip: bool,
    /// Server-side integrity label of the attachment (`verified`, `incomplete`, ...).
    pub integrity: Option<String>,
}

/// A failed attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitFailure {
    /// Another attempt with the same request may succeed.
    pub retryable: bool,
    /// One short line for the user (no token, no body).
    pub summary: String,
}

#[derive(Debug, Deserialize)]
struct CreatedBody {
    report: Option<CreatedReport>,
}

#[derive(Debug, Deserialize)]
struct CreatedReport {
    report_id: Option<String>,
    #[serde(default)]
    has_clip: bool,
    integrity: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    error: Option<String>,
    reason: Option<String>,
}

/// Send one report. `body` is the encoded `VoiceReportClip`, or empty for no audio.
pub fn submit(req: &ReportRequest<'_>, body: &[u8]) -> Result<Receipt, SubmitFailure> {
    if body.len() > MAX_BODY_BYTES {
        return Err(SubmitFailure {
            retryable: false,
            summary: format!(
                "attachment too large ({} KiB, limit {} KiB)",
                body.len() / 1024,
                MAX_BODY_BYTES / 1024
            ),
        });
    }
    let base = req.world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/moderation/voice_reports");
    let authz = format!("Bearer {}", req.access_token);
    let result = ureq::post(&url)
        .query("room_id", req.room_id)
        .query("target_sub", req.target_sub)
        .query("reason", req.reason)
        .query("request_id", req.request_id)
        .set("authorization", &authz)
        .set("content-type", "application/octet-stream")
        .timeout(HTTP_TIMEOUT)
        .send_bytes(body);
    match result {
        Ok(resp) => {
            let parsed: Option<CreatedBody> = resp.into_json().ok();
            let report = parsed.and_then(|b| b.report);
            Ok(Receipt {
                // A custom world server controls these strings and they are painted.
                report_id: report
                    .as_ref()
                    .and_then(|r| r.report_id.as_deref())
                    .map(sanitize),
                has_clip: report.as_ref().is_some_and(|r| r.has_clip),
                integrity: report
                    .and_then(|r| r.integrity)
                    .map(|s| sanitize(&s))
                    .filter(|s| !s.is_empty()),
            })
        }
        Err(ureq::Error::Status(code, resp)) => {
            let parsed: Option<ErrorBody> = resp.into_json().ok();
            Err(failure_for_status(code, parsed.as_ref()))
        }
        Err(_) => Err(SubmitFailure {
            retryable: true,
            summary: "could not reach the world server".to_owned(),
        }),
    }
}

fn retryable_status(code: u16) -> bool {
    matches!(code, 401 | 408 | 429 | 500 | 502 | 503 | 504)
}

fn failure_for_status(code: u16, body: Option<&ErrorBody>) -> SubmitFailure {
    let error = body.and_then(|b| b.error.as_deref()).unwrap_or("");
    let reason = body.and_then(|b| b.reason.as_deref()).unwrap_or("");
    let text = match (code, error) {
        (_, "no_shared_issuance") => {
            "the server has no record of you and this person in the same session".to_owned()
        }
        (_, "clip_rejected") if !reason.is_empty() => {
            format!("the voice attachment was rejected ({})", sanitize(reason))
        }
        (_, "clip_rejected") => "the voice attachment was rejected".to_owned(),
        (_, "request_id_conflict") => {
            "this report id was already used for different content".to_owned()
        }
        (_, "report_closed") => "this report was already closed".to_owned(),
        (_, "verification_busy") => "the server is busy verifying other reports".to_owned(),
        (_, "invalid_target") => "this person cannot be reported".to_owned(),
        (401, _) => "sign-in expired".to_owned(),
        (413, _) => "attachment too large".to_owned(),
        (429, _) => "too many reports - wait a moment".to_owned(),
        (_, e) if !e.is_empty() => format!("rejected ({code} {})", sanitize(e)),
        _ => format!("rejected ({code})"),
    };
    SubmitFailure {
        retryable: retryable_status(code),
        summary: text,
    }
}

/// Server strings are shown to the user: keep them short and printable.
fn sanitize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
        .take(40)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    /// What the fake server saw: request line, authorization header, body bytes.
    type Seen = (String, String, Vec<u8>);

    fn fake_world(replies: Vec<(u16, String)>) -> (String, mpsc::Receiver<Seen>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for (status, body) in replies {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut request_line = String::new();
                reader.read_line(&mut request_line).expect("request line");
                let (mut authz, mut len) = (String::new(), 0usize);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header");
                    let line = line.trim_end().to_owned();
                    if line.is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("authorization:") {
                        authz = v.trim().to_owned();
                    } else if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().expect("len");
                    }
                }
                let mut payload = vec![0u8; len];
                reader.read_exact(&mut payload).expect("body");
                let _ = tx.send((request_line.trim_end().to_owned(), authz, payload));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (format!("http://{addr}/"), rx)
    }

    fn req<'a>(url: &'a str) -> ReportRequest<'a> {
        ReportRequest {
            world_url: url,
            access_token: "tok-1",
            room_id: "room-a",
            target_sub: "bob_1",
            reason: "harassment",
            request_id: "req-0001.abcdef",
        }
    }

    #[test]
    fn sends_params_bearer_and_the_exact_body_and_parses_the_receipt() {
        let (url, rx) = fake_world(vec![(
            201,
            r#"{"report":{"report_id":"r-1","has_clip":true,"integrity":"verified"}}"#.into(),
        )]);
        let body = vec![1u8, 2, 3, 250];
        let got = submit(&req(&url), &body).expect("accepted");
        assert_eq!(
            got,
            Receipt {
                report_id: Some("r-1".into()),
                has_clip: true,
                integrity: Some("verified".into()),
            }
        );
        let (line, authz, payload) = rx.recv().expect("request");
        assert!(
            line.starts_with("POST /api/v1/moderation/voice_reports?"),
            "{line}"
        );
        for part in [
            "room_id=room-a",
            "target_sub=bob_1",
            "reason=harassment",
            "request_id=req-0001.abcdef",
        ] {
            assert!(line.contains(part), "{part} in {line}");
        }
        assert_eq!(authz, "bearer tok-1");
        assert_eq!(payload, body);
    }

    #[test]
    fn a_report_without_audio_sends_an_empty_body() {
        let (url, rx) = fake_world(vec![(201, r#"{"report":{"has_clip":false}}"#.into())]);
        let got = submit(&req(&url), &[]).expect("accepted");
        assert!(!got.has_clip);
        assert!(rx.recv().expect("request").2.is_empty());
    }

    #[test]
    fn a_retry_resends_the_same_request_id_and_body() {
        let (url, rx) = fake_world(vec![
            (503, r#"{"error":"voice_clip_store_unavailable"}"#.into()),
            (201, r#"{"report":{"report_id":"r-1"}}"#.into()),
        ]);
        let body = vec![9u8; 64];
        let first = submit(&req(&url), &body).expect_err("first attempt fails");
        assert!(first.retryable);
        submit(&req(&url), &body).expect("retry accepted");
        let a = rx.recv().unwrap();
        let b = rx.recv().unwrap();
        assert_eq!(a.0, b.0, "same request line (and request_id)");
        assert_eq!(a.2, b.2);
    }

    #[test]
    fn statuses_map_to_retryable_and_final_failures() {
        for (status, body, retryable) in [
            (429, r#"{"error":"rate_limited"}"#, true),
            (503, r#"{"error":"verification_busy"}"#, true),
            (401, r#"{"error":"invalid_token"}"#, true),
            (409, r#"{"error":"request_id_conflict"}"#, false),
            (409, r#"{"error":"report_closed"}"#, false),
            (413, r#"{"error":"payload_too_large"}"#, false),
            (422, r#"{"error":"no_shared_issuance"}"#, false),
            (
                422,
                r#"{"error":"clip_rejected","reason":"stream_bad_sig"}"#,
                false,
            ),
            (404, "not json", false),
        ] {
            let (url, _rx) = fake_world(vec![(status, body.into())]);
            let err = submit(&req(&url), &[]).expect_err("not accepted");
            assert_eq!(err.retryable, retryable, "{status} {body}");
            assert!(!err.summary.is_empty());
        }
    }

    #[test]
    fn failure_text_names_the_cause_without_echoing_the_token() {
        let (url, _rx) = fake_world(vec![(422, r#"{"error":"no_shared_issuance"}"#.into())]);
        let err = submit(&req(&url), &[]).expect_err("rejected");
        assert!(err.summary.contains("same session"), "{}", err.summary);
        assert!(!err.summary.contains("tok-1"));
        let (url, _rx) = fake_world(vec![(
            422,
            r#"{"error":"clip_rejected","reason":"bad <b>sig</b>\n"}"#.into(),
        )]);
        let err = submit(&req(&url), &[]).expect_err("rejected");
        assert!(err.summary.contains("bad bsigb"), "{}", err.summary);
    }

    #[test]
    fn an_oversized_body_is_refused_before_any_request() {
        let (url, rx) = fake_world(vec![(201, "{}".into())]);
        let body = vec![0u8; MAX_BODY_BYTES + 1];
        let err = submit(&req(&url), &body).expect_err("too large");
        assert!(!err.retryable);
        assert!(rx.try_recv().is_err(), "nothing was sent");
    }

    #[test]
    fn an_unreachable_server_is_retryable() {
        let err = submit(&req("http://127.0.0.1:9/"), &[]).expect_err("down");
        assert!(err.retryable);
    }
}
