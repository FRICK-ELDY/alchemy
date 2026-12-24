//! Cross-thread `SharedState` container and display-frame / manifest / room-session methods.
//!
//! Guarantees: `begin_display_frame` freezes α / PrevCurr / pose cache once per frame so draw,
//! Grab, FPS eye, and XR floor anchor read one coherent snapshot.
//! Non-guarantees: direct wgpu command encoding (see `gpu`) or network transport retries.

mod display_frame;
mod endpoints_presence;
mod federation;
mod grab_prediction;
mod intent_session;
mod reconcile;
mod remount;
mod room_aead;
mod room_lifecycle;
mod scene_defs;
mod state;
mod texture_fetch;

#[cfg(test)]
pub(super) use display_frame::{
    collect_grabbable_display_poses, grab_highlight_matches_drawn_in_store,
};
#[cfg(test)]
pub(super) use reconcile::{
    apply_pending_local_reconcile_action, default_eye_pose, drain_grab_release_commits_except_in,
    entity_holder_for_user_root, eye_cache_hit, queue_grab_release_commit_into,
    reconcile_held_step, resolve_local_acked_intent_seq, resolve_user_root_display_pose,
    PendingLocalReconcileAction,
};
#[allow(unused_imports)] // used by non-test session_flow background probes
pub use state::{PreConnectProbeOutcome, SharedState};
pub use texture_fetch::{PendingTextureState, TextureFetchJob};
