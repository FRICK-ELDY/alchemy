//! x0157 — Web Guest allocate（案 A′）: CSR + WT ticket → 拠点 CA 署名.
//!
//! # Guarantees
//! - `POST /v1/wt/allocate` requires `wt_ticket` + `csr_pem` + binding `room_id` / `wire_cap`.
//! - Ticket verified via world JWKS + [`alchemy_protocol::wt_ticket`] (no local claim copy).
//! - Mismatch on `room_id` / `wire_cap` / `role` / `aud` → no signature (4xx).
//! - Guest cert CN stays `alchemy-guest` (WAN ACL); identity in Subject `UID` / `serialNumber`.
//! - Ticket `jti` is logged for audit (not as a metrics label value).
//!
//! # Non-guarantees
//! - Native Allocation `/v1/allocate` retirement; Kick/revoke ([x015c]).
//! - Gateway / Zenoh runtime wiring ([x0158]).
//! - `session_sk` PoP (Gateway control Stream owns D12 proof; this endpoint is
//!   Gateway-facing / loopback — see trust-boundary). `lease_renew` still requires a
//!   prior jti reservation on this agent.

use std::collections::BTreeMap;
use std::net::TcpStream;
use std::time::{SystemTime, UNIX_EPOCH};

use alchemy_protocol::wt_ticket::{validate_claims, ClaimTimeMode, RejectReason, ValidateOpts};
use anyhow::{anyhow, Result};
use jsonwebtoken::{decode, Algorithm, Validation};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::capacity::CapacityError;
use crate::metrics::RelayMetrics;
use crate::throughput::ThroughputError;
use crate::{
    write_http, write_http_retry_after, AgentState, CERT_TTL_SECS, CN_GUEST, ISSUER, MAX_BODY_BYTES,
};

/// Verified WT ticket fields needed for allocate / audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WtTicketClaims {
    pub sub: String,
    pub room_id: String,
    pub wire_cap: String,
    pub role: String,
    pub jti: String,
    pub spk_hash: Option<String>,
}

#[derive(Debug, Deserialize)]
struct WtAllocateRequest {
    #[serde(default)]
    wt_ticket: Option<String>,
    #[serde(default)]
    csr_pem: Option<String>,
    /// Binding: must equal ticket `room_id` (other-room CSR hole).
    #[serde(default)]
    room_id: Option<String>,
    /// Binding: must equal ticket `wire_cap`.
    #[serde(default)]
    wire_cap: Option<String>,
    /// x015d: re-allocate under the same ticket within `renewable_until`.
    #[serde(default)]
    lease_renew: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WtAllocateResponse {
    pub role: String,
    pub room_id: String,
    pub wire_cap: String,
    pub cert_pem: String,
    pub ca_pem: String,
    pub expires_in: u64,
    /// Role CN for zenohd ACL (`alchemy-guest`).
    pub cn: String,
    pub sub: String,
    pub ticket_jti: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spk_hash: Option<String>,
}

/// Build OpenSSL `-subj` for WT guest cert.
///
/// Policy (x0157 / D4c): CN remains [`CN_GUEST`] for WAN ACL exact match; `sub` is
/// `UID`, and `spk_hash` (when present) is `serialNumber`. Rejects DN-unsafe chars.
pub fn wt_guest_subject(sub: &str, spk_hash: Option<&str>) -> Result<String> {
    ensure_dn_safe(sub, "sub")?;
    let mut s = format!("/CN={CN_GUEST}/UID={sub}");
    if let Some(h) = spk_hash {
        ensure_dn_safe(h, "spk_hash")?;
        s.push_str("/serialNumber=");
        s.push_str(h);
    }
    Ok(s)
}

fn ensure_dn_safe(value: &str, field: &str) -> Result<()> {
    if value.is_empty() {
        return Err(anyhow!("{field} empty for cert subject"));
    }
    if value.bytes().any(|b| {
        b == b'/'
            || b == b'='
            || b == b'\\'
            || b == 0
            || b.is_ascii_control()
            || b == b'+'
            || b == b','
    }) {
        return Err(anyhow!("{field} has DN-unsafe characters"));
    }
    Ok(())
}

fn claim_str<'a>(claims: &'a BTreeMap<String, Value>, key: &str) -> Result<&'a str, RejectReason> {
    match claims.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        _ => Err(RejectReason::MissingClaim),
    }
}

/// Finish claims with an explicit time mode (initial vs lease renew).
pub fn finish_wt_claims_mode(
    claims: &BTreeMap<String, Value>,
    wt_endpoint: &str,
    now_unix: i64,
    time_mode: ClaimTimeMode,
) -> Result<WtTicketClaims, RejectReason> {
    validate_claims(
        claims,
        &ValidateOpts {
            wt_endpoint,
            now_unix,
            time_mode,
        },
    )?;
    let sub = claim_str(claims, "sub")?.to_string();
    let room_id = claim_str(claims, "room_id")?.to_string();
    let wire_cap = claim_str(claims, "wire_cap")?.to_string();
    let role = claim_str(claims, "role")?.to_string();
    let jti = claim_str(claims, "jti")?.to_string();
    let spk_hash = match claims.get("spk_hash") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    Ok(WtTicketClaims {
        sub,
        room_id,
        wire_cap,
        role,
        jti,
        spk_hash,
    })
}

impl AgentState {
    /// Verify compact WT ticket JWT (world JWKS + protocol claim contract).
    pub fn verify_wt_ticket(&self, token: &str) -> Result<WtTicketClaims> {
        self.verify_wt_ticket_mode(token, ClaimTimeMode::FreshExp)
    }

    /// Verify WT ticket with initial or lease-renew time rules (x015d).
    pub fn verify_wt_ticket_mode(
        &self,
        token: &str,
        time_mode: ClaimTimeMode,
    ) -> Result<WtTicketClaims> {
        let key = self.decoding_key_for_jwt(token)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[ISSUER]);
        // `aud` is Gateway URI — checked by protocol validate_claims against wt_endpoint.
        validation.validate_aud = false;
        validation.validate_exp = false;

        let data = decode::<BTreeMap<String, Value>>(token, &key, &validation)
            .map_err(|e| anyhow!("wt ticket verify: {e}"))?;
        let mut claims = data.claims;
        if let Some(Value::Array(arr)) = claims.get("aud").cloned() {
            if let Some(Value::String(s)) = arr.first() {
                claims.insert("aud".into(), Value::String(s.clone()));
            }
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        finish_wt_claims_mode(&claims, &self.wt_endpoint, now, time_mode)
            .map_err(|r| anyhow!("wt ticket claims: {}", r.as_str()))
    }
}

/// Handle `POST /v1/wt/allocate` after headers/body are buffered (same limits as allocate).
pub fn handle_wt_allocate(
    stream: &mut TcpStream,
    state: &AgentState,
    body: &[u8],
    metrics: &RelayMetrics,
) -> Result<()> {
    if body.len() > MAX_BODY_BYTES {
        return write_http(stream, 413, "{\"error\":\"too_large\"}");
    }
    let req: WtAllocateRequest = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => {
            metrics.inc_wt_allocate_err();
            return write_http(stream, 400, "{\"error\":\"invalid_json\"}");
        }
    };

    let ticket_raw = req.wt_ticket.as_deref().unwrap_or("").trim();
    if ticket_raw.is_empty() {
        metrics.inc_wt_allocate_err();
        return write_http(stream, 400, "{\"error\":\"wt_ticket_required\"}");
    }

    let csr_pem = req.csr_pem.as_deref().unwrap_or("").trim();
    if csr_pem.is_empty() {
        metrics.inc_wt_allocate_err();
        return write_http(stream, 400, "{\"error\":\"csr_pem_required\"}");
    }
    if !csr_pem.contains("BEGIN CERTIFICATE REQUEST") {
        metrics.inc_wt_allocate_err();
        return write_http(stream, 400, "{\"error\":\"invalid_csr_pem\"}");
    }

    let want_room = req.room_id.as_deref().unwrap_or("").trim();
    let want_wire = req.wire_cap.as_deref().unwrap_or("").trim();
    if want_room.is_empty() {
        metrics.inc_wt_allocate_err();
        return write_http(stream, 400, "{\"error\":\"room_id_required\"}");
    }
    if want_wire.is_empty() {
        metrics.inc_wt_allocate_err();
        return write_http(stream, 400, "{\"error\":\"wire_cap_required\"}");
    }

    let time_mode = if req.lease_renew {
        ClaimTimeMode::WithinRenewable
    } else {
        ClaimTimeMode::FreshExp
    };
    let claims = match state.verify_wt_ticket_mode(ticket_raw, time_mode) {
        Ok(c) => c,
        Err(e) => {
            log::warn!("wt allocate deny: {e:#}");
            metrics.inc_wt_allocate_err();
            return write_http(stream, 401, "{\"error\":\"invalid_wt_ticket\"}");
        }
    };

    if claims.room_id != want_room {
        log::warn!(
            "wt allocate deny: room_id mismatch ticket={} request={} jti={}",
            claims.room_id,
            want_room,
            claims.jti
        );
        metrics.inc_wt_allocate_err();
        return write_http(stream, 400, "{\"error\":\"room_id_mismatch\"}");
    }
    if claims.wire_cap != want_wire {
        log::warn!("wt allocate deny: wire_cap mismatch jti={}", claims.jti);
        metrics.inc_wt_allocate_err();
        return write_http(stream, 400, "{\"error\":\"wire_cap_mismatch\"}");
    }
    // Defense in depth (protocol already requires guest).
    if claims.role != "guest" {
        metrics.inc_wt_allocate_err();
        return write_http(stream, 401, "{\"error\":\"invalid_wt_ticket\"}");
    }

    let peer_ip = match stream.peer_addr() {
        Ok(a) => a.ip(),
        Err(e) => {
            log::warn!("wt allocate deny: peer_addr unavailable: {e}");
            metrics.inc_wt_allocate_err();
            return write_http(stream, 503, "{\"error\":\"peer_unavailable\"}");
        }
    };
    match state.hit_throughput(&claims.sub, peer_ip) {
        Ok(()) => {}
        Err(ThroughputError::Limited {
            axis,
            retry_after_secs,
        }) => {
            // Count on WT series only (do not mix into native allocate_throttled_total).
            metrics.inc_wt_allocate_err();
            log::warn!(
                "wt allocate throttle axis={} ticket_jti={} retry_after={retry_after_secs}",
                axis.as_str(),
                claims.jti
            );
            return write_http_retry_after(
                stream,
                429,
                "{\"error\":\"rate_limited\"}",
                retry_after_secs,
            );
        }
        Err(ThroughputError::LockPoisoned) => {
            log::error!("wt allocate deny: throughput lock poisoned");
            metrics.inc_wt_allocate_err();
            return write_http(stream, 503, "{\"error\":\"internal_error\"}");
        }
    }

    let jti_result = if req.lease_renew {
        state.allow_jti_lease_renew(&claims.jti)
    } else {
        state.try_reserve_jti(&claims.jti)
    };
    if let Err(e) = jti_result {
        log::warn!("wt allocate deny: {e:#} ticket_jti={}", claims.jti);
        metrics.inc_wt_allocate_err();
        let err = if req.lease_renew {
            "{\"error\":\"jti_renew_denied\"}"
        } else {
            "{\"error\":\"jti_reused\"}"
        };
        return write_http(stream, 401, err);
    }

    let capacity_result = if req.lease_renew {
        state.renew_capacity(&claims.jti)
    } else {
        state.try_acquire_capacity(&claims.jti)
    };
    let acquired = match capacity_result {
        Ok(acq) => {
            metrics.set_active_allocations(acq.active as u64);
            if acq.soft_exceeded {
                log::warn!(
                    "wt allocate capacity soft limit exceeded active={} room_id={} ticket_jti={}",
                    acq.active,
                    claims.room_id,
                    claims.jti
                );
            }
            acq
        }
        Err(CapacityError::HardLimitReached {
            active,
            hard_limit,
            retry_after_secs,
        }) => {
            if !req.lease_renew {
                state.release_jti(&claims.jti);
            }
            metrics.set_active_allocations(active as u64);
            metrics.inc_rejected_capacity();
            metrics.inc_wt_allocate_err();
            log::warn!(
                "wt allocate capacity rejected active={active} hard_limit={hard_limit} ticket_jti={} retry_after={retry_after_secs}",
                claims.jti
            );
            return write_http_retry_after(
                stream,
                429,
                "{\"error\":\"capacity_exceeded\"}",
                retry_after_secs,
            );
        }
        Err(CapacityError::LockPoisoned) => {
            if !req.lease_renew {
                state.release_jti(&claims.jti);
            }
            log::error!("wt allocate deny: capacity lock poisoned");
            metrics.inc_wt_allocate_err();
            return write_http(stream, 503, "{\"error\":\"internal_error\"}");
        }
    };

    // On initial allocate failure, free jti and capacity so the client can retry.
    // On lease_renew failure, keep jti reservation (so later renewals remain allowed)
    // but restore capacity to its exact prior expiration (or remove if newly re-acquired),
    // using CAS on `acquired.expires_at` so a concurrent successful renew is not clobbered.
    let rollback_alloc = |state: &AgentState, jti: &str, lease_renew: bool| {
        let active = if lease_renew {
            state.rollback_renew_capacity(jti, acquired.expires_at, acquired.prior_expires_at)
        } else {
            state.release_jti(jti);
            state.release_capacity(jti)
        };
        metrics.set_active_allocations(active as u64);
    };

    let subj = match wt_guest_subject(&claims.sub, claims.spk_hash.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            rollback_alloc(state, &claims.jti, req.lease_renew);
            log::warn!("wt allocate deny: subject: {e:#}");
            metrics.inc_wt_allocate_err();
            return write_http(stream, 400, "{\"error\":\"invalid_identity\"}");
        }
    };

    let (cert_pem, ca_pem) = match state.sign_csr_with_subj(csr_pem, &subj) {
        Ok(v) => v,
        Err(e) => {
            rollback_alloc(state, &claims.jti, req.lease_renew);
            log::error!("wt cert issue: {e:#} ticket_jti={}", claims.jti);
            metrics.inc_wt_allocate_err();
            return write_http(stream, 500, "{\"error\":\"cert_issue_failed\"}");
        }
    };

    let ticket_jti = claims.jti.clone();
    let resp = WtAllocateResponse {
        role: claims.role,
        room_id: claims.room_id,
        wire_cap: claims.wire_cap,
        cert_pem,
        ca_pem,
        expires_in: CERT_TTL_SECS,
        cn: CN_GUEST.to_string(),
        sub: claims.sub,
        ticket_jti: ticket_jti.clone(),
        spk_hash: claims.spk_hash,
    };
    let body = match serde_json::to_string(&resp) {
        Ok(b) => b,
        Err(e) => {
            rollback_alloc(state, &claims.jti, req.lease_renew);
            metrics.inc_wt_allocate_err();
            return Err(e.into());
        }
    };
    match write_http(stream, 200, &body) {
        Ok(()) => {
            metrics.inc_wt_allocate_ok();
            log::info!(
                "wt allocate ok ticket_jti={ticket_jti} room_id={} sub_len={} cn={}",
                resp.room_id,
                resp.sub.len(),
                resp.cn
            );
            Ok(())
        }
        Err(e) => {
            rollback_alloc(state, &claims.jti, req.lease_renew);
            metrics.inc_wt_allocate_err();
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests;
