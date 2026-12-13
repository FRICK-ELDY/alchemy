//! Production allocate: Gateway → relay-agent `POST /v1/wt/allocate` (x0157 / x0158).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::allocate::{AllocateClient, AllocateRequest, AllocateResponse, GuestIdentity};
use crate::csr::{generate_ephemeral_csr, CsrError};

const ALLOCATE_HTTP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
struct WtAllocateHttpResponse {
    cert_pem: String,
    #[serde(default)]
    ca_pem: String,
    #[serde(default = "default_expires_in")]
    expires_in: u32,
}

fn default_expires_in() -> u32 {
    300
}

#[derive(Debug)]
pub enum HttpAllocateError {
    Csr(CsrError),
    Http(String),
    EmptyCert,
    Io(std::io::Error),
}

impl std::fmt::Display for HttpAllocateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Csr(e) => write!(f, "{e}"),
            Self::Http(s) => write!(f, "allocate http: {s}"),
            Self::EmptyCert => write!(f, "allocate returned empty cert"),
            Self::Io(e) => write!(f, "allocate io: {e}"),
        }
    }
}

impl std::error::Error for HttpAllocateError {}

/// HTTP client for relay-agent Web allocate. One logical call = one CSR = one guest identity.
#[derive(Debug, Clone)]
pub struct HttpWtAllocate {
    /// Base URL, e.g. `http://127.0.0.1:7450` (path `/v1/wt/allocate` appended).
    pub allocate_base: String,
    pub work_dir: PathBuf,
}

impl HttpWtAllocate {
    pub fn new(allocate_base: impl Into<String>, work_dir: impl Into<PathBuf>) -> Self {
        Self {
            allocate_base: allocate_base.into(),
            work_dir: work_dir.into(),
        }
    }

    pub fn from_env() -> Result<Self, HttpAllocateError> {
        let raw = std::env::var("RELAY_WT_ALLOCATE_URL")
            .map_err(|_| HttpAllocateError::Http("RELAY_WT_ALLOCATE_URL unset".into()))?;
        let base = parse_allocate_base(&raw)?;
        let work = std::env::var("RELAY_MTLS_WORK_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("alchemy-wt-gateway-mtls"));
        Ok(Self::new(base, work))
    }

    fn post_allocate(
        &self,
        req: &AllocateRequest,
        csr_pem: &str,
    ) -> Result<WtAllocateHttpResponse, HttpAllocateError> {
        if req.ticket_jwt.trim().is_empty() {
            return Err(HttpAllocateError::Http(
                "ticket_jwt required for HTTP allocate".into(),
            ));
        }
        let url = format!(
            "{}/v1/wt/allocate",
            self.allocate_base.trim_end_matches('/')
        );
        let body = serde_json::json!({
            "wt_ticket": req.ticket_jwt,
            "csr_pem": csr_pem,
            "room_id": req.room_id,
            "wire_cap": req.wire_cap,
            "lease_renew": req.lease_renew,
        });
        let agent = ureq::AgentBuilder::new()
            .timeout(ALLOCATE_HTTP_TIMEOUT)
            .build();
        let resp = agent
            .post(&url)
            .set("content-type", "application/json")
            .send_json(body)
            .map_err(|e| HttpAllocateError::Http(e.to_string()))?;
        if !(200..300).contains(&resp.status()) {
            let status = resp.status();
            let text = resp.into_string().unwrap_or_default();
            return Err(HttpAllocateError::Http(format!(
                "status={status} body={}",
                text.chars().take(200).collect::<String>()
            )));
        }
        resp.into_json()
            .map_err(|e| HttpAllocateError::Http(e.to_string()))
    }

    fn write_identity_files(
        work: &Path,
        cert_pem: &str,
        key_pem: &str,
    ) -> Result<(PathBuf, PathBuf), HttpAllocateError> {
        std::fs::create_dir_all(work).map_err(HttpAllocateError::Io)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let cert_path = work.join(format!("guest-{stamp}.cert.pem"));
        let key_path = work.join(format!("guest-{stamp}.key.pem"));
        std::fs::write(&cert_path, cert_pem).map_err(HttpAllocateError::Io)?;
        std::fs::write(&key_path, key_pem).map_err(HttpAllocateError::Io)?;
        restrict_owner_only(&cert_path)?;
        restrict_owner_only(&key_path)?;
        Ok((cert_path, key_path))
    }
}

#[cfg(unix)]
fn restrict_owner_only(path: &Path) -> Result<(), HttpAllocateError> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path)
        .map_err(HttpAllocateError::Io)?
        .permissions();
    perms.set_mode(0o600);
    std::fs::set_permissions(path, perms).map_err(HttpAllocateError::Io)
}

#[cfg(not(unix))]
fn restrict_owner_only(_path: &Path) -> Result<(), HttpAllocateError> {
    // Windows ACL hardening lives with zenoh-connect (MPL); Apache Gateway keeps files
    // under RELAY_MTLS_WORK_DIR and redacts key material in Debug.
    Ok(())
}

impl AllocateClient for HttpWtAllocate {
    fn allocate(&mut self, req: &AllocateRequest) -> Result<AllocateResponse, String> {
        self.allocate_with_identity(req).map_err(|e| e.to_string())
    }
}

impl HttpWtAllocate {
    /// Allocate and return PEMs (key never leaves this process except short-lived work files).
    pub fn allocate_with_identity(
        &mut self,
        req: &AllocateRequest,
    ) -> Result<AllocateResponse, HttpAllocateError> {
        let csr = generate_ephemeral_csr(&self.work_dir).map_err(HttpAllocateError::Csr)?;
        let key_pem = std::fs::read_to_string(&csr.key_path).map_err(HttpAllocateError::Io)?;
        let http = self.post_allocate(req, &csr.csr_pem)?;
        if http.cert_pem.trim().is_empty() {
            return Err(HttpAllocateError::EmptyCert);
        }
        let (cert_path, key_path) =
            Self::write_identity_files(&self.work_dir, &http.cert_pem, &key_pem)?;
        // Drop CSR work dir tree except we keep key via rewritten guest-*.key.pem.
        let _ = std::fs::remove_dir_all(&csr.work_dir);
        Ok(AllocateResponse {
            ok: true,
            identity: Some(GuestIdentity {
                cert_pem: http.cert_pem,
                key_pem,
                ca_pem: http.ca_pem,
                cert_path,
                key_path,
            }),
            expires_in: if http.expires_in == 0 {
                300
            } else {
                http.expires_in
            },
        })
    }
}

/// Fail-closed trim of `RELAY_WT_ALLOCATE_URL` (empty / whitespace → Err).
pub(crate) fn parse_allocate_base(raw: &str) -> Result<&str, HttpAllocateError> {
    let base = raw.trim();
    if base.is_empty() {
        Err(HttpAllocateError::Http(
            "RELAY_WT_ALLOCATE_URL empty".into(),
        ))
    } else {
        Ok(base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_allocate_base_fail_closed() {
        assert!(parse_allocate_base("").is_err());
        assert!(parse_allocate_base("   ").is_err());
        assert_eq!(
            parse_allocate_base(" http://127.0.0.1:7450 ").unwrap(),
            "http://127.0.0.1:7450"
        );
    }
}
