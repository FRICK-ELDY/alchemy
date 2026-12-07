//! OpenSSL CLI version gate (P1-5 / W3).
//!
//! Guarantees: `sign_csr` needs `openssl x509 -req -not_before/-not_after`, which exist only in
//! OpenSSL **3.4+**. [`ensure_supported`] runs `<bin> version` once at startup and refuses to
//! serve when the binary is missing, unparsable (LibreSSL included), or older than
//! [`MIN_VERSION`]. The error names the found version, the requirement, and `OPENSSL_BIN`.
//! The probe is bounded (5s; the child is killed and reaped on expiry) and pre-release /
//! vendor-suffixed versions are refused (fail-closed).
//!
//! Non-guarantees: this checks the version string only — it does not probe flag support, and a
//! distro that back-ports the flags into an older version number is still refused (fail-closed).
//! Certificate NotAfter / CN enforcement is unchanged and lives in `sign_csr`.

use anyhow::{anyhow, Context, Result};
use std::fmt;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// First OpenSSL release whose `x509` command accepts `-not_before` / `-not_after`.
pub(crate) const MIN_VERSION: OpensslVersion = OpensslVersion {
    major: 3,
    minor: 4,
    patch: 0,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OpensslVersion {
    pub(crate) major: u32,
    pub(crate) minor: u32,
    pub(crate) patch: u32,
}

impl fmt::Display for OpensslVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Parse the first line of `openssl version`, e.g. `OpenSSL 3.5.9 29 Sep 2026 (Library: ...)`.
///
/// Only the `OpenSSL ` product is accepted: LibreSSL (`LibreSSL 3.9.0`) reports a similar number
/// but has a different CLI, so it must not pass the gate.
pub(crate) fn parse_version(output: &str) -> Result<OpensslVersion> {
    let line = output.lines().next().unwrap_or("").trim();
    let rest = line
        .strip_prefix("OpenSSL ")
        .ok_or_else(|| anyhow!("not an OpenSSL binary (version output: {line:?})"))?;
    let token = rest
        .split_whitespace()
        .next()
        .ok_or_else(|| anyhow!("missing version number (version output: {line:?})"))?;
    let mut parts = token.split('.');
    // Letter-suffixed patch levels (`1.1.1w`) existed only in 1.x; 3.x+ never uses them, so a
    // suffix there (`3.4.0dev`, `3.4.0rc`) means a pre-release / vendor build and is refused.
    let letters_in_patch = token.starts_with("1.");
    let mut next = |name: &str, allow_letters: bool| -> Result<u32> {
        let p = parts
            .next()
            .ok_or_else(|| anyhow!("missing {name} in {token:?} (version output: {line:?})"))?;
        let digits_len = p.chars().take_while(char::is_ascii_digit).count();
        let (digits, tail) = p.split_at(digits_len);
        // Anything but an allowed letter suffix after the digits (`-alpha1`, `+quic`, stray text)
        // is refused rather than silently ignored (fail-closed).
        let tail_ok =
            tail.is_empty() || (allow_letters && tail.chars().all(|c| c.is_ascii_alphabetic()));
        if !tail_ok {
            return Err(anyhow!(
                "unsupported {name} {p:?} in {token:?} (version output: {line:?})"
            ));
        }
        digits
            .parse()
            .with_context(|| format!("bad {name} in {token:?} (version output: {line:?})"))
    };
    let major = next("major", false)?;
    let minor = next("minor", false)?;
    let patch = next("patch", letters_in_patch)?;
    if parts.next().is_some() {
        return Err(anyhow!(
            "unexpected extra version components in {token:?} (version output: {line:?})"
        ));
    }
    Ok(OpensslVersion {
        major,
        minor,
        patch,
    })
}

/// Pure gate so the policy is testable without spawning a process.
pub(crate) fn check_version(found: OpensslVersion) -> Result<()> {
    if found < MIN_VERSION {
        return Err(anyhow!(
            "OpenSSL {found} is too old: relay-agent needs OpenSSL {MIN_VERSION}+ \
             (`x509 -not_before` / `-not_after`). Install a newer build and point OPENSSL_BIN at it"
        ));
    }
    Ok(())
}

/// Bound on the `version` probe so a wrong `OPENSSL_BIN` cannot hang startup silently.
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Cap on captured stdout / stderr per stream (a version banner is a few dozen bytes).
const PROBE_OUTPUT_CAP: usize = 64 * 1024;

/// Bytes captured so far from one child pipe; `done` flips on EOF.
struct Captured {
    buf: Mutex<Vec<u8>>,
    done: AtomicBool,
}

/// Drain `r` on its own thread so a chatty binary cannot block on a full pipe. Bytes are
/// published as they arrive, so a grandchild that keeps the pipe open (EOF never comes) still
/// leaves everything read so far available. Past the cap, bytes are read and discarded.
fn drain<R: Read + Send + 'static>(mut r: R) -> Arc<Captured> {
    let cap = Arc::new(Captured {
        buf: Mutex::new(Vec::new()),
        done: AtomicBool::new(false),
    });
    let shared = Arc::clone(&cap);
    thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            let n = match r.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                // EINTR is not EOF: stopping here would drop the pipe under a running child.
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            if let Ok(mut buf) = shared.buf.lock() {
                let room = PROBE_OUTPUT_CAP.saturating_sub(buf.len());
                buf.extend_from_slice(&chunk[..n.min(room)]);
            }
        }
        shared.done.store(true, Ordering::Release);
    });
    cap
}

/// Wait up to `grace` for EOF, then return what was captured (possibly partial).
fn snapshot(cap: &Captured, grace: Duration) -> Vec<u8> {
    let deadline = Instant::now() + grace;
    while !cap.done.load(Ordering::Acquire) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    cap.buf.lock().map(|b| b.clone()).unwrap_or_default()
}

/// Kills and reaps the child on every exit path (timeout, `?`, panic). After a normal exit,
/// `kill` is a no-op error and `wait` returns the cached status.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Spawn `cmd`, wait at most `timeout`, and kill + reap the child on expiry.
///
/// Returns `(exit status, stdout, stderr)`. Output readers get a short grace period after exit.
/// Non-guarantee: only the direct child is killed, not a process tree (a `.cmd` / shim wrapper's
/// own children may outlive it); a grandchild holding a pipe open yields partial output, not a hang.
fn run_probe(mut cmd: Command, timeout: Duration) -> Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let mut guard = ChildGuard(
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("spawn")?,
    );
    let out = drain(guard.0.stdout.take().context("stdout pipe")?);
    let err = drain(guard.0.stderr.take().context("stderr pipe")?);

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = guard.0.try_wait().context("try_wait")? {
            break status;
        }
        if Instant::now() >= deadline {
            return Err(anyhow!("did not exit within {timeout:?} (killed)"));
        }
        thread::sleep(Duration::from_millis(20));
    };
    let grace = Duration::from_secs(1);
    Ok((status, snapshot(&out, grace), snapshot(&err, grace)))
}

/// Shorten captured streams for error messages (they may be up to [`PROBE_OUTPUT_CAP`]).
fn preview(s: &str) -> String {
    const MAX: usize = 300;
    let s = s.trim();
    match s.char_indices().nth(MAX) {
        Some((i, _)) => format!("{}…(truncated)", &s[..i]),
        None => s.to_owned(),
    }
}
/// Turn a finished `version` probe into a detected version (pure; testable without a process).
fn interpret_probe(
    bin: &Path,
    success: bool,
    status: &str,
    stdout: &str,
    stderr: &str,
) -> Result<OpensslVersion> {
    if !success {
        return Err(anyhow!(
            "{} version failed ({status}); stdout={:?} stderr={:?}. relay-agent needs OpenSSL {MIN_VERSION}+; set OPENSSL_BIN",
            bin.display(),
            preview(stdout),
            preview(stderr)
        ));
    }
    let found = parse_version(stdout).with_context(|| {
        format!(
            "cannot determine OpenSSL version of {} (relay-agent needs OpenSSL {MIN_VERSION}+; set OPENSSL_BIN)",
            bin.display()
        )
    })?;
    check_version(found).with_context(|| format!("OPENSSL_BIN={}", bin.display()))?;
    Ok(found)
}

/// Run `<bin> version` and apply [`check_version`]. Returns the detected version.
pub(crate) fn ensure_supported(bin: &Path) -> Result<OpensslVersion> {
    if bin.as_os_str().is_empty() {
        return Err(anyhow!(
            "OPENSSL_BIN is empty; unset it or point it at an OpenSSL {MIN_VERSION}+ binary"
        ));
    }
    let mut cmd = Command::new(bin);
    cmd.arg("version");
    let (status, stdout, stderr) = run_probe(cmd, VERSION_PROBE_TIMEOUT).with_context(|| {
        format!(
            "{} version (relay-agent needs OpenSSL {MIN_VERSION}+; set OPENSSL_BIN)",
            bin.display()
        )
    })?;
    interpret_probe(
        bin,
        status.success(),
        &status.to_string(),
        &String::from_utf8_lossy(&stdout),
        &String::from_utf8_lossy(&stderr),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u32, minor: u32, patch: u32) -> OpensslVersion {
        OpensslVersion {
            major,
            minor,
            patch,
        }
    }

    #[test]
    fn parses_openssl_3_line() {
        let s = "OpenSSL 3.5.9 29 Sep 2026 (Library: OpenSSL 3.5.9 29 Sep 2026)\n";
        assert_eq!(parse_version(s).unwrap(), v(3, 5, 9));
    }

    #[test]
    fn parses_letter_suffix_and_double_space() {
        assert_eq!(
            parse_version("OpenSSL 1.1.1w  11 Sep 2023").unwrap(),
            v(1, 1, 1)
        );
    }

    #[test]
    fn parses_real_ubuntu_24_04_output_and_gate_refuses_it() {
        let s = "OpenSSL 3.0.13 30 Jan 2024 (Library: OpenSSL 3.0.13 30 Jan 2024)";
        let found = parse_version(s).unwrap();
        assert_eq!(found, v(3, 0, 13));
        assert!(check_version(found).is_err());
    }

    #[test]
    fn rejects_suffixed_or_malformed_versions_fail_closed() {
        // pre-release / vendor builds and stray text are refused, not truncated to 3.4.0.
        assert!(parse_version("OpenSSL 3.4.0-alpha1 22 Oct 2024").is_err());
        assert!(parse_version("OpenSSL 3.1.5+quic 30 Jan 2024").is_err());
        assert!(parse_version("OpenSSL 3rc.4.0 1 Jan 2025").is_err());
        assert!(parse_version("OpenSSL 3.4a.0 1 Jan 2025").is_err());
        assert!(parse_version("OpenSSL 3.4.0.1 1 Jan 2025").is_err());
        // letter suffix is a 1.x-only convention: 3.x+ with letters is a pre-release / vendor build.
        assert!(parse_version("OpenSSL 3.4.0dev 1 Jan 2025").is_err());
        assert!(parse_version("OpenSSL 3.4.0rc 1 Jan 2025").is_err());
        assert!(parse_version("OpenSSL 3.4.0fips 1 Jan 2025").is_err());
    }

    #[test]
    fn rejects_libressl_and_garbage() {
        assert!(parse_version("LibreSSL 3.9.0").is_err());
        assert!(parse_version("").is_err());
        assert!(parse_version("OpenSSL ").is_err());
        assert!(parse_version("OpenSSL 3.x.1").is_err());
        assert!(parse_version("OpenSSL 3.4").is_err());
    }

    #[test]
    fn gate_refuses_below_3_4() {
        // Git for Windows 3.2.3 (W3) and Ubuntu 24.04 default 3.0.x must be refused.
        assert!(check_version(v(3, 2, 3)).is_err());
        assert!(check_version(v(3, 0, 13)).is_err());
        assert!(check_version(v(1, 1, 1)).is_err());
        assert!(check_version(v(3, 3, 9)).is_err());
    }

    #[test]
    fn gate_accepts_3_4_and_newer() {
        assert!(check_version(v(3, 4, 0)).is_ok());
        assert!(check_version(v(3, 5, 9)).is_ok());
        assert!(check_version(v(4, 0, 0)).is_ok());
    }

    #[test]
    fn too_old_error_names_found_requirement_and_env() {
        let msg = check_version(v(3, 2, 3)).unwrap_err().to_string();
        assert!(msg.contains("3.2.3"), "{msg}");
        assert!(msg.contains("3.4.0"), "{msg}");
        assert!(msg.contains("OPENSSL_BIN"), "{msg}");
    }

    #[test]
    fn run_probe_kills_a_child_that_outlives_the_timeout() {
        // No network / PATH-order dependence: PowerShell ships with Windows, `sleep` with POSIX.
        #[cfg(windows)]
        let cmd = {
            let mut c = Command::new("powershell");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 30",
            ]);
            c
        };
        #[cfg(not(windows))]
        let cmd = {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        };
        let started = Instant::now();
        let err = run_probe(cmd, Duration::from_millis(500)).unwrap_err();
        assert!(err.to_string().contains("did not exit"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// Yields `data` (after one EINTR), then blocks until `gate` is dropped, then reports EOF.
    struct GatedReader {
        data: Vec<u8>,
        interrupted: bool,
        gate: std::sync::mpsc::Receiver<()>,
    }

    impl Read for GatedReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            if !self.data.is_empty() {
                let n = self.data.len().min(out.len());
                out[..n].copy_from_slice(&self.data[..n]);
                self.data.drain(..n);
                return Ok(n);
            }
            let _ = self.gate.recv(); // Err once the sender is dropped
            Ok(0)
        }
    }

    fn wait_until(mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < deadline, "condition not reached in time");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn captured_len(cap: &Captured) -> usize {
        cap.buf.lock().unwrap().len()
    }

    #[test]
    fn drain_retries_eintr_publishes_partial_output_before_eof_and_caps_it() {
        let banner = b"OpenSSL 3.5.9 29 Sep 2026".to_vec();
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let cap = drain(GatedReader {
            data: banner.clone(),
            interrupted: false,
            gate: gate_rx,
        });
        // Bytes are visible while the pipe is still open (EOF not reached): no wait on `done`.
        wait_until(|| captured_len(&cap) == banner.len());
        assert!(
            !cap.done.load(Ordering::Acquire),
            "EOF must not have arrived yet"
        );
        assert_eq!(snapshot(&cap, Duration::from_millis(30)), banner);
        drop(gate_tx);
        wait_until(|| cap.done.load(Ordering::Acquire));
        assert_eq!(snapshot(&cap, Duration::from_secs(1)), banner);

        // Output past the cap is read and discarded; the buffer never exceeds it.
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let big = drain(GatedReader {
            data: vec![b'x'; PROBE_OUTPUT_CAP * 2],
            interrupted: false,
            gate: gate_rx,
        });
        wait_until(|| captured_len(&big) == PROBE_OUTPUT_CAP);
        drop(gate_tx);
        wait_until(|| big.done.load(Ordering::Acquire));
        assert_eq!(captured_len(&big), PROBE_OUTPUT_CAP);
    }
    #[test]
    fn preview_truncates_long_streams() {
        assert_eq!(preview("  short \n"), "short");
        let long = "y".repeat(1000);
        let p = preview(&long);
        assert!(p.len() < 400 && p.ends_with("(truncated)"), "{p}");
    }

    #[test]
    fn interpret_probe_reports_status_streams_requirement_and_env_on_failure() {
        let bin = Path::new("fake-openssl");
        let err = interpret_probe(bin, false, "exit code: 3221225781", "", "").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("fake-openssl"), "{msg}");
        assert!(msg.contains("3221225781"), "{msg}");
        assert!(msg.contains("3.4.0"), "{msg}");
        assert!(msg.contains("OPENSSL_BIN"), "{msg}");

        // success exit but not an OpenSSL banner (wrong binary) is refused with context.
        let err =
            interpret_probe(bin, true, "exit code: 0", "usage: other-tool\n", "").unwrap_err();
        assert!(format!("{err:#}").contains("OPENSSL_BIN"), "{err:#}");

        assert_eq!(
            interpret_probe(bin, true, "exit code: 0", "OpenSSL 3.4.1 11 Feb 2025\n", "").unwrap(),
            v(3, 4, 1)
        );
        assert!(
            interpret_probe(bin, true, "exit code: 0", "OpenSSL 3.2.3 3 Sep 2024\n", "").is_err()
        );
    }

    #[test]
    fn empty_openssl_bin_is_an_explicit_error() {
        let err = ensure_supported(Path::new("")).unwrap_err();
        assert!(err.to_string().contains("OPENSSL_BIN is empty"), "{err}");
    }

    #[test]
    fn missing_binary_is_an_explicit_error() {
        let err = ensure_supported(Path::new("alchemy-no-such-openssl-binary")).unwrap_err();
        assert!(format!("{err:#}").contains("OPENSSL_BIN"), "{err:#}");
    }
}
