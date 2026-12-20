use anyhow::{anyhow, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::agent_state::{AgentState, CERT_TTL_SECS, CN_GUEST, CN_HOST};

/// UTC ASN.1 time `YYYYMMDDHHMMSSZ` for openssl `-not_after` / `-not_before`.
pub fn asn1_utc_from_unix(secs: u64) -> String {
    // Manual calendar (UTC) — avoid chrono dependency (guardrails: no new crates).
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let hour = tod / 3600;
    let min = (tod % 3600) / 60;
    let sec = tod % 60;

    // Civil from days since 1970-01-01 (Howard Hinnant algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!("{y:04}{m:02}{d:02}{hour:02}{min:02}{sec:02}Z")
}

impl AgentState {
    /// Sign `csr_pem` for an authorized role. CSR Subject is ignored (`-subj` forces CN).
    /// Returns `(cert_pem, ca_pem)` — never a client private key (P0-4).
    pub fn sign_csr(&self, csr_pem: &str, role: &str) -> Result<(String, String)> {
        let cn = if role == "host" { CN_HOST } else { CN_GUEST };
        self.sign_csr_with_subj(csr_pem, &format!("/CN={cn}"))
    }

    /// Sign CSR with an explicit OpenSSL `-subj` (WT path embeds UID / serialNumber).
    pub fn sign_csr_with_subj(&self, csr_pem: &str, subj: &str) -> Result<(String, String)> {
        let _guard = self
            .cert_issue_lock
            .lock()
            .map_err(|_| anyhow!("cert_issue_lock poisoned"))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let not_before = asn1_utc_from_unix(now.saturating_sub(60));
        let not_after = asn1_utc_from_unix(now + CERT_TTL_SECS);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        // OpenSSL -set_serial parses decimal unless 0x-prefixed (full nanos hex).
        let serial = format!("0x{stamp:x}");
        let prefix = self.work_dir.join(format!("ephemeral-{stamp}"));
        let csr_path = PathBuf::from(format!("{}.csr.pem", prefix.display()));
        let cert_path = PathBuf::from(format!("{}.cert.pem", prefix.display()));
        let ext_path = PathBuf::from(format!("{}.ext", prefix.display()));

        fs::write(&csr_path, csr_pem).context("write csr")?;
        fs::write(
            &ext_path,
            "basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=clientAuth\n",
        )?;

        // -subj replaces CSR subject (do not trust client-supplied CN). Same as world MtlsIssuer.
        let sign_result = run_openssl(
            &self.openssl,
            &[
                "x509",
                "-req",
                "-in",
                csr_path.to_str().ok_or_else(|| anyhow!("csr path utf8"))?,
                "-CA",
                self.client_ca_cert
                    .to_str()
                    .ok_or_else(|| anyhow!("ca cert path utf8"))?,
                "-CAkey",
                self.client_ca_key
                    .to_str()
                    .ok_or_else(|| anyhow!("ca key path utf8"))?,
                "-set_serial",
                &serial,
                "-out",
                cert_path
                    .to_str()
                    .ok_or_else(|| anyhow!("cert path utf8"))?,
                "-not_before",
                &not_before,
                "-not_after",
                &not_after,
                "-subj",
                subj,
                "-extfile",
                ext_path.to_str().ok_or_else(|| anyhow!("ext path utf8"))?,
            ],
        );

        let result = sign_result.and_then(|_| {
            let cert_pem = fs::read_to_string(&cert_path)?;
            let ca_pem = fs::read_to_string(&self.client_ca_cert)?;
            Ok((cert_pem, ca_pem))
        });

        let _ = fs::remove_file(&csr_path);
        let _ = fs::remove_file(&cert_path);
        let _ = fs::remove_file(&ext_path);
        result
    }
}

pub(crate) fn run_openssl(bin: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new(bin)
        .args(args)
        .output()
        .with_context(|| format!("spawn openssl {:?}", args))?;
    if !out.status.success() {
        return Err(anyhow!(
            "openssl failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}
