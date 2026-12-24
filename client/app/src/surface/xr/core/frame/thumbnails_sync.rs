//! XR catalog thumbnail synchronization with session boundary clearing (s-1113).
//!
//! Guarantees:
//! - Mirrors Desktop's `sync_catalog_thumbnails` boundary isolation (`(logged_in_user, assets_url,
//!   world_url)`), triggering `clear_for_boundary_change()` on logout, operator switch, or account
//!   switch.
//! - Fetches only visible signed-in MainHub rows whose `alch://` URI matches the active `assets_url`
//!   and passes `check_assets_bearer_allowed`.
//!
//! Non-guarantees: GPU atlas upload/zero-clear (performed every frame in `wgpu_session::render`).

use std::sync::Arc;

use super::super::XrFrameCore;
use crate::scene::SharedState;

impl XrFrameCore {
    /// Synchronize bounded lazy catalog thumbnails with the active session boundary and visible rows (s-1113).
    pub(crate) fn sync_catalog_thumbnails(&mut self, shared: &Arc<SharedState>) {
        let assets_url = shared.get_assets_url();
        let world_url = shared.get_world_url();
        let logged_in = self.ui.state.connection.home_logged_in_as.as_deref();
        let scope_matches = match (logged_in, self.last_thumb_scope.as_ref()) {
            (None, None) => true,
            (Some(u), Some((lu, la, lw))) => u == lu && assets_url == *la && world_url == *lw,
            _ => false,
        };

        if !scope_matches {
            self.catalog_thumbnails.clear_for_boundary_change();
            self.last_thumb_scope =
                logged_in.map(|u| (u.to_string(), assets_url.clone(), world_url));
        }

        let _ = self.catalog_thumbnails.poll_completed();

        let allow_fetch = shared.presentation.vr_active()
            && self.ui.main_hub_catalog_visible()
            && self.ui.state.connection.home_logged_in_as.is_some()
            && self.ui.state.room.worlds_catalog_state
                == crate::system_ui::WorldsCatalogState::Ready
            && shared.check_assets_bearer_allowed(&assets_url).is_ok();

        if allow_fetch {
            let access_token = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
            let visible = if self.ui.state.main_hub_tab == crate::system_ui::MainHubTab::Organizing
                && self.ui.state.server_operator
            {
                crate::system_ui::DashState::WORLDS_ORGANIZING_VISIBLE_ROWS
            } else {
                crate::system_ui::DashState::worlds_catalog_visible_rows(
                    self.ui.state.worlds_catalog_list_h(),
                )
            };
            let max_scroll = self
                .ui
                .state
                .room
                .worlds_rooms
                .len()
                .saturating_sub(visible);
            let start = self.ui.state.room.worlds_catalog_scroll.min(max_scroll);
            let end = (start + visible).min(self.ui.state.room.worlds_rooms.len());
            self.catalog_thumbnails.sync_visible_rows(
                shared,
                &self.ui.state.room.worlds_rooms[start..end],
                &assets_url,
                access_token.as_deref(),
                true,
            );
        }

        if self
            .catalog_thumbnails
            .apply_to_dash_state(&mut self.ui.state.room)
        {
            self.ui.rebuild();
        }
    }
}
