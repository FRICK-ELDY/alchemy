//! Relay Agent allocate client (x004e / P0-4) + world-issued PEM install (x0066).
//!
//! Guarantees: POST Allocation Token + **client CSR** → Agent returns cert only (no `key_pem`);
//! local private key stays on the client; write cert/key PEM files under a work dir;
//! world `mtls` PEMs + in-memory key install the same way (short-lived owner-only files);
//! Unix `0600` / Windows user-only DACL (x0078); PEM bytes are written only after restrict;
//! replace + stale sweep of managed `{client,world-mtls}-*.{cert,key}.pem` only;
//! **both** paths set `ZENOH_TLS_CONNECT_CERT` / `KEY` (Agent 併存に必須).
//! Non-guarantees: agent discovery; soft TTL enforcement; zero disk for Zenoh paths;
//! DPAPI/TPM; create-with-ACL atomicity (empty placeholder may exist briefly before restrict);
//! exclusive locking of a shared work dir across processes.

use crate::ephemeral::EphemeralMtlsIdentity;
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const ALLOCATE_HTTP_TIMEOUT: Duration = Duration::from_secs(5);
/// Fallback soft TTL when `mtls.expires_at` is missing/unparseable (x0068).
pub const WORLD_MTLS_SOFT_TTL_SECS: u64 = 300;
/// Orphan managed PEM GC threshold: soft TTL + clock/skew grace (x0078).
const MTLS_TEMP_STALE_SECS: u64 = WORLD_MTLS_SOFT_TTL_SECS + 120;
/// Filename prefix for Relay Agent allocate PEMs (`{prefix}-{stamp}.key.pem`).
const MTLS_PEM_PREFIX_CLIENT: &str = "client";
/// Filename prefix for world-issued PEMs.
const MTLS_PEM_PREFIX_WORLD: &str = "world-mtls";
/// Sweep / replace only touch names under these prefixes (keep in sync with writers).
const MANAGED_MTLS_PEM_PREFIXES: &[&str] = &[MTLS_PEM_PREFIX_CLIENT, MTLS_PEM_PREFIX_WORLD];

/// Parse world `mtls.expires_at` (ISO-8601 / RFC3339 UTC) into remaining seconds.
pub fn soft_ttl_secs_from_expires_at(expires_at: &str) -> Option<u64> {
    let end = parse_rfc3339_unix(expires_at)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(end.saturating_sub(now).max(1))
}

fn parse_rfc3339_unix(s: &str) -> Option<u64> {
    // World `DateTime.to_iso8601` emits UTC with `Z` (second truncation). Only `Z` / `+00:00`
    // are accepted; other offsets fall through to WORLD_MTLS_SOFT_TTL_SECS.
    let s = s.trim();
    let s = s.strip_suffix('Z').or_else(|| s.strip_suffix("+00:00"))?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let y: i32 = d.next()?.parse().ok()?;
    let m: u64 = d.next()?.parse().ok()?;
    let day: u64 = d.next()?.parse().ok()?;
    let time = time.split('.').next()?;
    let mut t = time.split(':');
    let hh: u64 = t.next()?.parse().ok()?;
    let mm: u64 = t.next()?.parse().ok()?;
    let ss: u64 = t.next()?.parse().ok()?;
    Some(civil_to_unix(y, m, day, hh, mm, ss))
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

#[derive(Debug, Deserialize)]
pub struct AllocateResponse {
    pub role: String,
    #[allow(dead_code)]
    pub room_id: String,
    pub wire_cap: String,
    pub cert_pem: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub ca_pem: String,
    pub expires_in: u64,
    pub cn: String,
}

#[derive(Debug, Clone)]
pub struct AllocatedIdentity {
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
    pub wire_cap: String,
    pub role: String,
    pub cn: String,
    pub expires_in: u64,
}

/// True when `ZENOH_TLS_CONNECT_CERT` / `KEY` already point at an identity.
pub fn mtls_env_ready() -> bool {
    let cert = std::env::var("ZENOH_TLS_CONNECT_CERT").unwrap_or_default();
    let key = std::env::var("ZENOH_TLS_CONNECT_KEY").unwrap_or_default();
    !cert.is_empty() && !key.is_empty()
}

fn role_cn(role: &str) -> String {
    match role {
        "host" => "alchemy-host".into(),
        "guest" => "alchemy-guest".into(),
        other => other.to_string(),
    }
}

fn mtls_work_dir() -> PathBuf {
    PathBuf::from(std::env::var("RELAY_MTLS_WORK_DIR").unwrap_or_else(|_| {
        std::env::temp_dir()
            .join("alchemy-mtls")
            .display()
            .to_string()
    }))
}

/// True only for short-lived PEMs we wrote under the mtls work dir (never static cert paths).
fn is_managed_mtls_path(path: &Path) -> bool {
    let work = mtls_work_dir();
    if path.starts_with(&work) {
        return true;
    }
    match (work.canonicalize(), path.canonicalize()) {
        (Ok(work), Ok(canon)) => canon.starts_with(&work),
        _ => false,
    }
}

/// Point Zenoh env at `id`, removing previous **managed** short-lived PEM paths when replaced.
fn install_identity_env(id: &AllocatedIdentity) {
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    std::env::set_var("ZENOH_TLS_CONNECT_CERT", id.cert_path.display().to_string());
    std::env::set_var("ZENOH_TLS_CONNECT_KEY", id.key_path.display().to_string());
    for prev in [prev_cert, prev_key].into_iter().flatten() {
        let path = PathBuf::from(&prev);
        if path != id.cert_path && path != id.key_path && is_managed_mtls_path(&path) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Install world-issued cert + caller-held private key as short-lived PEM files and env.
///
/// Zenoh 1.x connect_certificate expects paths; files are owner-only under
/// `RELAY_MTLS_WORK_DIR` (or temp/`alchemy-mtls`). Not persisted as shipping assets.
pub fn install_world_mtls_pems(
    client_cert_pem: &str,
    private_key_pem: &str,
    wire_cap: &str,
    role: &str,
    soft_ttl_secs: Option<u64>,
) -> Result<AllocatedIdentity> {
    let ttl = soft_ttl_secs.unwrap_or(WORLD_MTLS_SOFT_TTL_SECS);
    let id = write_identity_pems(
        client_cert_pem,
        private_key_pem,
        wire_cap,
        role,
        MTLS_PEM_PREFIX_WORLD,
        &role_cn(role),
        ttl,
    )?;
    install_identity_env(&id);
    Ok(id)
}

/// Prefer world-issued cert + in-memory key; else Relay Agent allocate (x0066 / x004e).
///
/// Both branches install `ZENOH_TLS_CONNECT_*` when they produce an identity.
/// `mtls_expires_at` (ISO-8601) sets soft TTL when present (x0068).
pub fn apply_world_mtls_or_allocate(
    client_cert_pem: Option<&str>,
    private_key_pem: Option<&str>,
    wire_cap: &str,
    role: &str,
    allocation_token: &str,
    mtls_expires_at: Option<&str>,
) -> Result<Option<AllocatedIdentity>> {
    if let (Some(cert), Some(key)) = (client_cert_pem, private_key_pem) {
        if !cert.is_empty() && !key.is_empty() {
            let ttl = mtls_expires_at.and_then(soft_ttl_secs_from_expires_at);
            return install_world_mtls_pems(cert, key, wire_cap, role, ttl).map(Some);
        }
    }
    allocate_if_configured(allocation_token)
}

/// When `RELAY_ALLOCATE_URL` is set, exchange `allocation_token` for mTLS files + env.
///
/// Returns `Ok(None)` when the env is unset/empty (local tcp path).
/// Does **not** skip when `ZENOH_TLS_CONNECT_*` is already set — refresh must replace PEMs.
/// Prefer [`apply_world_mtls_or_allocate`] when world may have issued certs first.
pub fn allocate_if_configured(allocation_token: &str) -> Result<Option<AllocatedIdentity>> {
    let Ok(url) = std::env::var("RELAY_ALLOCATE_URL") else {
        return Ok(None);
    };
    if url.is_empty() {
        return Ok(None);
    }
    allocate(&url, allocation_token).map(Some)
}

/// Request a CSR from world when WAN TLS is in use (`ZENOH_CONNECT=tls/…` or `WORLD_MTLS=1`).
pub fn should_request_world_mtls() -> bool {
    match std::env::var("WORLD_MTLS") {
        Ok(v) if matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "YES") => return true,
        _ => {}
    }
    std::env::var("ZENOH_CONNECT")
        .unwrap_or_default()
        .starts_with("tls/")
}

pub fn allocate(allocate_url: &str, allocation_token: &str) -> Result<AllocatedIdentity> {
    let base = allocate_url.trim_end_matches('/');
    let url = format!("{base}/v1/allocate");
    // P0-4: key stays local; Agent signs CSR only (same shape as world mtls).
    let eph = EphemeralMtlsIdentity::generate().context("ephemeral CSR for relay allocate")?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(ALLOCATE_HTTP_TIMEOUT)
        .timeout_read(ALLOCATE_HTTP_TIMEOUT)
        .build();
    let resp: AllocateResponse = agent
        .post(&url)
        .set("content-type", "application/json")
        .send_json(serde_json::json!({
            "allocation_token": allocation_token,
            "csr_pem": eph.csr_pem,
        }))
        .context("relay allocate HTTP")?
        .into_json()
        .context("parse allocate response")?;

    let id = write_identity_pems(
        &resp.cert_pem,
        eph.private_key_pem(),
        &resp.wire_cap,
        &resp.role,
        MTLS_PEM_PREFIX_CLIENT,
        &resp.cn,
        resp.expires_in,
    )?;
    install_identity_env(&id);
    Ok(id)
}

fn write_identity_pems(
    cert_pem: &str,
    key_pem: &str,
    wire_cap: &str,
    role: &str,
    prefix: &str,
    cn: &str,
    expires_in: u64,
) -> Result<AllocatedIdentity> {
    let work = mtls_work_dir();
    fs::create_dir_all(&work).context("mtls work dir")?;
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let cert_path = work.join(format!("{prefix}-{stamp}.cert.pem"));
    let key_path = work.join(format!("{prefix}-{stamp}.key.pem"));
    write_secret(&cert_path, cert_pem)?;
    if let Err(err) = write_secret(&key_path, key_pem) {
        let _ = fs::remove_file(&cert_path);
        return Err(err);
    }
    // Best-effort: crash/orphan managed PEMs from prior runs (x0078). Keep the files we just wrote.
    sweep_stale_mtls_temps(&work, &[&cert_path, &key_path]);

    Ok(AllocatedIdentity {
        cert_path,
        key_path,
        wire_cap: wire_cap.to_string(),
        role: role.to_string(),
        cn: cn.to_string(),
        expires_in,
    })
}

/// Create empty → restrict → write PEM so secret bytes never sit on a default/loose ACL.
fn write_secret(path: &Path, pem: &str) -> Result<()> {
    fs::File::create(path).with_context(|| format!("create {}", path.display()))?;
    if let Err(err) = restrict_secret_permissions(path) {
        let _ = fs::remove_file(path);
        return Err(err).with_context(|| format!("restrict {}", path.display()));
    }
    if let Err(err) = fs::write(path, pem) {
        let _ = fs::remove_file(path);
        return Err(err).with_context(|| format!("write {}", path.display()));
    }
    Ok(())
}

/// Owner-only access: Unix `0600`; Windows current-user DACL via `icacls` (x0078).
fn restrict_secret_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .with_context(|| format!("stat {}", path.display()))?
            .permissions();
        perms.set_mode(0o600);
        fs::set_permissions(path, perms)
            .with_context(|| format!("chmod 0600 {}", path.display()))?;
    }
    #[cfg(windows)]
    {
        restrict_secret_permissions_windows(path)?;
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        return Err(anyhow!(
            "mTLS PEM permission hardening is unsupported on this OS (fail-closed)"
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn restrict_secret_permissions_windows(path: &Path) -> Result<()> {
    use std::process::Command;

    let user = windows_acl_principal()?;
    let path_str = path
        .to_str()
        .ok_or_else(|| anyhow!("mTLS PEM path is not valid UTF-8 for icacls"))?;
    let grant = format!("{user}:(R,W)");
    let output = Command::new("icacls")
        .args([path_str, "/inheritance:r", "/grant:r", &grant])
        .output()
        .context("spawn icacls")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(anyhow!(
            "icacls failed status={:?}: {}{}",
            output.status.code(),
            stdout.trim(),
            stderr.trim()
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn windows_acl_principal() -> Result<String> {
    let name = std::env::var("USERNAME").unwrap_or_default();
    let name = name.trim();
    if name.is_empty() {
        return Err(anyhow!(
            "USERNAME unset — cannot tighten mTLS PEM ACL on Windows"
        ));
    }
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let domain = domain.trim();
    if domain.is_empty() {
        Ok(name.to_string())
    } else {
        Ok(format!("{domain}\\{name}"))
    }
}

/// True for names we write: `{prefix}-*.{cert|key}.pem` under [`MANAGED_MTLS_PEM_PREFIXES`].
fn is_managed_mtls_pem_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    let managed_prefix = MANAGED_MTLS_PEM_PREFIXES.iter().any(|p| {
        lower
            .strip_prefix(p)
            .is_some_and(|rest| rest.starts_with('-'))
    });
    managed_prefix && (lower.ends_with(".cert.pem") || lower.ends_with(".key.pem"))
}

/// Remove managed identity PEMs under `work` older than [`MTLS_TEMP_STALE_SECS`], keeping `keep`.
/// Non-managed names (e.g. CA PEMs colocated by mistake) are never deleted.
fn sweep_stale_mtls_temps(work: &Path, keep: &[&Path]) {
    let Ok(entries) = fs::read_dir(work) else {
        return;
    };
    let now = SystemTime::now();
    let stale = Duration::from_secs(MTLS_TEMP_STALE_SECS);
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_managed_mtls_pem_name(&path) {
            continue;
        }
        if keep.contains(&path.as_path()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let aged_out = now
            .duration_since(modified)
            .map(|age| age >= stale)
            .unwrap_or(false);
        if aged_out {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Resolve wire_cap: prefer token field, else `WIRE_CAP` env, else error.
pub fn require_wire_cap(from_token: Option<&str>) -> Result<String> {
    if let Some(cap) = from_token {
        if !cap.is_empty() {
            alchemy_protocol::validate_wire_cap(cap)
                .map_err(|e| anyhow!("wire_cap from token: {e}"))?;
            return Ok(cap.to_string());
        }
    }
    let env_cap = std::env::var("WIRE_CAP").unwrap_or_default();
    if !env_cap.is_empty() {
        alchemy_protocol::validate_wire_cap(&env_cap).map_err(|e| anyhow!("WIRE_CAP env: {e}"))?;
        return Ok(env_cap);
    }
    Err(anyhow!(
        "wire_cap missing (token response or WIRE_CAP env required; x004e)"
    ))
}

#[cfg(test)]
mod tests;
