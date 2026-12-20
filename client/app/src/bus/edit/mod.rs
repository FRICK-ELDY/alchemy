//! EditCommit subscriber (x00b2 / x00b3 / x00f3 SoftLease hint / #355 Take out status).
//!
//! Guarantees: AEAD open as `EditCommit` → decode → **`host_pub` required** (fail-closed,
//! same as Frame/Presence) → verify `host_sig` → update live tip watermark on accept.
//! On accept tip gap (`scene_rev > last+1`) → `fetch_snapshot` and adopt snapshot `scene_rev`.
//! SoftLease holder from Commit → [`crate::sync::soft_lease_hint::SoftLeaseHintTable`] (x00f3).
//! Matching pending Take out `op_id` → [`crate::scene::SharedState::inventory_spawn_batch`] (#355).
//!
//! Non-guarantees: Undo UI; predictive local apply of Reparent/SetField; full offline VCS.

mod catchup;
mod commit_hooks;
mod mirror;
mod subscriber;
#[cfg(test)]
mod tests;

pub(crate) use catchup::fetch_edit_catchup;
pub use subscriber::spawn_edit_commit_subscriber;
