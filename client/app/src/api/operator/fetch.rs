//! HTTP probe and pure cross-check evaluation for `GET /api/v1/operator` (s-966).

use std::io::Read;
use std::time::Duration;

use serde::Deserialize;

use super::{
    OperatorFailureKind, OperatorFetchOutcome, PreConnectDecision, PreConnectFailure,
    PreConnectMismatch, PreConnectUnconfirmed, PublicOperatorInfo, OPERATOR_SCHEMA_VERSION,
    PRE_CONNECT_TIMEOUT,
};
use crate::api::auth::OperatorIdentity;

/// Hard ceiling for `GET /api/v1/operator` response body size (defensive cap).
const MAX_OPERATOR_BODY_BYTES: u64 = 16 * 1024;

#[derive(Deserialize)]
struct RawPublicOperator {
    schema_version: u32,
    #[serde(default)]
    operator_id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    handle_domain: String,
}

/// Parse `GET /api/v1/operator` `200` body into [`OperatorFetchOutcome`].
pub fn parse_public_operator_body(body: &str) -> OperatorFetchOutcome {
    let raw: RawPublicOperator = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(err) => return OperatorFetchOutcome::InvalidResponse(format!("malformed JSON: {err}")),
    };
    let info = PublicOperatorInfo {
        schema_version: raw.schema_version,
        operator_id: raw.operator_id.trim().to_ascii_lowercase(),
        display_name: raw.display_name.trim().to_string(),
        handle_domain: raw.handle_domain.trim().to_ascii_lowercase(),
    };
    if info.schema_version != OPERATOR_SCHEMA_VERSION {
        return OperatorFetchOutcome::Ok(info);
    }
    if info.operator_id.is_empty() || info.display_name.is_empty() || info.handle_domain.is_empty()
    {
        return OperatorFetchOutcome::InvalidResponse(
            "missing operator_id, display_name, or handle_domain".to_string(),
        );
    }
    OperatorFetchOutcome::Ok(info)
}

/// Fetch `GET {base_url}/api/v1/operator` with zero redirects and a strict timeout.
pub fn fetch_operator_info(base_url: &str, timeout: Duration) -> OperatorFetchOutcome {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::ConnectionFailed);
    }
    let url = format!("{base}/api/v1/operator");
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(timeout)
        .build();
    match agent.get(&url).set("accept", "application/json").call() {
        Ok(resp) => {
            let status = resp.status();
            if status != 200 {
                return classify_status(status);
            }
            let mut buf = String::new();
            let mut reader = resp.into_reader().take(MAX_OPERATOR_BODY_BYTES + 1);
            if let Err(err) = reader.read_to_string(&mut buf) {
                return match err.kind() {
                    std::io::ErrorKind::InvalidData => {
                        OperatorFetchOutcome::InvalidResponse(format!("invalid UTF-8 body: {err}"))
                    }
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                        OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::Timeout)
                    }
                    _ => {
                        OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::ConnectionFailed)
                    }
                };
            }
            if buf.len() as u64 > MAX_OPERATOR_BODY_BYTES {
                return OperatorFetchOutcome::InvalidResponse("response too large".to_string());
            }
            parse_public_operator_body(&buf)
        }
        Err(ureq::Error::Status(status, _)) => classify_status(status),
        Err(ureq::Error::Transport(t)) => {
            OperatorFetchOutcome::ServiceFailure(classify_transport_error(&t))
        }
    }
}

fn classify_status(status: u16) -> OperatorFetchOutcome {
    match status {
        404 => OperatorFetchOutcome::NotConfigured,
        429 => OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::RateLimited),
        300..=399 => OperatorFetchOutcome::RedirectRejected { status },
        500..=599 => OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::ServerError(status)),
        other => OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::HttpStatus(other)),
    }
}

fn classify_transport_error(transport: &ureq::Transport) -> OperatorFailureKind {
    let timed_out_io = std::error::Error::source(transport)
        .and_then(|s| s.downcast_ref::<std::io::Error>())
        .is_some_and(|e| {
            matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            )
        });
    let msg = transport.message().unwrap_or_default().to_ascii_lowercase();
    if timed_out_io || msg.contains("timed out") || msg.contains("timeout") {
        OperatorFailureKind::Timeout
    } else {
        OperatorFailureKind::ConnectionFailed
    }
}

/// Pure evaluation of Auth, World, and Assets `GET /api/v1/operator` results against saved `operator_id`.
pub fn evaluate_pre_connect(
    auth_outcome: OperatorFetchOutcome,
    world_outcome: OperatorFetchOutcome,
    assets_outcome: OperatorFetchOutcome,
    expected_operator_id: Option<&str>,
) -> PreConnectDecision {
    let triples = [
        ("auth", &auth_outcome),
        ("world", &world_outcome),
        ("assets", &assets_outcome),
    ];
    for (service, outcome) in triples {
        match outcome {
            OperatorFetchOutcome::RedirectRejected { status } => {
                return PreConnectDecision::Mismatch(PreConnectMismatch::RedirectRejected {
                    service,
                    status: *status,
                });
            }
            OperatorFetchOutcome::Ok(info) if info.schema_version != OPERATOR_SCHEMA_VERSION => {
                return PreConnectDecision::Mismatch(PreConnectMismatch::UnknownSchemaVersion {
                    service,
                    schema_version: info.schema_version,
                });
            }
            _ => {}
        }
    }
    for (service, outcome) in triples {
        if let OperatorFetchOutcome::ServiceFailure(kind) = outcome {
            return PreConnectDecision::Failure(PreConnectFailure {
                service,
                kind: *kind,
            });
        }
    }
    for (service, outcome) in triples {
        match outcome {
            OperatorFetchOutcome::NotConfigured => {
                return PreConnectDecision::Unconfirmed(
                    PreConnectUnconfirmed::ServerNotConfigured { service },
                );
            }
            OperatorFetchOutcome::EndpointUnset => {
                return PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::EndpointUnset {
                    service,
                });
            }
            _ => {}
        }
    }
    for (service, outcome) in triples {
        if let OperatorFetchOutcome::InvalidResponse(reason) = outcome {
            return PreConnectDecision::Mismatch(PreConnectMismatch::InvalidPayload {
                service,
                reason: reason.clone(),
            });
        }
    }
    let (
        OperatorFetchOutcome::Ok(auth_info),
        OperatorFetchOutcome::Ok(world_info),
        OperatorFetchOutcome::Ok(assets_info),
    ) = (auth_outcome, world_outcome, assets_outcome)
    else {
        return PreConnectDecision::Failure(PreConnectFailure {
            service: "auth",
            kind: OperatorFailureKind::ConnectionFailed,
        });
    };
    if auth_info.operator_id != world_info.operator_id {
        return PreConnectDecision::Mismatch(PreConnectMismatch::AuthWorldDisagree {
            auth_operator_id: auth_info.operator_id,
            world_operator_id: world_info.operator_id,
        });
    }
    if auth_info.operator_id != assets_info.operator_id {
        return PreConnectDecision::Mismatch(PreConnectMismatch::AssetsOperatorDisagree {
            auth_world_operator_id: auth_info.operator_id,
            assets_operator_id: assets_info.operator_id,
        });
    }
    let Some(observed) = OperatorIdentity::new(
        auth_info.operator_id,
        auth_info.display_name,
        auth_info.handle_domain,
    ) else {
        return PreConnectDecision::Mismatch(PreConnectMismatch::InvalidPayload {
            service: "auth",
            reason: "empty operator fields".to_string(),
        });
    };
    match expected_operator_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => {
            PreConnectDecision::Unconfirmed(PreConnectUnconfirmed::NoSavedOperatorId { observed })
        }
        Some(exp) if !exp.eq_ignore_ascii_case(&observed.operator_id) => {
            PreConnectDecision::Mismatch(PreConnectMismatch::SavedOperatorDisagree {
                expected_operator_id: exp.to_ascii_lowercase(),
                observed_operator_id: observed.operator_id,
                observed_display_name: observed.display_name,
                observed_handle_domain: observed.handle_domain,
            })
        }
        Some(_) => PreConnectDecision::Verified { operator: observed },
    }
}

/// Probe Auth, World, and configured Assets `GET /api/v1/operator` in parallel with `timeout`.
///
/// An empty/whitespace-only `assets_url` is classified as [`OperatorFetchOutcome::EndpointUnset`]
/// (resulting in [`PreConnectDecision::Unconfirmed`], distinct from transport failure) without
/// issuing any HTTP request.
pub fn verify_pre_connect_with_timeout(
    auth_url: &str,
    world_url: &str,
    assets_url: &str,
    expected_operator_id: Option<&str>,
    timeout: Duration,
) -> PreConnectDecision {
    let fallback = OperatorFetchOutcome::ServiceFailure(OperatorFailureKind::ConnectionFailed);
    let assets_trimmed = assets_url.trim();
    let (auth_out, world_out, assets_out) = std::thread::scope(|s| {
        let a = s.spawn(|| fetch_operator_info(auth_url, timeout));
        let w = s.spawn(|| fetch_operator_info(world_url, timeout));
        let assets_handle = if assets_trimmed.is_empty() {
            None
        } else {
            Some(s.spawn(|| fetch_operator_info(assets_trimmed, timeout)))
        };
        let auth_res = a.join().unwrap_or_else(|_| fallback.clone());
        let world_res = w.join().unwrap_or_else(|_| fallback.clone());
        let assets_res = match assets_handle {
            Some(handle) => handle.join().unwrap_or(fallback),
            None => OperatorFetchOutcome::EndpointUnset,
        };
        (auth_res, world_res, assets_res)
    });
    evaluate_pre_connect(auth_out, world_out, assets_out, expected_operator_id)
}

/// Probe Auth, World, and configured Assets `GET /api/v1/operator` using the standard 3-second timeout.
pub fn verify_pre_connect(
    auth_url: &str,
    world_url: &str,
    assets_url: &str,
    expected_operator_id: Option<&str>,
) -> PreConnectDecision {
    verify_pre_connect_with_timeout(
        auth_url,
        world_url,
        assets_url,
        expected_operator_id,
        PRE_CONNECT_TIMEOUT,
    )
}
