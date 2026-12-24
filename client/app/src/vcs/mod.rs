//! Spatial VCS client integration (`alchemy-vcs-store` ↔ `client/app`, s-1105).
//!
//! # Guarantees
//! - Local VCS stores are isolated per `(operator_id, account_sub)` using a BLAKE3 member scope
//!   hash and strict `repo_id` path-segment validation (`s-965` boundary; no path traversal, no
//!   legacy auto-migration).
//! - Drive Prefab / `subtree_v2` payloads and referenced `blake3` assets are converted into
//!   deterministic `TreeChildSpec` entries (`convert`).
//! - Promote / Commit / Push operations enforce [`crate::api::operator::AssetsOperatorGate`]
//!   (`s-1101`), require non-empty auth token and confirmed `(operator_id, account_sub)`, validate
//!   `repo_id` / branch names fail-closed, fence delayed worker completions with
//!   `(auth_work_epoch, assets_operator_gate_gen)`, and never expose JWT secrets in UI statuses or
//!   logs (`worker`).
//!
//! # Non-guarantees
//! - Clone / fetch / pull, branch merge UI, diff viewer, fork/PR, SSH transport, or automatic
//!   background push from Context Radial.

#![forbid(unsafe_code)]

mod convert;
mod store_path;
mod worker;

#[cfg(test)]
mod tests;

pub use convert::{
    build_tree_children_from_subtree, build_tree_children_from_take_out, validate_branch_name,
};
#[cfg(test)]
pub use store_path::resolve_repo_store_path_in;
#[cfg(test)]
pub use worker::{format_vcs_error, VcsOpError};
pub use worker::{
    format_vcs_failure, run_commit_local, run_promote_prefab, run_push_repo, short_vcs_id,
    CommitLocalArgs, PromotePrefabArgs, PushRepoArgs, VcsJobFence,
};
