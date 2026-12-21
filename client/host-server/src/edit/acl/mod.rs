//! Subtree partial ACL (`EDIT_SCOPE_OWNER_SUB`), shared Context Radial owner-only ACL
//! (`ContextRadialRoot` · s-888), protection-lock checks, and `SceneInspector` capability
//! gate (`sim_capability::EDIT_SCENE` / `OPERATE_INSPECTOR` · s-887) for edit ops.
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Fail-closed on ancestor cycle/overflow, missing `EDIT_SCOPE_OWNER_SUB` on a
//!   `ContextRadialRoot`, or missing `EDIT_SCENE` / `OPERATE_INSPECTOR` capabilities.
//! - Host and world owner (`Privileged`) override regular S22 subtree scopes, but are
//!   fail-closed blocked from operating on another user's `ContextRadialRoot` subtree
//!   (only `Despawn` is permitted for moderation / ghost cleanup).
//! - Protection-locked entities reject structural and field mutations for non-privileged actors.
//!
//! Non-guarantees: session signature verification or SoftLease arbitration.

mod context_radial;
mod inspector;
mod subtree_lock;

pub(super) use context_radial::{
    batch_sub_op_blocked_by_context_radial_acl_locked, op_blocked_by_context_radial_acl_locked,
};
pub(super) use inspector::edit_caps_allow_op_locked;
#[cfg(test)]
pub(super) use inspector::op_requires_inspector_capability_locked;
pub use subtree_lock::subtree_acl_allows;
#[cfg(test)]
pub(super) use subtree_lock::{op_blocked_by_protection_lock, op_blocked_by_subtree_acl};
pub(super) use subtree_lock::{
    op_blocked_by_protection_lock_locked, op_blocked_by_subtree_acl_locked,
};

#[cfg(test)]
mod tests;
