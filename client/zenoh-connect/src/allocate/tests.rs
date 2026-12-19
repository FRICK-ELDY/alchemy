use super::*;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

/// Env-mutating tests must not run in parallel with each other.
static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Restores env keys (and optional work dir cleanup) on drop — including panic paths.
struct EnvRestore {
    entries: Vec<(&'static str, Option<String>)>,
    work_dir: Option<PathBuf>,
}

impl EnvRestore {
    fn capture(keys: &[&'static str]) -> Self {
        Self {
            entries: keys.iter().map(|k| (*k, std::env::var(k).ok())).collect(),
            work_dir: None,
        }
    }

    fn set_work_dir(&mut self, path: PathBuf) {
        std::env::set_var("RELAY_MTLS_WORK_DIR", path.display().to_string());
        self.work_dir = Some(path);
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (key, prev) in &self.entries {
            match prev {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
        if let Some(work) = self.work_dir.take() {
            let _ = fs::remove_dir_all(work);
        }
    }
}

fn http_request_complete(buf: &[u8]) -> bool {
    let Some(start) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let Ok(headers) = std::str::from_utf8(&buf[..start]) else {
        return false;
    };
    match headers.lines().find_map(|line| {
        line.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    }) {
        Some(cl) => buf.len() >= start + 4 + cl,
        // No Content-Length: respond after headers to avoid client/server deadlock.
        None => true,
    }
}

/// P0-4: client must send `csr_pem`, ignore any legacy `key_pem`, and install the local key.
#[test]
fn allocate_sends_csr_and_installs_local_key_without_response_key_pem() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut env = EnvRestore::capture(&[
        "ZENOH_TLS_CONNECT_CERT",
        "ZENOH_TLS_CONNECT_KEY",
        "RELAY_MTLS_WORK_DIR",
    ]);
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!("alchemy-mtls-test-allocate-csr-{stamp}"));
    env.set_work_dir(work);

    let captured: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let captured_req = Arc::clone(&captured);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            if buf.len() > 64 * 1024 {
                break;
            }
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if http_request_complete(&buf) {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                    break;
                }
                Err(_) => break,
            }
        }
        let req = String::from_utf8_lossy(&buf).into_owned();
        *captured_req.lock().unwrap() = Some(req);
        // Deliberately include legacy `key_pem` — client must not use it (P0-4).
        let body = serde_json::json!({
            "role": "guest",
            "room_id": "r1",
            "wire_cap": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "cert_pem": "-----BEGIN CERTIFICATE-----\nCSRONLY\n-----END CERTIFICATE-----\n",
            "key_pem": "-----BEGIN PRIVATE KEY-----\nLEGACY-SERVER-KEY\n-----END PRIVATE KEY-----\n",
            "ca_pem": "-----BEGIN CERTIFICATE-----\nCA\n-----END CERTIFICATE-----\n",
            "expires_in": 300,
            "cn": "alchemy-guest",
        })
        .to_string();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.write_all(body.as_bytes());
    });

    let id = allocate(&format!("http://{addr}"), "alloc-token-1").expect("allocate");
    let req = captured.lock().unwrap().clone().expect("captured request");
    assert!(
        req.contains("\"csr_pem\""),
        "request must include csr_pem: {req}"
    );
    assert!(
        req.contains("BEGIN CERTIFICATE REQUEST"),
        "request csr must look like a CSR: {req}"
    );
    assert!(
        req.contains("\"allocation_token\":\"alloc-token-1\""),
        "token missing: {req}"
    );

    let cert = fs::read_to_string(&id.cert_path).unwrap();
    let key = fs::read_to_string(&id.key_path).unwrap();
    assert!(cert.contains("CSRONLY"), "installed cert={cert}");
    assert!(
        !key.contains("LEGACY-SERVER-KEY"),
        "must not install response key_pem: {key}"
    );
    assert!(
        key.contains("BEGIN PRIVATE KEY") || key.contains("BEGIN EC PRIVATE KEY"),
        "must install local ephemeral key: {key}"
    );
    assert_eq!(id.cn, "alchemy-guest");
    // `env` Drop restores TLS/work env and removes work dir (including panic paths).
    drop(env);
}

#[test]
fn should_request_world_mtls_from_tls_connect() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_c = std::env::var("ZENOH_CONNECT").ok();
    let prev_w = std::env::var("WORLD_MTLS").ok();
    std::env::remove_var("WORLD_MTLS");
    std::env::set_var("ZENOH_CONNECT", "tls/example.com:7447");
    assert!(should_request_world_mtls());
    std::env::set_var("ZENOH_CONNECT", "tcp/127.0.0.1:7447");
    assert!(!should_request_world_mtls());
    std::env::set_var("WORLD_MTLS", "1");
    assert!(should_request_world_mtls());
    match prev_c {
        Some(v) => std::env::set_var("ZENOH_CONNECT", v),
        None => std::env::remove_var("ZENOH_CONNECT"),
    }
    match prev_w {
        Some(v) => std::env::set_var("WORLD_MTLS", v),
        None => std::env::remove_var("WORLD_MTLS"),
    }
}

#[test]
fn allocate_skipped_when_url_unset() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_url = std::env::var("RELAY_ALLOCATE_URL").ok();
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    std::env::remove_var("RELAY_ALLOCATE_URL");
    std::env::remove_var("ZENOH_TLS_CONNECT_CERT");
    std::env::remove_var("ZENOH_TLS_CONNECT_KEY");
    let out = allocate_if_configured("tok").expect("none");
    assert!(out.is_none());
    match prev_url {
        Some(v) => std::env::set_var("RELAY_ALLOCATE_URL", v),
        None => std::env::remove_var("RELAY_ALLOCATE_URL"),
    }
    match prev_cert {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_CERT", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_CERT"),
    }
    match prev_key {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_KEY", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_KEY"),
    }
}

#[test]
fn install_world_sets_env_and_cn() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    let prev_work = std::env::var("RELAY_MTLS_WORK_DIR").ok();
    let work = std::env::temp_dir().join(format!(
        "alchemy-mtls-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::env::set_var("RELAY_MTLS_WORK_DIR", work.display().to_string());

    let id = install_world_mtls_pems(
        "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "guest",
        None,
    )
    .expect("install");
    assert_eq!(id.cn, "alchemy-guest");
    assert_eq!(id.expires_in, WORLD_MTLS_SOFT_TTL_SECS);
    assert_eq!(
        std::env::var("ZENOH_TLS_CONNECT_CERT").unwrap(),
        id.cert_path.display().to_string()
    );
    assert_eq!(
        std::env::var("ZENOH_TLS_CONNECT_KEY").unwrap(),
        id.key_path.display().to_string()
    );
    let _ = fs::remove_dir_all(&work);
    match prev_cert {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_CERT", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_CERT"),
    }
    match prev_key {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_KEY", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_KEY"),
    }
    match prev_work {
        Some(v) => std::env::set_var("RELAY_MTLS_WORK_DIR", v),
        None => std::env::remove_var("RELAY_MTLS_WORK_DIR"),
    }
}

#[test]
fn install_does_not_delete_static_env_paths() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    let prev_work = std::env::var("RELAY_MTLS_WORK_DIR").ok();

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let static_dir = std::env::temp_dir().join(format!("alchemy-static-mtls-{stamp}"));
    fs::create_dir_all(&static_dir).unwrap();
    let static_cert = static_dir.join("static.cert.pem");
    let static_key = static_dir.join("static.key.pem");
    fs::write(&static_cert, "static-cert").unwrap();
    fs::write(&static_key, "static-key").unwrap();
    std::env::set_var("ZENOH_TLS_CONNECT_CERT", static_cert.display().to_string());
    std::env::set_var("ZENOH_TLS_CONNECT_KEY", static_key.display().to_string());

    let work = std::env::temp_dir().join(format!("alchemy-mtls-test-{stamp}"));
    std::env::set_var("RELAY_MTLS_WORK_DIR", work.display().to_string());

    let _ = install_world_mtls_pems(
        "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----\n",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "host",
        Some(120),
    )
    .expect("install");

    assert!(static_cert.is_file(), "static cert must survive");
    assert!(static_key.is_file(), "static key must survive");

    let _ = fs::remove_dir_all(&work);
    let _ = fs::remove_dir_all(&static_dir);
    match prev_cert {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_CERT", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_CERT"),
    }
    match prev_key {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_KEY", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_KEY"),
    }
    match prev_work {
        Some(v) => std::env::set_var("RELAY_MTLS_WORK_DIR", v),
        None => std::env::remove_var("RELAY_MTLS_WORK_DIR"),
    }
}

#[test]
fn soft_ttl_parses_rfc3339_z() {
    assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_rfc3339_unix("1970-01-01T00:05:00Z"), Some(300));
    let future = soft_ttl_secs_from_expires_at("2099-01-01T00:00:00Z");
    assert!(future.is_some_and(|s| s > 60));
}

#[test]
fn reinstall_removes_previous_managed_pems() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    let prev_work = std::env::var("RELAY_MTLS_WORK_DIR").ok();
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!("alchemy-mtls-test-reinstall-{stamp}"));
    std::env::set_var("RELAY_MTLS_WORK_DIR", work.display().to_string());

    let first = install_world_mtls_pems(
        "-----BEGIN CERTIFICATE-----\nFIRST\n-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\nFIRST\n-----END PRIVATE KEY-----\n",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "guest",
        Some(60),
    )
    .expect("first install");
    assert!(first.cert_path.is_file());
    assert!(first.key_path.is_file());

    let second = install_world_mtls_pems(
        "-----BEGIN CERTIFICATE-----\nSECOND\n-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\nSECOND\n-----END PRIVATE KEY-----\n",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "guest",
        Some(60),
    )
    .expect("second install");
    assert!(second.cert_path.is_file());
    assert!(second.key_path.is_file());
    assert!(
        !first.cert_path.exists(),
        "previous managed cert must be removed"
    );
    assert!(
        !first.key_path.exists(),
        "previous managed key must be removed"
    );

    let _ = fs::remove_dir_all(&work);
    match prev_cert {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_CERT", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_CERT"),
    }
    match prev_key {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_KEY", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_KEY"),
    }
    match prev_work {
        Some(v) => std::env::set_var("RELAY_MTLS_WORK_DIR", v),
        None => std::env::remove_var("RELAY_MTLS_WORK_DIR"),
    }
}

#[test]
fn sweep_removes_stale_orphan_pems() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    let prev_work = std::env::var("RELAY_MTLS_WORK_DIR").ok();
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!("alchemy-mtls-test-sweep-{stamp}"));
    fs::create_dir_all(&work).unwrap();
    std::env::set_var("RELAY_MTLS_WORK_DIR", work.display().to_string());

    let aged = SystemTime::now()
        .checked_sub(Duration::from_secs(MTLS_TEMP_STALE_SECS + 30))
        .expect("clock");
    let orphan = work.join("client-orphan-stale.key.pem");
    fs::write(&orphan, "orphan-key").unwrap();
    let file = fs::File::options().write(true).open(&orphan).unwrap();
    file.set_modified(aged).unwrap();
    drop(file);

    let fresh = work.join("world-mtls-orphan-fresh.key.pem");
    fs::write(&fresh, "fresh-key").unwrap();

    // Non-managed name must never be swept even when aged.
    let foreign = work.join("ca-cert.pem");
    fs::write(&foreign, "ca").unwrap();
    let file = fs::File::options().write(true).open(&foreign).unwrap();
    file.set_modified(aged).unwrap();
    drop(file);

    let id = install_world_mtls_pems(
        "-----BEGIN CERTIFICATE-----\nSWEEP\n-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\nSWEEP\n-----END PRIVATE KEY-----\n",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "host",
        Some(60),
    )
    .expect("install");

    assert!(!orphan.exists(), "stale managed orphan must be swept");
    assert!(
        fresh.is_file(),
        "fresh managed orphan under stale threshold must remain"
    );
    assert!(foreign.is_file(), "non-managed PEM must not be swept");
    assert!(id.cert_path.is_file());
    assert!(id.key_path.is_file());

    let _ = fs::remove_dir_all(&work);
    match prev_cert {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_CERT", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_CERT"),
    }
    match prev_key {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_KEY", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_KEY"),
    }
    match prev_work {
        Some(v) => std::env::set_var("RELAY_MTLS_WORK_DIR", v),
        None => std::env::remove_var("RELAY_MTLS_WORK_DIR"),
    }
}

#[cfg(unix)]
#[test]
fn write_secret_sets_unix_0600() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use std::os::unix::fs::PermissionsExt;
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    let prev_work = std::env::var("RELAY_MTLS_WORK_DIR").ok();
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!("alchemy-mtls-test-mode-{stamp}"));
    std::env::set_var("RELAY_MTLS_WORK_DIR", work.display().to_string());

    let id = install_world_mtls_pems(
        "-----BEGIN CERTIFICATE-----\nMODE\n-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\nMODE\n-----END PRIVATE KEY-----\n",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "guest",
        Some(60),
    )
    .expect("install");
    let mode = fs::metadata(&id.key_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let _ = fs::remove_dir_all(&work);
    match prev_cert {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_CERT", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_CERT"),
    }
    match prev_key {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_KEY", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_KEY"),
    }
    match prev_work {
        Some(v) => std::env::set_var("RELAY_MTLS_WORK_DIR", v),
        None => std::env::remove_var("RELAY_MTLS_WORK_DIR"),
    }
}

#[cfg(windows)]
#[test]
fn write_secret_applies_windows_user_dacl() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev_cert = std::env::var("ZENOH_TLS_CONNECT_CERT").ok();
    let prev_key = std::env::var("ZENOH_TLS_CONNECT_KEY").ok();
    let prev_work = std::env::var("RELAY_MTLS_WORK_DIR").ok();
    let stamp = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let work = std::env::temp_dir().join(format!("alchemy-mtls-test-acl-{stamp}"));
    std::env::set_var("RELAY_MTLS_WORK_DIR", work.display().to_string());

    let id = install_world_mtls_pems(
        "-----BEGIN CERTIFICATE-----\nACL\n-----END CERTIFICATE-----\n",
        "-----BEGIN PRIVATE KEY-----\nACL\n-----END PRIVATE KEY-----\n",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "guest",
        Some(60),
    )
    .expect("install with icacls");
    let principal = windows_acl_principal().expect("principal");
    let out = std::process::Command::new("icacls")
        .arg(id.key_path.display().to_string())
        .output()
        .expect("icacls read");
    assert!(out.status.success());
    let listing = String::from_utf8_lossy(&out.stdout);
    let listing_lower = listing.to_ascii_lowercase();
    // Assert DACL content, not icacls line wrapping (long paths may put ACE on the next line).
    assert!(
        !listing.contains("(I)"),
        "expected non-inherited DACL, got:\n{listing}"
    );
    assert!(
        listing_lower.contains(&principal.to_ascii_lowercase()),
        "expected current-user ACE for {principal}, got:\n{listing}"
    );
    assert!(
        listing.contains("(R,W)") || listing.contains("(W,R)"),
        "expected (R,W) for current user, got:\n{listing}"
    );
    for forbidden in [
        "everyone",
        "builtin\\users",
        "builtin\\administrators",
        "nt authority\\system",
    ] {
        assert!(
            !listing_lower.contains(forbidden),
            "{forbidden} must not remain on DACL:\n{listing}"
        );
    }

    let _ = fs::remove_dir_all(&work);
    match prev_cert {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_CERT", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_CERT"),
    }
    match prev_key {
        Some(v) => std::env::set_var("ZENOH_TLS_CONNECT_KEY", v),
        None => std::env::remove_var("ZENOH_TLS_CONNECT_KEY"),
    }
    match prev_work {
        Some(v) => std::env::set_var("RELAY_MTLS_WORK_DIR", v),
        None => std::env::remove_var("RELAY_MTLS_WORK_DIR"),
    }
}
