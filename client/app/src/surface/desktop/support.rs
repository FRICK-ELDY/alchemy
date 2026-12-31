//! Shared leaf helpers for desktop flows (x00d0).
//!
//! Guarantees: no imports from `session_flow` / `inventory_flow` / `hotswitch_flow` /
//! `job` — this module is the dependency sink that breaks flow↔job triangles.
//! Non-guarantee: business orchestration stays in the flow modules.

use crate::scene::SharedState;
use crate::system_ui::SystemUi;

/// Even when Idle: sets cancel_spawn so an in-flight ensure_running aborts.
/// The ≤10s child wait runs off the caller thread (s-1217); ensure waits for it.
pub(super) fn stop_supervised_host(shared: &SharedState) {
    shared.host_supervisor.shutdown_graceful_async();
}

/// Publish Drive list + status to the XR inventory mirror (no put-back correlation).
pub(super) fn publish_inventory_mirror_from_ui(ui: &SystemUi, shared: &SharedState) {
    shared.publish_inventory_mirror_with_vcs(
        ui.state.inventory_nodes.clone(),
        ui.state.inventory_status.clone(),
        ui.state.inventory_vcs.repos.clone(),
        ui.state.inventory_vcs.status.clone(),
        None,
        None,
    );
}

/// Publish Worlds catalog + status + lifecycle state + verified resume room to the XR worlds mirror (x0124 / s-989 / s-990).
pub(super) fn publish_worlds_mirror_from_ui(ui: &SystemUi, shared: &SharedState) {
    shared.publish_worlds_mirror(
        ui.state.room.worlds_rooms.clone(),
        ui.state.room.worlds_status.clone(),
        ui.state.room.worlds_catalog_state,
        ui.state.room.home_resume_room.clone(),
    );
}

/// Catalog `owner_sub` for the given room id (empty → `None`).
pub(super) fn catalog_owner_sub_for_room(ui: &SystemUi, room_id: &str) -> Option<String> {
    ui.state
        .room
        .worlds_rooms
        .iter()
        .find(|row| row.room_id == room_id)
        .map(|row| row.owner_sub.clone())
        .filter(|s| !s.is_empty())
}

/// Maximum grace after the first Frame to wait for Presence `local_user_root`
/// before auto-closing the enter overlay (s-828). Prevents Box-only movement on
/// frame 1 when Frame beats Presence by an RTT, while ensuring spectators / full
/// rooms never stall on the enter modal.
pub(super) const SESSION_ENTER_PRESENCE_GRACE: std::time::Duration =
    std::time::Duration::from_secs(2);

pub(super) fn should_finish_session_enter(
    first_frame_at: Option<std::time::Instant>,
    local_user_root: u32,
    now: std::time::Instant,
) -> bool {
    let Some(first_frame_at) = first_frame_at else {
        return false;
    };
    local_user_root != crate::scene::LOCAL_USER_ROOT_UNSET
        || now.duration_since(first_frame_at) >= SESSION_ENTER_PRESENCE_GRACE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_enter_waits_for_local_user_root_or_presence_grace() {
        let t0 = std::time::Instant::now();
        // Before any Frame arrives, never close even if user_root were somehow set.
        assert!(!should_finish_session_enter(
            None,
            alchemy_protocol::USER_ROOT_ENTITY_FIRST,
            t0
        ));
        // Frame arrived, Presence not yet assigned: keep enter overlay up within grace.
        assert!(!should_finish_session_enter(
            Some(t0),
            crate::scene::LOCAL_USER_ROOT_UNSET,
            t0 + std::time::Duration::from_millis(50)
        ));
        // Presence assigned `local_user_root`: finish immediately so WASD moves camera + body.
        assert!(should_finish_session_enter(
            Some(t0),
            alchemy_protocol::USER_ROOT_ENTITY_FIRST,
            t0 + std::time::Duration::from_millis(50)
        ));
        // Spectator / full-room fallback: finish once Presence grace elapses.
        assert!(should_finish_session_enter(
            Some(t0),
            crate::scene::LOCAL_USER_ROOT_UNSET,
            t0 + SESSION_ENTER_PRESENCE_GRACE
        ));
    }
}
