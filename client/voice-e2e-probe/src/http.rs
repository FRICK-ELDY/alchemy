//! HTTP client helpers for `auth` and `world`, environment config, and timing/compose utilities
//! shared by the functional and load E2E probes.

use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alchemy_protocol::wire_crypto::PUBLIC_KEY_LENGTH;
use alchemy_protocol::{validate_room_id, Message, VoiceReportClip};
use alchemy_voice_bus::GATE_LOG_INTERVAL;
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::Deserialize;

const DEFAULT_AUTH_URL: &str = "http://127.0.0.1:4102";
const DEFAULT_WORLD_URL: &str = "http://127.0.0.1:4103";
const DEFAULT_ZENOH_CONNECT: &str = "tls/127.0.0.1:7547";
const DEFAULT_ROOM_ID: &str = "wanv";
const DEFAULT_PASSWORD: &str = "Password1";
const DEFAULT_TIMEOUT_SECS: u64 = 90;

#[derive(Deserialize)]
struct AuthSession {
    access_token: String,
}

#[derive(Deserialize)]
pub(crate) struct MtlsResponse {
    pub(crate) client_cert_pem: String,
}

#[derive(Deserialize)]
pub(crate) struct TokenResponse {
    pub(crate) token: String,
    pub(crate) sub: String,
    pub(crate) allow_p2p: bool,
    pub(crate) wire_cap: String,
    pub(crate) room_key: String,
    pub(crate) room_key_epoch: u64,
    #[serde(default)]
    pub(crate) mtls: Option<MtlsResponse>,
}

#[derive(Deserialize)]
struct ReportEnvelope {
    report: ReportView,
}

#[derive(Deserialize)]
pub(crate) struct ReportView {
    pub(crate) report_id: String,
    pub(crate) has_clip: bool,
    #[serde(default)]
    pub(crate) integrity: Option<String>,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: String,
}

#[derive(Deserialize)]
struct RotateResponse {
    room_key_epoch: u64,
}

#[derive(Deserialize)]
pub(crate) struct TosInfoJson {
    pub(crate) tos_version: String,
    pub(crate) tos_url: String,
}

pub(crate) enum ReportOutcome {
    Created(ReportView),
    Refused(u16, String),
}

pub(crate) struct Config {
    pub(crate) auth_url: String,
    pub(crate) world_url: String,
    pub(crate) zenoh_connect: String,
    pub(crate) room_id: String,
    pub(crate) password: String,
    pub(crate) timeout: Duration,
    pub(crate) audit_file: Option<PathBuf>,
}

impl Config {
    pub(crate) fn from_env() -> Result<Self> {
        let room_id = env_or("VOICE_ROOM_ID", DEFAULT_ROOM_ID);
        validate_room_id(&room_id).map_err(|e| anyhow!("VOICE_ROOM_ID: {e}"))?;
        let zenoh_connect = env_or("ZENOH_CONNECT", DEFAULT_ZENOH_CONNECT);
        ensure!(
            zenoh_connect.starts_with("tls/"),
            "ZENOH_CONNECT must be a tls/ endpoint (WAN smoke)"
        );
        let secs: u64 = env_or("E2E_TIMEOUT_SECS", &DEFAULT_TIMEOUT_SECS.to_string())
            .parse()
            .context("E2E_TIMEOUT_SECS")?;
        Ok(Self {
            auth_url: env_or("AUTH_URL", DEFAULT_AUTH_URL),
            world_url: env_or("WORLD_URL", DEFAULT_WORLD_URL),
            zenoh_connect,
            room_id,
            password: env_or("AUTH_PASSWORD", DEFAULT_PASSWORD),
            timeout: Duration::from_secs(secs.max(30)),
            audit_file: env::var_os("VOICE_E2E_AUDIT_FILE").map(PathBuf::from),
        })
    }
}

pub(crate) fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

pub(crate) fn client_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `pid-nanos`: distinct across runs against a stack that stays up (pids are reused).
pub(crate) fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{}-{nanos:x}", std::process::id())
}

pub(crate) fn wait_until(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if f() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    f()
}

/// Let the receive thread hand over every counter of traffic that already arrived.
pub(crate) fn settle() {
    thread::sleep(GATE_LOG_INTERVAL + Duration::from_millis(700));
}

pub(crate) fn wait_http_ok(url: &str, label: &str, limit: Duration) -> Result<()> {
    ensure!(
        wait_until(limit, || {
            ureq::get(url)
                .timeout(Duration::from_secs(2))
                .call()
                .map(|r| r.status() == 200)
                .unwrap_or(false)
        }),
        "{label} did not become ready at {url}"
    );
    Ok(())
}

pub(crate) fn compose_cmd(args: &[&str]) -> Result<Command> {
    let file = env::var("COMPOSE_FILE").context("COMPOSE_FILE required for Phase 2b scenarios")?;
    let wan = env::var("COMPOSE_WAN").context("COMPOSE_WAN required for Phase 2b scenarios")?;
    let mut cmd = Command::new("docker");
    cmd.args(["compose", "-f", &file, "-f", &wan]);
    cmd.args(args);
    Ok(cmd)
}

pub(crate) fn compose_run(args: &[&str]) -> Result<()> {
    let status = compose_cmd(args)?
        .status()
        .with_context(|| format!("docker compose {}", args.join(" ")))?;
    ensure!(
        status.success(),
        "docker compose {} failed ({status})",
        args.join(" ")
    );
    Ok(())
}

pub(crate) fn login(auth_url: &str, user: &str, password: &str) -> Result<String> {
    let base = auth_url.trim_end_matches('/');
    let resp: AuthSession = ureq::post(&format!("{base}/api/v1/auth/login"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({
            "identifier": user,
            "password": password,
            "remember_me": false
        }))
        .with_context(|| format!("login {user}"))?
        .into_json()
        .context("parse auth session")?;
    ensure!(!resp.access_token.is_empty(), "login {user}: empty token");
    Ok(resp.access_token)
}

pub(crate) fn register_user(auth_url: &str, user: &str, password: &str) -> Result<()> {
    let base = auth_url.trim_end_matches('/');
    // Seed-compatible shape used by hermetic stacks; birthday → adult.
    match ureq::post(&format!("{base}/api/v1/auth/register"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(30))
        .send_json(serde_json::json!({
            "username": user,
            "email": format!("{user}@example.com"),
            "password": password,
            "birthday": "1990-01-01",
            "tos_agreed": true,
        })) {
        Ok(_) | Err(ureq::Error::Status(409, _)) => Ok(()),
        Err(err) => Err(err).context(format!("register {user}")),
    }
}

pub(crate) fn create_room(world_url: &str, access: &str, room_id: &str) -> Result<()> {
    let base = world_url.trim_end_matches('/');
    match ureq::post(&format!("{base}/api/v1/rooms"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({ "room_id": room_id, "visibility": "public" }))
    {
        Ok(_) | Err(ureq::Error::Status(409, _)) => Ok(()),
        Err(err) => Err(err).context(format!("create room {room_id}")),
    }
}

pub(crate) fn fetch_room_token(
    world_url: &str,
    room_id: &str,
    access: &str,
    session_pub: &[u8; PUBLIC_KEY_LENGTH],
    csr_pem: Option<&str>,
) -> Result<TokenResponse> {
    fetch_room_token_with_role(world_url, room_id, access, "guest", session_pub, csr_pem)
}

pub(crate) fn fetch_room_token_with_role(
    world_url: &str,
    room_id: &str,
    access: &str,
    role: &str,
    session_pub: &[u8; PUBLIC_KEY_LENGTH],
    csr_pem: Option<&str>,
) -> Result<TokenResponse> {
    let base = world_url.trim_end_matches('/');
    let mut body = serde_json::json!({
        "role": role,
        "session_pub": URL_SAFE_NO_PAD.encode(session_pub),
    });
    if let Some(csr) = csr_pem {
        body["csr_pem"] = serde_json::Value::String(csr.to_owned());
    }
    let resp: TokenResponse = ureq::post(&format!("{base}/api/v1/rooms/{room_id}/tokens"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(body)
        .context("room token")?
        .into_json()
        .context("parse room token")?;
    ensure!(
        !resp.token.is_empty() && !resp.sub.is_empty() && !resp.room_key.is_empty(),
        "room token missing fields"
    );
    Ok(resp)
}

pub(crate) fn token_status(
    world_url: &str,
    room_id: &str,
    access: &str,
    session_pub: &[u8; PUBLIC_KEY_LENGTH],
) -> Result<(u16, Option<String>)> {
    let base = world_url.trim_end_matches('/');
    let body = serde_json::json!({
        "role": "guest",
        "session_pub": URL_SAFE_NO_PAD.encode(session_pub),
    });
    match ureq::post(&format!("{base}/api/v1/rooms/{room_id}/tokens"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(body)
    {
        Ok(r) => Ok((r.status(), None)),
        Err(ureq::Error::Status(code, r)) => {
            let err = r
                .into_json::<ErrorBody>()
                .map(|b| b.error)
                .unwrap_or_default();
            Ok((code, Some(err)))
        }
        Err(err) => Err(err).context("token status"),
    }
}

/// String claim `name` of a JWT, payload read **without verification**: the probe only checks
/// what the servers themselves issued / recorded; no trust decision is made on it.
pub(crate) fn peek_claim(jwt: &str, name: &str) -> Result<String> {
    let payload = jwt.split('.').nth(1).context("token is not a JWT")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .context("token payload base64")?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).context("token claims")?;
    claims[name]
        .as_str()
        .map(str::to_owned)
        .with_context(|| format!("token without {name}"))
}

pub(crate) fn submit_report(
    world_url: &str,
    access: &str,
    room_id: &str,
    target_sub: &str,
    request_id: &str,
    clip: &VoiceReportClip,
) -> Result<ReportOutcome> {
    let base = world_url.trim_end_matches('/');
    let body = clip.encode_to_vec();
    let resp = ureq::post(&format!("{base}/api/v1/moderation/voice_reports"))
        .query("room_id", room_id)
        .query("target_sub", target_sub)
        .query("reason", "harassment")
        .query("request_id", request_id)
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/octet-stream")
        .timeout(Duration::from_secs(30))
        .send_bytes(&body);
    match resp {
        Ok(r) if r.status() == 201 => {
            let env: ReportEnvelope = r.into_json().context("parse report")?;
            Ok(ReportOutcome::Created(env.report))
        }
        Ok(r) => bail!("voice report: unexpected status {}", r.status()),
        Err(ureq::Error::Status(code, r)) => {
            let err = r
                .into_json::<ErrorBody>()
                .map(|b| b.error)
                .unwrap_or_default();
            Ok(ReportOutcome::Refused(code, err))
        }
        Err(err) => Err(err).context("voice report transport"),
    }
}

pub(crate) fn submit_empty_report(
    world_url: &str,
    access: &str,
    room_id: &str,
    target_sub: &str,
    request_id: &str,
) -> Result<ReportOutcome> {
    let base = world_url.trim_end_matches('/');
    let resp = ureq::post(&format!("{base}/api/v1/moderation/voice_reports"))
        .query("room_id", room_id)
        .query("target_sub", target_sub)
        .query("reason", "harassment")
        .query("request_id", request_id)
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/octet-stream")
        .timeout(Duration::from_secs(30))
        .send_bytes(&[]);
    match resp {
        Ok(r) if r.status() == 201 => {
            let env: ReportEnvelope = r.into_json().context("parse empty report")?;
            Ok(ReportOutcome::Created(env.report))
        }
        Ok(r) => bail!("empty voice report: unexpected status {}", r.status()),
        Err(ureq::Error::Status(code, r)) => {
            let err = r
                .into_json::<ErrorBody>()
                .map(|b| b.error)
                .unwrap_or_default();
            Ok(ReportOutcome::Refused(code, err))
        }
        Err(err) => Err(err).context("empty voice report transport"),
    }
}

pub(crate) fn rotate_room_key(world_url: &str, room_id: &str, access: &str) -> Result<u64> {
    let base = world_url.trim_end_matches('/');
    let resp: RotateResponse =
        ureq::post(&format!("{base}/api/v1/rooms/{room_id}/room_key/rotate"))
            .set("authorization", &format!("Bearer {access}"))
            .timeout(Duration::from_secs(15))
            .call()
            .context("rotate room key")?
            .into_json()
            .context("parse rotate")?;
    Ok(resp.room_key_epoch)
}

pub(crate) fn fetch_tos(auth_url: &str, access: &str) -> Result<TosInfoJson> {
    let base = auth_url.trim_end_matches('/');
    ureq::get(&format!("{base}/api/v1/auth/tos"))
        .set("authorization", &format!("Bearer {access}"))
        .timeout(Duration::from_secs(15))
        .call()
        .context("GET /tos")?
        .into_json()
        .context("parse tos")
}

pub(crate) fn post_tos(
    auth_url: &str,
    access: &str,
    shown: &str,
) -> Result<(u16, Option<TosInfoJson>, Option<String>)> {
    let base = auth_url.trim_end_matches('/');
    match ureq::post(&format!("{base}/api/v1/auth/tos"))
        .set("authorization", &format!("Bearer {access}"))
        .set("content-type", "application/json")
        .timeout(Duration::from_secs(15))
        .send_json(serde_json::json!({
            "tos_version": shown,
            "tos_agreed": true,
        })) {
        Ok(r) => {
            let status = r.status();
            #[derive(Deserialize)]
            struct Sess {
                access_token: String,
            }
            let s: Sess = r.into_json().context("parse tos accept session")?;
            Ok((status, None, Some(s.access_token)))
        }
        Err(ureq::Error::Status(code, r)) => {
            let info = r.into_json::<TosInfoJson>().ok();
            Ok((code, info, None))
        }
        Err(err) => Err(err).context("POST /tos"),
    }
}
