//! Remote promote / negotiate / blob upload / push (x00cd / s-1105).
//!
//! # Guarantees
//! - [`HttpRemote`] disables HTTP redirects (`redirects(0)`) and rejects any `3xx` response
//!   fail-closed with [`VcsStoreError::RedirectRejected`] so Bearer JWTs never follow redirects.
//! - [`HttpRemote`] enforces connect / read / write timeouts on every request.
//! - [`validate_repo_id`] rejects empty, overlong, or non-segment `repo_id` / `node_id` values
//!   (`/`, `\`, `..`, `?`, `#`, `%`, whitespace, control chars) before any network I/O.
//!
//! # Non-guarantees
//! - Clone / fetch / pull or SSH transport.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::VcsStoreError;

/// Default TCP/TLS connect timeout for [`HttpRemote`].
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Default HTTP response read timeout for [`HttpRemote`].
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Default HTTP request write timeout for [`HttpRemote`].
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum length of a `repo_id` or `node_id` URL path segment.
const MAX_ID_LEN: usize = 128;

#[derive(Debug, Clone, Serialize)]
pub struct NegotiateRequest {
    pub ref_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_commit_hash: Option<String>,
    pub new_commit_hash: String,
    pub object_hashes: Vec<String>,
    pub blob_blake3s: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NegotiateResult {
    pub missing_object_hashes: Vec<String>,
    pub missing_blob_blake3s: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PushObject {
    pub hash_hex: String,
    pub bytes_b64: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PushRequest {
    pub ref_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_commit_hash: Option<String>,
    pub new_commit_hash: String,
    pub objects: Vec<PushObject>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RemoteRef {
    pub ref_id: String,
    pub repo_id: String,
    pub name: String,
    pub kind: String,
    pub commit_hash: String,
    pub protected: bool,
    pub is_frozen: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PushResult {
    #[serde(rename = "ref")]
    pub vref: RemoteRef,
}

/// Response from `POST /api/v1/drive/nodes/:node_id/promote_vcs` (s-1105).
#[derive(Debug, Clone, Deserialize)]
pub struct PromoteResult {
    pub repo_id: String,
    pub default_branch: String,
    pub head_commit_hash: String,
    #[serde(default)]
    pub head_commit_bytes_b64: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ErrorBody {
    error: String,
}

/// Validate a `repo_id` or `node_id` as a strict single URL path segment (s-1105).
///
/// Rejects empty strings, lengths > 128, `..`, `/`, `\`, `?`, `#`, `%`, whitespace,
/// and control characters. Only ASCII `[A-Za-z0-9_-]` are accepted.
pub fn validate_repo_id(id: &str) -> Result<(), VcsStoreError> {
    let ok = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(VcsStoreError::InvalidRepoId(id.to_string()))
    }
}

/// Transport used by [`crate::Store::push`].
pub trait Remote {
    fn negotiate(
        &self,
        token: &str,
        repo_id: &str,
        req: &NegotiateRequest,
    ) -> Result<NegotiateResult, VcsStoreError>;

    fn upload_blob(&self, token: &str, bytes: &[u8]) -> Result<String, VcsStoreError>;

    fn push(
        &self,
        token: &str,
        repo_id: &str,
        req: &PushRequest,
    ) -> Result<PushResult, VcsStoreError>;
}

/// Hardened `ureq` client against assets-server `/api/v1` (s-1105: `redirects(0)` + timeouts).
pub struct HttpRemote {
    base_url: String,
    agent: ureq::Agent,
}

impl HttpRemote {
    /// Construct an [`HttpRemote`] with default connect/read/write timeouts and `redirects(0)`.
    pub fn new(base_url: impl Into<String>) -> Self {
        Self::with_timeouts(
            base_url,
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_READ_TIMEOUT,
            DEFAULT_WRITE_TIMEOUT,
        )
    }

    /// Construct an [`HttpRemote`] with explicit connect/read/write timeouts and `redirects(0)`.
    pub fn with_timeouts(
        base_url: impl Into<String>,
        connect_timeout: Duration,
        read_timeout: Duration,
        write_timeout: Duration,
    ) -> Self {
        let mut base = base_url.into();
        while base.ends_with('/') {
            base.pop();
        }
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(connect_timeout)
            .timeout_read(read_timeout)
            .timeout_write(write_timeout)
            .build();
        Self {
            base_url: base,
            agent,
        }
    }

    /// Promote an owner's Drive Prefab node to a Spatial VCS repo (idempotent; s-1105).
    pub fn promote_prefab(
        &self,
        token: &str,
        node_id: &str,
    ) -> Result<PromoteResult, VcsStoreError> {
        validate_repo_id(node_id)?;
        let path = format!("/api/v1/drive/nodes/{node_id}/promote_vcs");
        let resp = self
            .auth_request("POST", &path, token)
            .set("Content-Type", "application/json")
            .send_bytes(&[]);
        Self::read_json(resp)
    }

    fn auth_request(&self, method: &str, path: &str, token: &str) -> ureq::Request {
        let url = format!("{}{}", self.base_url, path);
        self.agent
            .request(method, &url)
            .set("Authorization", &format!("Bearer {token}"))
    }

    fn read_json<T: for<'de> Deserialize<'de>>(
        resp: Result<ureq::Response, ureq::Error>,
    ) -> Result<T, VcsStoreError> {
        match resp {
            Ok(r) => {
                let status = r.status();
                if (300..400).contains(&status) {
                    return Err(VcsStoreError::RedirectRejected { status });
                }
                r.into_json::<T>()
                    .map_err(|e| VcsStoreError::Remote(e.to_string()))
            }
            Err(ureq::Error::Status(code, resp)) => {
                if (300..400).contains(&code) {
                    return Err(VcsStoreError::RedirectRejected { status: code });
                }
                let body = resp.into_string().unwrap_or_default();
                let msg = serde_json::from_str::<ErrorBody>(&body)
                    .map(|e| e.error)
                    .unwrap_or(body);
                Err(VcsStoreError::HttpStatus {
                    status: code,
                    body: msg,
                })
            }
            Err(e) => Err(VcsStoreError::Remote(e.to_string())),
        }
    }
}

impl Remote for HttpRemote {
    fn negotiate(
        &self,
        token: &str,
        repo_id: &str,
        req: &NegotiateRequest,
    ) -> Result<NegotiateResult, VcsStoreError> {
        validate_repo_id(repo_id)?;
        let path = format!("/api/v1/vcs/repos/{repo_id}/negotiate");
        let resp = self
            .auth_request("POST", &path, token)
            .set("Content-Type", "application/json")
            .send_json(ureq::json!(req));
        Self::read_json(resp)
    }

    fn upload_blob(&self, token: &str, bytes: &[u8]) -> Result<String, VcsStoreError> {
        let resp = self
            .auth_request("POST", "/api/v1/blobs", token)
            .set("Content-Type", "application/octet-stream")
            .send_bytes(bytes);
        #[derive(Deserialize)]
        struct UploadResp {
            blake3: String,
        }
        let parsed: UploadResp = Self::read_json(resp)?;
        Ok(parsed.blake3)
    }

    fn push(
        &self,
        token: &str,
        repo_id: &str,
        req: &PushRequest,
    ) -> Result<PushResult, VcsStoreError> {
        validate_repo_id(repo_id)?;
        let path = format!("/api/v1/vcs/repos/{repo_id}/push");
        let resp = self
            .auth_request("POST", &path, token)
            .set("Content-Type", "application/json")
            .send_json(ureq::json!(req));
        Self::read_json(resp)
    }
}

/// In-memory remote for unit tests (no network).
#[derive(Debug, Default)]
pub struct MockRemote {
    pub negotiate_calls: std::cell::RefCell<usize>,
    pub push_calls: std::cell::RefCell<usize>,
    pub uploaded_blobs: std::cell::RefCell<Vec<Vec<u8>>>,
    pub last_push: std::cell::RefCell<Option<PushRequest>>,
    pub missing_objects: Vec<String>,
    pub missing_blobs: Vec<String>,
    /// When set, push response tip differs from request (tests RemoteTipMismatch).
    pub override_push_tip: Option<String>,
}

impl Remote for MockRemote {
    fn negotiate(
        &self,
        _token: &str,
        repo_id: &str,
        _req: &NegotiateRequest,
    ) -> Result<NegotiateResult, VcsStoreError> {
        validate_repo_id(repo_id)?;
        *self.negotiate_calls.borrow_mut() += 1;
        Ok(NegotiateResult {
            missing_object_hashes: self.missing_objects.clone(),
            missing_blob_blake3s: self.missing_blobs.clone(),
        })
    }

    fn upload_blob(&self, _token: &str, bytes: &[u8]) -> Result<String, VcsStoreError> {
        self.uploaded_blobs.borrow_mut().push(bytes.to_vec());
        let dig = blake3::hash(bytes);
        Ok(dig.to_hex().to_string())
    }

    fn push(
        &self,
        _token: &str,
        repo_id: &str,
        req: &PushRequest,
    ) -> Result<PushResult, VcsStoreError> {
        validate_repo_id(repo_id)?;
        *self.push_calls.borrow_mut() += 1;
        *self.last_push.borrow_mut() = Some(req.clone());
        let commit_hash = self
            .override_push_tip
            .clone()
            .unwrap_or_else(|| req.new_commit_hash.clone());
        Ok(PushResult {
            vref: RemoteRef {
                ref_id: "ref-test".into(),
                repo_id: repo_id.into(),
                name: req.ref_name.clone(),
                kind: "branch".into(),
                commit_hash,
                protected: false,
                is_frozen: false,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    use super::*;

    fn sample_negotiate() -> NegotiateRequest {
        NegotiateRequest {
            ref_name: "main".into(),
            old_commit_hash: None,
            new_commit_hash: "a".repeat(64),
            object_hashes: vec![],
            blob_blake3s: vec![],
        }
    }

    fn sample_push() -> PushRequest {
        PushRequest {
            ref_name: "main".into(),
            old_commit_hash: None,
            new_commit_hash: "a".repeat(64),
            objects: vec![],
        }
    }

    #[test]
    fn validate_repo_id_rejects_traversal_and_special_chars() {
        assert!(validate_repo_id("11111111-2222-3333-4444-555555555555").is_ok());
        assert!(validate_repo_id("repo_abc-01").is_ok());
        for bad in [
            "",
            "../other",
            "a/b",
            "a\\b",
            "repo?admin=1",
            "repo#frag",
            "repo%2fother",
            "repo with space",
            "repo\x00null",
            "repo\r\nheader",
            "..",
            &"a".repeat(129),
        ] {
            assert!(
                matches!(validate_repo_id(bad), Err(VcsStoreError::InvalidRepoId(_))),
                "expected InvalidRepoId for {bad:?}"
            );
        }
    }

    #[test]
    fn http_remote_rejects_invalid_repo_id_before_network() -> Result<(), Box<dyn std::error::Error>>
    {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let remote = HttpRemote::new(format!("http://{addr}"));

        assert!(matches!(
            remote.negotiate("tok", "../escape", &sample_negotiate()),
            Err(VcsStoreError::InvalidRepoId(_))
        ));
        assert!(matches!(
            remote.push("tok", "a/b?x=1", &sample_push()),
            Err(VcsStoreError::InvalidRepoId(_))
        ));
        assert!(matches!(
            remote.promote_prefab("tok", "node#frag"),
            Err(VcsStoreError::InvalidRepoId(_))
        ));
        // Confirm zero TCP connections reached the listener.
        assert!(listener.accept().is_err());
        Ok(())
    }

    #[test]
    fn http_remote_rejects_3xx_redirect_without_following() -> Result<(), Box<dyn std::error::Error>>
    {
        // Target listener that must NEVER receive a redirected request.
        let target = TcpListener::bind("127.0.0.1:0")?;
        let target_addr = target.local_addr()?;
        target.set_nonblocking(true)?;

        let redirector = TcpListener::bind("127.0.0.1:0")?;
        let redir_addr = redirector.local_addr()?;
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = Arc::clone(&hits);

        let handle = thread::spawn(move || {
            for _ in 0..4 {
                if let Ok((mut stream, _)) = redirector.accept() {
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let resp = format!(
                        "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{target_addr}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let remote = HttpRemote::new(format!("http://{redir_addr}"));
        let secret_jwt = "secret-bearer-token-must-not-leak";

        for res in [
            remote
                .negotiate(secret_jwt, "repo-1", &sample_negotiate())
                .map(|_| ()),
            remote
                .push(secret_jwt, "repo-1", &sample_push())
                .map(|_| ()),
            remote.upload_blob(secret_jwt, b"bytes").map(|_| ()),
            remote.promote_prefab(secret_jwt, "node-1").map(|_| ()),
        ] {
            match res {
                Err(VcsStoreError::RedirectRejected { status }) => assert_eq!(status, 307),
                other => panic!("expected RedirectRejected(307), got {other:?}"),
            }
        }

        let _ = handle.join();
        assert_eq!(hits.load(Ordering::SeqCst), 4);
        // Redirect target must never have been contacted.
        assert!(target.accept().is_err());
        Ok(())
    }

    #[test]
    fn http_remote_enforces_read_timeout() -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let handle = thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                // Hold connection open without sending response until client times out.
                thread::sleep(Duration::from_millis(400));
                drop(stream);
            }
        });

        let remote = HttpRemote::with_timeouts(
            format!("http://{addr}"),
            Duration::from_millis(200),
            Duration::from_millis(100),
            Duration::from_millis(200),
        );
        let err = remote.promote_prefab("tok", "node-timeout");
        assert!(matches!(err, Err(VcsStoreError::Remote(_))));
        let _ = handle.join();
        Ok(())
    }
}
