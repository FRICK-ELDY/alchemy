//! Desktop auth / session / Worlds / host orchestration (x002e / x0080 / x00a1).
//!
//! Guarantees: Sign in / Register / Logout, Start / Join, Worlds Join · Host · Rescue ·
//! Takeover · Leave · Rejoin, the deferred room-bus bind (one painted "Binding…" frame
//! before the session worker runs `bind_room_after_join`), the Waiting host-session poll
//! and the per-frame Live / stall shell. Auth HTTP runs on `super::job`; room bind /
//! rejoin / kick / leave teardown / mTLS reopen run on the dedicated `room-session`
//! worker; the UI thread only applies generation-fenced outcomes (s-1217 / #1273). Failed reopen
//! retries with exponential backoff. Leave precedes `set_room_id`; Logout / Leave bump
//! the auth epoch before touching Zenoh. Kick is rejected during Leave / Bind / Rejoin.
//! Non-guarantee: host claim / lease / ACL authority stays on world / auth servers; this
//! module only mirrors their results into `SystemUi`.

mod affiliation_fetch;
mod auth_actions;
mod auth_poll;
mod boot_restore;
#[cfg(test)]
mod connection_status_tests;
mod enter_join;
mod leave_rejoin;
mod logout;
mod resume;
mod room_bind;
mod session_exit;
mod session_gen;
mod session_poll;
mod session_tick;
mod session_worker;
#[cfg(test)]
mod tests;
mod worlds_catalog;
mod worlds_host;

pub(super) use affiliation_fetch::{start_affiliation_fetch, AffiliationJob};
pub(super) use auth_actions::{
    auth_login, auth_register, clear_operator_runtime_caches, sync_viewer_age_tier,
};
pub(super) use auth_poll::poll_auth_job;
pub(super) use boot_restore::{cancel_boot_restore_for_manual_action, CHECKING_SIGN_IN_STATUS};
pub(super) use enter_join::{join_room, start_session, worlds_join_guest};
pub(super) use leave_rejoin::{
    apply_operator_endpoints, retry_connection_probe, room_kick, worlds_leave, worlds_rejoin,
};
pub(super) use logout::{
    auth_logout, queue_logout_leave, reproject_persisted_mismatch, reset_operator_mismatch,
};
pub(super) use room_bind::{complete_pending_room_bind, PendingRoomBind, RoomBindDefer};
pub(super) use session_exit::{exit_teardown_complete, teardown_session_for_exit};
pub(super) use session_poll::{poll_mtls_reopen, poll_session_worker, start_room_bind_on_worker};
pub(super) use session_tick::{tick_worlds_session_ui, WaitingSessionSnapshot};
pub(super) use session_worker::SessionAsync;
pub(super) use worlds_catalog::{apply_worlds_peer_request, start_worlds_catalog_refresh};
pub(super) use worlds_host::{
    exit_stop_supervised_host, worlds_host_rescue, worlds_host_room, worlds_takeover,
};
