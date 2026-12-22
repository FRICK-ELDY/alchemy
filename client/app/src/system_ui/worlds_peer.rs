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

/// Observable fetch lifecycle for the Worlds catalog shown on Home / MainHub (s-989).
///
/// Keeps loading, empty (`Ready` + 0 rooms), failed, and auth-expired states distinct so the UI
/// never conflates transient errors or expired credentials with an empty catalog. Detailed error
/// text lives solely in `RoomSession::worlds_status` / `WorldsMirror::status` (single source).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorldsCatalogState {
    /// Before the first catalog request starts (or after sign-out clear).
    #[default]
    Idle,
    /// A `GET /api/v1/rooms` request is currently in flight.
    Loading,
    /// The latest catalog request succeeded (0 or more visible rooms).
    Ready,
    /// The latest catalog request failed due to network or server error.
    Failed,
    /// The latest catalog request was rejected as unauthenticated (HTTP 401 or missing token).
    AuthExpired,
}

/// One visible catalog row displayed on Home / MainHub and mirrored to XR (x007c / s-991).
///
/// `display_name` and `description` are optional and pre-sanitized (or `None` when omitted by
/// older servers or blank), so UI renderers can fall back cleanly to `room_id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldsCatalogRow {
    pub room_id: String,
    pub visibility: String,
    pub role_hint: String,
    pub owner_sub: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    /// Optional `alch://` blob URI for lazy catalog thumbnail (s-992).
    pub thumbnail_uri: Option<String>,
}

impl WorldsCatalogRow {
    /// Build a row without preview metadata (older-server / legacy fallback shape).
    pub fn new(
        room_id: impl Into<String>,
        visibility: impl Into<String>,
        role_hint: impl Into<String>,
        owner_sub: impl Into<String>,
    ) -> Self {
        Self {
            room_id: room_id.into(),
            visibility: visibility.into(),
            role_hint: role_hint.into(),
            owner_sub: owner_sub.into(),
            display_name: None,
            description: None,
            thumbnail_uri: None,
        }
    }

    /// Attach optional preview fields (sanitized via `api::world::sanitize_catalog_preview_text`).
    pub fn with_preview(mut self, display_name: Option<&str>, description: Option<&str>) -> Self {
        self.display_name = crate::api::world::sanitize_catalog_preview_text(
            display_name,
            crate::api::world::CATALOG_DISPLAY_NAME_MAX_CHARS,
        );
        self.description = crate::api::world::sanitize_catalog_preview_text(
            description,
            crate::api::world::CATALOG_DESCRIPTION_MAX_CHARS,
        );
        self
    }

    /// Attach an optional `thumbnail_uri` for lazy catalog thumbnail loading (s-992).
    pub fn with_thumbnail_uri(mut self, thumbnail_uri: Option<&str>) -> Self {
        self.thumbnail_uri = thumbnail_uri
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        self
    }

    /// Convert a `RoomSummary` from `GET /api/v1/rooms`, sanitizing optional preview text.
    pub fn from_summary(summary: crate::api::world::RoomSummary) -> Self {
        let display_name = summary.sanitized_display_name();
        let description = summary.sanitized_description();
        let thumbnail_uri = summary
            .thumbnail_uri
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Self {
            room_id: summary.room_id,
            visibility: summary.visibility,
            role_hint: summary.role_hint,
            owner_sub: summary.owner_sub,
            display_name,
            description,
            thumbnail_uri,
        }
    }
}

/// Desktop → XR snapshot of Worlds catalog rows + status.
#[derive(Clone, Debug, Default)]
pub struct WorldsMirror {
    pub revision: u64,
    pub rooms: Vec<WorldsCatalogRow>,
    pub status: String,
    pub catalog_state: WorldsCatalogState,
    /// Verified last-entered `room_id` for the current confirmed member and catalog (s-990).
    pub resume_room_id: Option<String>,
}

/// Re-resolve catalog selection by `room_id` after list replace (not by stale index).
pub fn rematch_worlds_selection(
    rooms: &[WorldsCatalogRow],
    prev_room_id: Option<&str>,
) -> Option<String> {
    let id = prev_room_id?;
    rooms
        .iter()
        .find(|row| row.room_id == id)
        .map(|row| row.room_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rematch_worlds_keeps_room_id_across_reorder() {
        let prev = Some("b");
        let rooms = vec![
            WorldsCatalogRow::new("a", "public", "joinable", ""),
            WorldsCatalogRow::new("b", "public", "owner", "sub"),
        ];
        assert_eq!(rematch_worlds_selection(&rooms, prev).as_deref(), Some("b"));
        let reordered = vec![
            WorldsCatalogRow::new("b", "public", "owner", "sub"),
            WorldsCatalogRow::new("a", "public", "joinable", ""),
        ];
        assert_eq!(
            rematch_worlds_selection(&reordered, prev).as_deref(),
            Some("b")
        );
    }

    #[test]
    fn rematch_worlds_clears_missing_room() {
        let rooms = vec![WorldsCatalogRow::new("a", "public", "joinable", "")];
        assert_eq!(rematch_worlds_selection(&rooms, Some("gone")), None);
    }
}
