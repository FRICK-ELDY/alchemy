//! SHA-256 hex via OpenSSL CLI (same toolchain as CSR; no new crate dep).

use std::io::Write;
use std::process::{Command, Stdio};

use crate::csr::openssl_bin_for_hash;

/// Lowercase hex SHA-256 of `data` (matches world `WtTicket.spk_hash/1`).
pub fn sha256_hex(data: &[u8]) -> Result<String, String> {
    let bin = openssl_bin_for_hash();
    let mut child = Command::new(&bin)
        .args(["dgst", "-sha256", "-hex"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("openssl spawn {bin:?}: {e}"))?;
    {
        let stdin = child
            .stdin
            .as_mut()
            .ok_or_else(|| "openssl stdin missing".to_string())?;
        stdin
            .write_all(data)
            .map_err(|e| format!("openssl stdin: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("openssl wait: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("openssl dgst failed: {}", stderr.trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    // Typical: "SHA2-256(stdin)= <hex>" or "(stdin)= <hex>"
    let hex = text
        .split('=')
        .next_back()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(format!("openssl dgst unexpected output: {}", text.trim()));
    }
    Ok(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_empty_known() {
        // SHA-256("") — skip if openssl unavailable in exotic CI.
        let Ok(h) = sha256_hex(b"") else {
            return;
        };
        assert_eq!(
            h,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
