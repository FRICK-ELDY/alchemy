//! Operator- and member-isolated local VCS store path resolution (s-965 / s-1105).
//!
//! Guarantees:
//! - Resolves `<base>/v1_<blake3(operator_id \0 account_sub)>/<repo_id>` so two accounts with
//!   identical `sub` UUIDs on different operators never share local VCS objects or tracking refs.
//! - Rejects blank `operator_id` / `account_sub` and any invalid `repo_id` (path traversal,
//!   separators, query/fragment, control chars) fail-closed before touching the filesystem.
//! - Never auto-migrates legacy un-scoped directories.

use std::path::{Path, PathBuf};

use alchemy_vcs_store::{validate_repo_id, Store, VcsStoreError};

/// Compute the `(operator_id, account_sub)` isolated directory segment (s-965).
///
/// Uses BLAKE3 with a NUL separator so adversarial `operator_id` strings cannot collide
/// with another member or inject path separators.
pub(crate) fn member_dir_segment(operator_id: &str, account_sub: &str) -> Result<String, String> {
    let op = operator_id.trim();
    let sub = account_sub.trim();
    if op.is_empty() {
        return Err("confirmed operator_id is required for local VCS store".into());
    }
    if sub.is_empty() {
        return Err("account_sub is required for local VCS store".into());
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(op.as_bytes());
    hasher.update(&[0]);
    hasher.update(sub.as_bytes());
    Ok(format!("v1_{}", hasher.finalize().to_hex()))
}

/// Resolve the isolated local VCS store directory under an explicit `base_dir`.
pub fn resolve_repo_store_path_in(
    base_dir: &Path,
    operator_id: &str,
    account_sub: &str,
    repo_id: &str,
) -> Result<PathBuf, String> {
    validate_repo_id(repo_id).map_err(|_| format!("invalid repo_id: {repo_id:?}"))?;
    let member_seg = member_dir_segment(operator_id, account_sub)?;
    Ok(base_dir.join(member_seg).join(repo_id))
}

/// Open an existing local [`Store`] at `path`, or initialize one if `config.json` is absent.
pub fn open_or_init_store(path: &Path) -> Result<Store, VcsStoreError> {
    if path.join("config.json").exists() {
        Store::open(path)
    } else {
        Store::init(path)
    }
}
