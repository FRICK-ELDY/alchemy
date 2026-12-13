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

use alchemy_protocol::wt_ticket::{
    validate_claims, ClaimTimeMode, RejectReason, ValidateOpts,
};
use anyhow::{anyhow, Result};
use jsonwebtoken::{decode, Algorithm, Validation};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// Finish claim map → [`WtTicketClaims`] after [`validate_claims`].
pub fn finish_wt_claims(
    claims: &BTreeMap<String, Value>,
    wt_endpoint: &str,
    now_unix: i64,
) -> Result<WtTicketClaims, RejectReason> {
    finish_wt_claims_mode(claims, wt_endpoint, now_unix, ClaimTimeMode::FreshExp)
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

    // On initial allocate failure, free the jti so the client can retry.
    // On lease_renew failure, **keep** the reservation — releasing would make later
    // renewals impossible until a new ticket (`allow_jti_lease_renew` requires prior jti).
    let rollback_jti = |state: &AgentState, jti: &str, lease_renew: bool| {
        if !lease_renew {
            state.release_jti(jti);
        }
    };

    let subj = match wt_guest_subject(&claims.sub, claims.spk_hash.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            rollback_jti(state, &claims.jti, req.lease_renew);
            log::warn!("wt allocate deny: subject: {e:#}");
            metrics.inc_wt_allocate_err();
            return write_http(stream, 400, "{\"error\":\"invalid_identity\"}");
        }
    };

    let (cert_pem, ca_pem) = match state.sign_csr_with_subj(csr_pem, &subj) {
        Ok(v) => v,
        Err(e) => {
            rollback_jti(state, &claims.jti, req.lease_renew);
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
            rollback_jti(state, &claims.jti, req.lease_renew);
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
            rollback_jti(state, &claims.jti, req.lease_renew);
            metrics.inc_wt_allocate_err();
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::wt_ticket::{load_shared_vectors, VECTOR_NOW_UNIX};
    use jsonwebtoken::{encode, Algorithm, DecodingKey, EncodingKey, Header};
    use serde::Serialize;
    use std::collections::HashMap;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::{Arc, Mutex, RwLock};
    use std::thread;
    use std::time::Instant;

    use crate::openssl_version;
    use crate::throughput::{SubjectThroughput, ThroughputLimits};
    use crate::{run_openssl, JtiDedupe, KeyCache};

    fn openssl_bin() -> PathBuf {
        if let Ok(p) = std::env::var("OPENSSL_BIN") {
            let bin = PathBuf::from(p);
            openssl_version::ensure_supported(&bin).expect("OPENSSL_BIN");
            return bin;
        }
        let mut cands = vec!["openssl"];
        if cfg!(windows) {
            cands.push(r"C:\Program Files\Git\usr\bin\openssl.exe");
            cands.push(r"C:\Program Files\OpenSSL-Win64\bin\openssl.exe");
        }
        for cand in cands {
            if openssl_version::ensure_supported(Path::new(cand)).is_ok() {
                return PathBuf::from(cand);
            }
        }
        panic!("no usable OpenSSL; set OPENSSL_BIN");
    }

    fn test_state(wt_endpoint: &str) -> AgentState {
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-wt-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        AgentState {
            jwks_url: "http://127.0.0.1:9/.well-known/jwks.json".into(),
            relay_id: "alchemy-official".into(),
            wt_endpoint: wt_endpoint.into(),
            client_ca_cert: work.join("missing-ca.pem"),
            client_ca_key: work.join("missing-key.pem"),
            work_dir: work.join("w"),
            cache: RwLock::new(KeyCache {
                keys: HashMap::new(),
                fetched_at: Instant::now(),
            }),
            openssl,
            cert_issue_lock: Mutex::new(()),
            in_flight: Arc::new(Mutex::new(0)),
            connections: Arc::new(Mutex::new(0)),
            jti_seen: Mutex::new(JtiDedupe::new()),
            unknown_kid_until: Mutex::new(HashMap::new()),
            throughput: Mutex::new(SubjectThroughput::new(ThroughputLimits::default())),
        }
    }

    #[test]
    fn wt_guest_subject_embeds_sub_and_spk() {
        let s = wt_guest_subject(
            "11111111-2222-3333-4444-555555555555",
            Some("66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925"),
        )
        .unwrap();
        assert!(s.starts_with(&format!("/CN={CN_GUEST}/UID=")));
        assert!(s.contains("serialNumber=66687aad"));
        assert!(wt_guest_subject("bad/sub", None).is_err());
    }

    #[test]
    fn protocol_vectors_gate_claim_finish() {
        for v in load_shared_vectors() {
            let result = finish_wt_claims(&v.claims, &v.wt_endpoint, v.now_unix);
            if v.expect_accept {
                assert!(result.is_ok(), "vector {} {:?}", v.id, result);
            } else {
                let reason = v.reason.as_deref().expect("reject reason");
                match result {
                    Err(r) => assert_eq!(r.as_str(), reason, "vector {}", v.id),
                    Ok(_) => panic!("vector {} expected reject({})", v.id, reason),
                }
            }
        }
    }

    #[derive(Serialize)]
    struct WtClaims<'a> {
        iss: &'a str,
        aud: &'a str,
        sub: &'a str,
        room_id: &'a str,
        wire_cap: &'a str,
        role: &'a str,
        jti: &'a str,
        iat: i64,
        exp: i64,
        renewable_until: i64,
        #[serde(skip_serializing_if = "Option::is_none")]
        spk_hash: Option<&'a str>,
    }

    fn rsa_pair(work: &Path, openssl: &Path) -> (EncodingKey, DecodingKey) {
        let priv_pem = work.join("jwt.key.pem");
        let pub_pem = work.join("jwt.pub.pem");
        run_openssl(
            openssl,
            &["genrsa", "-out", priv_pem.to_str().unwrap(), "2048"],
        )
        .unwrap();
        run_openssl(
            openssl,
            &[
                "rsa",
                "-in",
                priv_pem.to_str().unwrap(),
                "-pubout",
                "-out",
                pub_pem.to_str().unwrap(),
            ],
        )
        .unwrap();
        (
            EncodingKey::from_rsa_pem(&fs::read(&priv_pem).unwrap()).unwrap(),
            DecodingKey::from_rsa_pem(&fs::read(&pub_pem).unwrap()).unwrap(),
        )
    }

    fn encode_wt(encoding: &EncodingKey, claims: &WtClaims<'_>) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-kid".into());
        encode(&header, claims, encoding).unwrap()
    }

    fn post_wt(state: AgentState, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = Arc::new(state);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = crate::handle_client(stream, &st);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /v1/wt/allocate HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        client.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        resp
    }

    #[test]
    fn http_wt_allocate_400_without_ticket() {
        let state = test_state("https://gateway.example/wt");
        let resp = post_wt(
            state,
            r#"{"csr_pem":"-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----","room_id":"demo-room","wire_cap":"wirecap01abcdef"}"#,
        );
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(resp.contains("wt_ticket_required"), "{resp}");
    }

    #[test]
    fn http_wt_allocate_rejects_protocol_reject_vectors_as_jwt() {
        let endpoint = "https://gateway.example/wt";
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-wt-vec-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let (encoding, decoding) = rsa_pair(&work, &openssl);

        let state = test_state(endpoint);
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());

        // Shared vector `false_aud` claims, with wall-clock exp so JWT crypto is not the reject reason.
        let shared = load_shared_vectors()
            .into_iter()
            .find(|v| v.id == "false_aud")
            .expect("false_aud vector");
        assert_eq!(shared.now_unix, VECTOR_NOW_UNIX);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let aud = shared.claims.get("aud").and_then(|v| v.as_str()).unwrap();
        let sub = shared.claims.get("sub").and_then(|v| v.as_str()).unwrap();
        let room_id = shared
            .claims
            .get("room_id")
            .and_then(|v| v.as_str())
            .unwrap();
        let wire_cap = shared
            .claims
            .get("wire_cap")
            .and_then(|v| v.as_str())
            .unwrap();
        let false_aud = encode_wt(
            &encoding,
            &WtClaims {
                iss: ISSUER,
                aud,
                sub,
                room_id,
                wire_cap,
                role: "guest",
                jti: "tamper-aud-1",
                iat: now,
                exp: now + 300,
                renewable_until: now + 8 * 3600,
                spk_hash: None,
            },
        );
        let body = serde_json::json!({
            "wt_ticket": false_aud,
            "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
            "room_id": room_id,
            "wire_cap": wire_cap,
        })
        .to_string();
        let resp = post_wt(state, &body);
        assert!(resp.starts_with("HTTP/1.1 401"), "{resp}");
        assert!(resp.contains("invalid_wt_ticket"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_wt_allocate_401_tampered_signature() {
        let endpoint = "https://gateway.example/wt";
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-wt-tamper-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let (encoding, decoding) = rsa_pair(&work, &openssl);
        let state = test_state(endpoint);
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let mut token = encode_wt(
            &encoding,
            &WtClaims {
                iss: ISSUER,
                aud: endpoint,
                sub: "11111111-2222-3333-4444-555555555555",
                room_id: "demo-room",
                wire_cap: "wirecap01abcdef",
                role: "guest",
                jti: "tamper-sig-1",
                iat: now,
                exp: now + 300,
                renewable_until: now + 8 * 3600,
                spk_hash: None,
            },
        );
        // Flip last char of signature segment.
        if let Some(last) = token.pop() {
            token.push(if last == 'A' { 'B' } else { 'A' });
        }
        let body = serde_json::json!({
            "wt_ticket": token,
            "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
            "room_id": "demo-room",
            "wire_cap": "wirecap01abcdef",
        })
        .to_string();
        let resp = post_wt(state, &body);
        assert!(resp.starts_with("HTTP/1.1 401"), "{resp}");
        assert!(resp.contains("invalid_wt_ticket"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_wt_allocate_400_wire_cap_mismatch() {
        let endpoint = "https://gateway.example/wt";
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-wt-wire-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let (encoding, decoding) = rsa_pair(&work, &openssl);
        let state = test_state(endpoint);
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let token = encode_wt(
            &encoding,
            &WtClaims {
                iss: ISSUER,
                aud: endpoint,
                sub: "11111111-2222-3333-4444-555555555555",
                room_id: "demo-room",
                wire_cap: "wirecap01abcdef",
                role: "guest",
                jti: "wire-mismatch-1",
                iat: now,
                exp: now + 300,
                renewable_until: now + 8 * 3600,
                spk_hash: None,
            },
        );
        let body = serde_json::json!({
            "wt_ticket": token,
            "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
            "room_id": "demo-room",
            "wire_cap": "otherwirecap0001",
        })
        .to_string();
        let resp = post_wt(state, &body);
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(resp.contains("wire_cap_mismatch"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_wt_allocate_400_other_room_id() {
        let endpoint = "https://gateway.example/wt";
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-wt-room-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let (encoding, decoding) = rsa_pair(&work, &openssl);
        let state = test_state(endpoint);
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let token = encode_wt(
            &encoding,
            &WtClaims {
                iss: ISSUER,
                aud: endpoint,
                sub: "11111111-2222-3333-4444-555555555555",
                room_id: "demo-room",
                wire_cap: "wirecap01abcdef",
                role: "guest",
                jti: "room-mismatch-1",
                iat: now,
                exp: now + 300,
                renewable_until: now + 8 * 3600,
                spk_hash: None,
            },
        );
        let body = serde_json::json!({
            "wt_ticket": token,
            "csr_pem": "-----BEGIN CERTIFICATE REQUEST-----\nMII\n-----END CERTIFICATE REQUEST-----",
            "room_id": "other-room",
            "wire_cap": "wirecap01abcdef",
        })
        .to_string();
        let resp = post_wt(state, &body);
        assert!(resp.starts_with("HTTP/1.1 400"), "{resp}");
        assert!(resp.contains("room_id_mismatch"), "{resp}");
        let _ = fs::remove_dir_all(&work);
    }

    #[test]
    fn http_wt_allocate_ok_signs_guest_cert_with_identity() {
        let endpoint = "https://gateway.example/wt";
        let openssl = openssl_bin();
        let work = std::env::temp_dir().join(format!(
            "alchemy-relay-wt-ok-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&work).unwrap();
        let ca_key = work.join("ca.key.pem");
        let ca_cert = work.join("ca.cert.pem");
        run_openssl(
            &openssl,
            &[
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                ca_key.to_str().unwrap(),
                "-out",
                ca_cert.to_str().unwrap(),
                "-days",
                "1",
                "-subj",
                "/CN=alchemy-test-client-ca",
            ],
        )
        .unwrap();

        let (encoding, decoding) = rsa_pair(&work, &openssl);
        let mut state = test_state(endpoint);
        state.client_ca_cert = ca_cert.clone();
        state.client_ca_key = ca_key;
        state.work_dir = work.join("issue");
        fs::create_dir_all(&state.work_dir).unwrap();
        let mut keys = HashMap::new();
        keys.insert("test-kid".into(), decoding);
        state.install_jwks_for_test(keys, Instant::now());
        let openssl_for_check = state.openssl.clone();

        let csr_pem = {
            let key = work.join("client.key.pem");
            let csr = work.join("client.csr.pem");
            run_openssl(
                &openssl,
                &[
                    "req",
                    "-newkey",
                    "rsa:2048",
                    "-nodes",
                    "-keyout",
                    key.to_str().unwrap(),
                    "-out",
                    csr.to_str().unwrap(),
                    "-subj",
                    "/CN=alchemy-ephemeral-request",
                ],
            )
            .unwrap();
            fs::read_to_string(&csr).unwrap()
        };

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let sub = "11111111-2222-3333-4444-555555555555";
        let spk = "66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925";
        let token = encode_wt(
            &encoding,
            &WtClaims {
                iss: ISSUER,
                aud: endpoint,
                sub,
                room_id: "demo-room",
                wire_cap: "wirecap01abcdef",
                role: "guest",
                jti: "ok-jti-1",
                iat: now,
                exp: now + 300,
                renewable_until: now + 8 * 3600,
                spk_hash: Some(spk),
            },
        );
        let body = serde_json::json!({
            "wt_ticket": token,
            "csr_pem": csr_pem,
            "room_id": "demo-room",
            "wire_cap": "wirecap01abcdef",
        })
        .to_string();
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let resp = post_wt(state, &body);
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        let json_start = resp.find('{').expect("json body");
        let parsed: WtAllocateResponse = serde_json::from_str(&resp[json_start..]).unwrap();
        assert_eq!(parsed.cn, CN_GUEST);
        assert_eq!(parsed.sub, sub);
        assert_eq!(parsed.spk_hash.as_deref(), Some(spk));
        assert_eq!(parsed.ticket_jti, "ok-jti-1");
        assert_eq!(parsed.expires_in, CERT_TTL_SECS);
        assert!(!serde_json::to_string(&parsed).unwrap().contains("key_pem"));

        let cert_path = work.join("issued.pem");
        fs::write(&cert_path, &parsed.cert_pem).unwrap();
        let out = Command::new(&openssl)
            .args([
                "x509",
                "-in",
                cert_path.to_str().unwrap(),
                "-noout",
                "-enddate",
                "-subject",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains(CN_GUEST), "CN missing: {text}");
        assert!(text.contains(sub), "sub value missing from subject: {text}");
        assert!(
            text.contains(spk),
            "spk_hash value missing from subject: {text}"
        );
        let enddate_line = text
            .lines()
            .find(|l| l.starts_with("notAfter="))
            .expect("enddate");
        let parsed = parse_openssl_enddate(enddate_line.trim());
        let lo = before + CERT_TTL_SECS - 30;
        let hi = after + CERT_TTL_SECS + 30;
        assert!(
            parsed >= lo && parsed <= hi,
            "NotAfter unix={parsed} expected in [{lo},{hi}]; raw={text}"
        );
        let _ = openssl_for_check;
        let _ = ca_cert;
        let _ = fs::remove_dir_all(&work);
    }

    fn parse_openssl_enddate(line: &str) -> u64 {
        let s = line
            .strip_prefix("notAfter=")
            .unwrap_or(line)
            .trim()
            .trim_end_matches(" GMT")
            .trim_end_matches(" UTC");
        let parts: Vec<&str> = s.split_whitespace().collect();
        assert!(parts.len() >= 4, "bad enddate {s}");
        let mon = match parts[0] {
            "Jan" => 1,
            "Feb" => 2,
            "Mar" => 3,
            "Apr" => 4,
            "May" => 5,
            "Jun" => 6,
            "Jul" => 7,
            "Aug" => 8,
            "Sep" => 9,
            "Oct" => 10,
            "Nov" => 11,
            "Dec" => 12,
            other => panic!("month {other}"),
        };
        let day: u64 = parts[1].parse().unwrap();
        let time = parts[2];
        let year: i32 = parts[3].parse().unwrap();
        let hm: Vec<u64> = time.split(':').map(|x| x.parse().unwrap()).collect();
        civil_to_unix(year, mon, day, hm[0], hm[1], hm[2])
    }

    fn civil_to_unix(y: i32, m: u64, d: u64, hh: u64, mm: u64, ss: u64) -> u64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u64;
        let mp = if m > 2 { m - 3 } else { m + 9 };
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = (era as i64) * 146_097 + (doe as i64) - 719_468;
        (days as u64) * 86_400 + hh * 3600 + mm * 60 + ss
    }
}
