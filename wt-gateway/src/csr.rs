//! Ephemeral client key + CSR via OpenSSL CLI (no `rcgen`; matches relay-agent toolchain).
//!
//! # Guarantees
//! - Private key stays on the Gateway host; only CSR PEM is sent to relay-agent.
//! - Uses `OPENSSL_BIN` (default `openssl`) like relay-agent.
//!
//! # Non-guarantees
//! - OpenSSL 3.4+ gate (signing side is relay-agent); CSR generation works on older 3.x.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub struct EphemeralCsr {
    pub csr_pem: String,
    pub key_path: PathBuf,
    pub work_dir: PathBuf,
}

#[derive(Debug)]
pub enum CsrError {
    Io(std::io::Error),
    Openssl(String),
    EmptyPem,
}

impl std::fmt::Display for CsrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "csr io: {e}"),
            Self::Openssl(s) => write!(f, "openssl: {s}"),
            Self::EmptyPem => write!(f, "empty csr/key pem"),
        }
    }
}

impl std::error::Error for CsrError {}

impl From<std::io::Error> for CsrError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// OpenSSL binary resolution (CSR + SHA-256 hex for lease `spk_hash`).
pub(crate) fn openssl_bin_for_hash() -> PathBuf {
    openssl_bin()
}

fn openssl_bin() -> PathBuf {
    if let Ok(bin) = std::env::var("OPENSSL_BIN") {
        if !bin.is_empty() {
            return PathBuf::from(bin);
        }
    }
    let mut cands = vec!["openssl".to_string()];
    if cfg!(windows) {
        cands.push(r"C:\Program Files\Git\usr\bin\openssl.exe".into());
        cands.push(r"C:\Program Files\OpenSSL-Win64\bin\openssl.exe".into());
    }
    for cand in &cands {
        let p = Path::new(cand);
        if Command::new(p).arg("version").output().is_ok() {
            return p.to_path_buf();
        }
    }
    PathBuf::from("openssl")
}

fn run_openssl(bin: &Path, args: &[&str]) -> Result<(), CsrError> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| CsrError::Openssl(format!("spawn {bin:?}: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(CsrError::Openssl(format!(
        "openssl {:?} failed: {}",
        args,
        stderr.trim()
    )))
}

/// Generate RSA key + CSR under a unique work directory. Caller retains `key_path`.
pub fn generate_ephemeral_csr(parent: &Path) -> Result<EphemeralCsr, CsrError> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = parent.join(format!("wt-gw-csr-{stamp}"));
    fs::create_dir_all(&work)?;
    let key_path = work.join("client.key.pem");
    let csr_path = work.join("client.csr.pem");
    let bin = openssl_bin();
    run_openssl(
        &bin,
        &[
            "genrsa",
            "-out",
            key_path
                .to_str()
                .ok_or_else(|| CsrError::Openssl("key path".into()))?,
            "2048",
        ],
    )?;
    run_openssl(
        &bin,
        &[
            "req",
            "-new",
            "-key",
            key_path
                .to_str()
                .ok_or_else(|| CsrError::Openssl("key path".into()))?,
            "-out",
            csr_path
                .to_str()
                .ok_or_else(|| CsrError::Openssl("csr path".into()))?,
            "-subj",
            "/CN=alchemy-ephemeral-request",
        ],
    )?;
    let csr_pem = fs::read_to_string(&csr_path)?;
    if csr_pem.trim().is_empty() || !csr_pem.contains("BEGIN CERTIFICATE REQUEST") {
        return Err(CsrError::EmptyPem);
    }
    let key_pem = fs::read_to_string(&key_path)?;
    if key_pem.trim().is_empty() {
        return Err(CsrError::EmptyPem);
    }
    Ok(EphemeralCsr {
        csr_pem,
        key_path,
        work_dir: work,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openssl_csr_roundtrip() {
        let parent = std::env::temp_dir().join("alchemy-wt-gateway-csr-test");
        let _ = fs::create_dir_all(&parent);
        let id = generate_ephemeral_csr(&parent).expect("csr");
        assert!(id.csr_pem.contains("BEGIN CERTIFICATE REQUEST"));
        assert!(id.key_path.is_file());
        let _ = fs::remove_dir_all(&id.work_dir);
    }
}
