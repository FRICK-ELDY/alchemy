//! XR → Desktop Worlds peer channel (x0124).
//!
//! Guarantees: catalog selection / kick target / mine filter travel with the
//! request so Desktop need not share per-surface `worlds_selected` /
//! `room_kick_sub` / `main_hub_tab`; Desktop publishes catalog rows + status via
//! [`WorldsMirror`] for XR display.
//! Non-guarantees: HTTP / Zenoh / HostSupervisor (Desktop surface owns those);
//! Quest standalone Worlds HTTP.

/// XR-authored Worlds / Join / Kick op with payloads Desktop needs (Desktop executes).
#[derive(Clone, Debug)]
pub enum WorldsPeerRequest {
    /// Reload Worlds catalog on Desktop; result lands in [`WorldsMirror`].
    Refresh {
        /// `true` = Organizing (`?mine=1`); `false` = Participation public list.
        mine_only: bool,
    },
    /// Advanced / Settings Join using SharedDash `home_room_id` (Desktop force-pulls form).
    JoinRoom,
    JoinGuest {
        room_id: String,
    },
    HostRoom {
        room_id: String,
    },
    /// Waiting Takeover; eligibility stays Desktop-local (`worlds_can_takeover`).
    Takeover,
    Kick {
        target_sub: String,
    },
}

/// Desktop → XR snapshot of Worlds catalog rows + status.
#[derive(Clone, Debug, Default)]
pub struct WorldsMirror {
    pub revision: u64,
    /// `(room_id, visibility, role_hint, owner_sub)`.
    pub rooms: Vec<(String, String, String, String)>,
    pub status: String,
}

/// Re-resolve catalog selection by `room_id` after list replace (not by stale index).
pub fn rematch_worlds_selection(
    rooms: &[(String, String, String, String)],
    prev_room_id: Option<&str>,
) -> Option<String> {
    let id = prev_room_id?;
    rooms
        .iter()
        .find(|(rid, ..)| rid == id)
        .map(|(rid, ..)| rid.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rematch_worlds_keeps_room_id_across_reorder() {
        let prev = Some("b");
        let rooms = vec![
            (
                "a".into(),
                "public".into(),
                "joinable".into(),
                String::new(),
            ),
            ("b".into(), "public".into(), "owner".into(), "sub".into()),
        ];
        assert_eq!(rematch_worlds_selection(&rooms, prev).as_deref(), Some("b"));
        let reordered = vec![
            ("b".into(), "public".into(), "owner".into(), "sub".into()),
            (
                "a".into(),
                "public".into(),
                "joinable".into(),
                String::new(),
            ),
        ];
        assert_eq!(
            rematch_worlds_selection(&reordered, prev).as_deref(),
            Some("b")
        );
    }

    #[test]
    fn rematch_worlds_clears_missing_room() {
        let rooms = vec![(
            "a".into(),
            "public".into(),
            "joinable".into(),
            String::new(),
        )];
        assert_eq!(rematch_worlds_selection(&rooms, Some("gone")), None);
    }
}
