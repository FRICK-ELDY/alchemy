//! Fail-closed Spatial VCS promote / local commit / remote push operations and error formatting (s-1105).
//!
//! Guarantees:
//! - Enforces [`AssetsOperatorGate`] (`s-1101`) before any network call.
//! - Requires non-empty Bearer token, confirmed `(operator_id, account_sub)`, valid `repo_id` /
//!   `node_id`, and valid branch name.
//! - Tags async jobs with [`VcsJobFence`] `(auth_work_epoch, assets_gate_gen)` so logout,
//!   account switch, or endpoint switch discards delayed completions.
//! - Maps all server and store errors (`429 push_in_flight`, `409 cas_mismatch`/`not_fast_forward`/
//!   `frozen`, `404 not_found`, `422 author_mismatch`/`missing_blob`, `403`, `413`,
//!   `RemoteTipMismatch`, `TrackingUpdateFailed`, `RedirectRejected`) to distinct user-facing
//!   messages without leaking JWTs or credentials.

use std::path::Path;

use alchemy_vcs_store::{validate_repo_id, CommitRequest, HttpRemote, Remote, VcsStoreError};
use base64::Engine as _;

use crate::api::operator::{AssetsBearerBlocked, AssetsOperatorGate};
use crate::scene::SharedState;

use super::convert::{validate_branch_name, ConvertedPrefabPayload};
use super::store_path::{open_or_init_store, resolve_repo_store_path_in};

/// Generation fence tying a background VCS job to the active auth session and Assets gate (s-1105).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VcsJobFence {
    pub auth_work_epoch: u64,
    pub assets_gate_gen: u64,
}

impl VcsJobFence {
    /// Capture the current generation fence from [`SharedState`].
    pub fn capture(shared: &SharedState) -> Self {
        Self {
            auth_work_epoch: shared.auth_work_epoch(),
            assets_gate_gen: shared.assets_operator_gate_gen(),
        }
    }

    /// True only while neither auth/session epoch nor Assets gate generation has advanced.
    pub fn is_current(&self, shared: &SharedState) -> bool {
        shared.auth_work_is_current(self.auth_work_epoch)
            && shared.assets_operator_gate_gen() == self.assets_gate_gen
    }
}

/// Structured fail-closed error for VCS workflows (never contains JWT tokens).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VcsOpError {
    GateBlocked(String),
    Unauthenticated,
    InvalidInput(String),
    Store(String),
}

impl VcsOpError {
    /// Short, distinct UI status message (guaranteed free of Bearer tokens).
    pub fn ui_message(&self) -> String {
        match self {
            Self::GateBlocked(detail) => format!("VCS blocked: {detail}"),
            Self::Unauthenticated => "VCS sign in required".into(),
            Self::InvalidInput(msg) => format!("VCS invalid input: {msg}"),
            Self::Store(msg) => msg.clone(),
        }
    }
}

/// Arguments for promoting a Drive Prefab node to a Spatial VCS repository.
pub struct PromotePrefabArgs<'a> {
    pub store_base_dir: &'a Path,
    pub assets_url: &'a str,
    pub access_token: Option<&'a str>,
    pub operator_id: &'a str,
    pub account_sub: &'a str,
    pub node_id: &'a str,
}

/// Outcome of a successful Prefab → VcsRepo promotion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromotePrefabOutcome {
    pub node_id: String,
    pub repo_id: String,
    pub default_branch: String,
    pub head_commit_hash: String,
}

/// Arguments for creating a local VCS commit in the isolated `(operator_id, account_sub)` store.
pub struct CommitLocalArgs<'a> {
    pub store_base_dir: &'a Path,
    pub assets_url: &'a str,
    pub operator_id: &'a str,
    pub account_sub: &'a str,
    pub repo_id: &'a str,
    pub branch: &'a str,
    pub message: &'a str,
    pub payload: &'a ConvertedPrefabPayload,
}

/// Outcome of a local VCS commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsCommitOutcome {
    pub repo_id: String,
    pub branch: String,
    pub commit_hash: String,
    pub tree_hash: String,
    pub generation: u64,
}

/// Arguments for pushing a local VCS branch to `assets-server`.
pub struct PushRepoArgs<'a> {
    pub store_base_dir: &'a Path,
    pub assets_url: &'a str,
    pub access_token: Option<&'a str>,
    pub operator_id: &'a str,
    pub account_sub: &'a str,
    pub repo_id: &'a str,
    pub branch: &'a str,
}

/// Outcome of a remote VCS push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsPushOutcome {
    pub repo_id: String,
    pub branch: String,
    pub commit_hash: String,
}

fn require_gate_and_token<'a>(
    gate: &AssetsOperatorGate,
    assets_url: &str,
    access_token: Option<&'a str>,
) -> Result<&'a str, VcsOpError> {
    gate.check_bearer_send(assets_url)
        .map_err(|b: AssetsBearerBlocked| VcsOpError::GateBlocked(b.to_string()))?;
    let tok = access_token.map(str::trim).filter(|t| !t.is_empty());
    tok.ok_or(VcsOpError::Unauthenticated)
}

/// Promote a Drive Prefab node to a Spatial VCS repo and seed the isolated local store.
pub fn run_promote_prefab(
    gate: &AssetsOperatorGate,
    args: &PromotePrefabArgs<'_>,
) -> Result<PromotePrefabOutcome, VcsOpError> {
    let token = require_gate_and_token(gate, args.assets_url, args.access_token)?;
    validate_repo_id(args.node_id)
        .map_err(|_| VcsOpError::InvalidInput("invalid node_id".into()))?;
    // Validate member scope before any network call.
    super::store_path::member_dir_segment(args.operator_id, args.account_sub)
        .map_err(VcsOpError::InvalidInput)?;

    let remote = HttpRemote::new(args.assets_url);
    let promoted = remote
        .promote_prefab(token, args.node_id)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;

    let store_path = resolve_repo_store_path_in(
        args.store_base_dir,
        args.operator_id,
        args.account_sub,
        &promoted.repo_id,
    )
    .map_err(VcsOpError::InvalidInput)?;

    let mut store = open_or_init_store(&store_path)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;
    store
        .set_remote(args.assets_url, &promoted.repo_id)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;

    let branch =
        validate_branch_name(&promoted.default_branch).map_err(VcsOpError::InvalidInput)?;
    store
        .set_branch(&branch)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;

    // Seed remote tracking tip and (when supplied) the verified root commit object so
    // subsequent local commits fast-forward directly onto the promoted branch.
    if let Some(b64) = promoted.head_commit_bytes_b64.as_deref() {
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
            if store.put_object(&promoted.head_commit_hash, &bytes).is_ok()
                && store.head().ok().flatten().is_none()
            {
                let _ = store.set_head(&promoted.head_commit_hash);
            }
        }
    }
    store
        .set_remote_tip(&branch, Some(&promoted.head_commit_hash))
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;

    Ok(PromotePrefabOutcome {
        node_id: args.node_id.to_string(),
        repo_id: promoted.repo_id,
        default_branch: branch,
        head_commit_hash: promoted.head_commit_hash,
    })
}

/// Create a deterministic local commit in the `(operator_id, account_sub)` isolated store.
pub fn run_commit_local(args: &CommitLocalArgs<'_>) -> Result<VcsCommitOutcome, VcsOpError> {
    let branch = validate_branch_name(args.branch).map_err(VcsOpError::InvalidInput)?;
    let msg = args.message.trim();
    if msg.is_empty() {
        return Err(VcsOpError::InvalidInput(
            "commit message is required".into(),
        ));
    }
    if args.payload.children.is_empty() {
        return Err(VcsOpError::InvalidInput(
            "no prefab children to commit".into(),
        ));
    }
    let store_path = resolve_repo_store_path_in(
        args.store_base_dir,
        args.operator_id,
        args.account_sub,
        args.repo_id,
    )
    .map_err(VcsOpError::InvalidInput)?;

    let mut store = open_or_init_store(&store_path)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, None)))?;
    store
        .set_remote(args.assets_url, args.repo_id)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, None)))?;
    store
        .set_branch(&branch)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, None)))?;

    for (blake3_hex, bytes) in &args.payload.inline_blobs {
        store
            .put_blob(blake3_hex, bytes)
            .map_err(|e| VcsOpError::Store(format_vcs_error(&e, None)))?;
    }

    let committed = store
        .commit(CommitRequest {
            children: args.payload.children.clone(),
            message: msg.to_string(),
            author_sub: args.account_sub.trim().to_string(),
            created_at_ms: None,
        })
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, None)))?;

    Ok(VcsCommitOutcome {
        repo_id: args.repo_id.to_string(),
        branch,
        commit_hash: committed.commit_hash,
        tree_hash: committed.tree_hash,
        generation: committed.generation,
    })
}

/// Push the isolated local store branch to `assets-server` via any [`Remote`] implementation.
pub fn run_push_repo<R: Remote>(
    gate: &AssetsOperatorGate,
    remote: &R,
    args: &PushRepoArgs<'_>,
) -> Result<VcsPushOutcome, VcsOpError> {
    let token = require_gate_and_token(gate, args.assets_url, args.access_token)?;
    let branch = validate_branch_name(args.branch).map_err(VcsOpError::InvalidInput)?;
    let store_path = resolve_repo_store_path_in(
        args.store_base_dir,
        args.operator_id,
        args.account_sub,
        args.repo_id,
    )
    .map_err(VcsOpError::InvalidInput)?;

    let mut store = open_or_init_store(&store_path)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;
    store
        .set_remote(args.assets_url, args.repo_id)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;
    store
        .set_branch(&branch)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;

    let pushed = store
        .push(remote, token)
        .map_err(|e| VcsOpError::Store(format_vcs_error(&e, Some(token))))?;

    Ok(VcsPushOutcome {
        repo_id: args.repo_id.to_string(),
        branch,
        commit_hash: pushed.vref.commit_hash,
    })
}

/// Classify [`VcsStoreError`] into a distinct, secret-free UI status string (s-1105).
pub fn format_vcs_error(err: &VcsStoreError, secret_token: Option<&str>) -> String {
    let raw = match err {
        VcsStoreError::HttpStatus { status: 429, body } if body.contains("push_in_flight") => {
            "VCS push busy: another push is in flight (429 push_in_flight)".to_string()
        }
        VcsStoreError::HttpStatus { status: 429, .. } => {
            "VCS rate limited (429): retry shortly".to_string()
        }
        VcsStoreError::HttpStatus { status: 409, body } if body.contains("cas_mismatch") => {
            "VCS conflict: remote branch moved (409 cas_mismatch)".to_string()
        }
        VcsStoreError::HttpStatus { status: 409, body } if body.contains("not_fast_forward") => {
            "VCS conflict: non-fast-forward push rejected (409 not_fast_forward)".to_string()
        }
        VcsStoreError::HttpStatus { status: 409, body } if body.contains("frozen") => {
            "VCS conflict: target ref is frozen (409 frozen)".to_string()
        }
        VcsStoreError::HttpStatus { status: 409, .. } => "VCS conflict (409)".to_string(),
        VcsStoreError::HttpStatus { status: 404, .. } => {
            "VCS not found: repo or node missing (404 not_found)".to_string()
        }
        VcsStoreError::HttpStatus { status: 422, body } if body.contains("author_mismatch") => {
            "VCS rejected: commit author mismatch (422 author_mismatch)".to_string()
        }
        VcsStoreError::HttpStatus { status: 422, body } if body.contains("missing_blob") => {
            "VCS rejected: referenced blob missing on server (422 missing_blob)".to_string()
        }
        VcsStoreError::HttpStatus { status: 422, body } if body.contains("not_prefab") => {
            "VCS promote rejected: target is not a prefab (422 not_prefab)".to_string()
        }
        VcsStoreError::HttpStatus { status: 422, body } => {
            format!("VCS rejected (422): {}", sanitize_short(body, secret_token))
        }
        VcsStoreError::HttpStatus { status: 403, body } if body.contains("ref_protected") => {
            "VCS forbidden: target branch is protected (403 ref_protected)".to_string()
        }
        VcsStoreError::HttpStatus { status: 403, body } if body.contains("no_grant") => {
            "VCS forbidden: missing blob grant (403 no_grant)".to_string()
        }
        VcsStoreError::HttpStatus { status: 403, .. } => {
            "VCS forbidden: owner permission required (403)".to_string()
        }
        VcsStoreError::HttpStatus { status: 413, .. } => {
            "VCS rejected: payload exceeds size limit (413)".to_string()
        }
        VcsStoreError::HttpStatus { status: 401, .. } => {
            "VCS unauthorized: sign in required (401)".to_string()
        }
        VcsStoreError::HttpStatus { status, .. } => {
            format!("VCS server error (HTTP {status})")
        }
        VcsStoreError::RedirectRejected { status } => {
            format!("VCS blocked: server redirect rejected (HTTP {status})")
        }
        VcsStoreError::RemoteTipMismatch { expected, actual } => {
            format!(
                "VCS tip mismatch: remote {} != expected {} (tracking preserved)",
                short_vcs_id(actual, 8),
                short_vcs_id(expected, 8)
            )
        }
        VcsStoreError::TrackingUpdateFailed { tip, .. } => {
            format!(
                "VCS pushed to {} but local tracking update failed",
                short_vcs_id(tip, 8)
            )
        }
        VcsStoreError::InvalidRepoId(_) => "VCS invalid repo_id".to_string(),
        VcsStoreError::InvalidBranch(_) => "VCS invalid branch name".to_string(),
        VcsStoreError::EmptyHead => "VCS nothing to push: commit locally first".to_string(),
        VcsStoreError::MissingBlob { blake3 } => {
            format!("VCS missing local blob {}", short_vcs_id(blake3, 8))
        }
        VcsStoreError::MissingObject { hash } => {
            format!("VCS missing local object {}", short_vcs_id(hash, 8))
        }
        VcsStoreError::Remote(msg) => {
            format!("VCS network error: {}", sanitize_short(msg, secret_token))
        }
        other => format!(
            "VCS error: {}",
            sanitize_short(&other.to_string(), secret_token)
        ),
    };
    scrub_secret(raw, secret_token)
}

/// UTF-8 safe prefix truncation for commit hashes / repo IDs shown in UI status lines.
pub fn short_vcs_id(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// Format an arbitrary VCS failure message with JWT secret scrubbing before length capping,
/// plus control-char stripping, so UI statuses stay consistent and secret-free (s-1105).
pub fn format_vcs_failure(prefix: &str, detail: &str, secret_token: Option<&str>) -> String {
    let raw = format!("{prefix}: {}", sanitize_short(detail, secret_token));
    scrub_secret(raw, secret_token)
}

fn sanitize_short(s: &str, secret_token: Option<&str>) -> String {
    let scrubbed = scrub_secret(s.to_string(), secret_token);
    let cleaned: String = scrubbed
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect();
    cleaned.trim().to_string()
}

fn scrub_secret(mut msg: String, secret_token: Option<&str>) -> String {
    if let Some(tok) = secret_token.map(str::trim).filter(|t| t.len() >= 6) {
        if msg.contains(tok) {
            msg = msg.replace(tok, "[redacted]");
        }
    }
    msg
}
