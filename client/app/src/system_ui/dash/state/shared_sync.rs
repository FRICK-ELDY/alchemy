//! Apply `SharedDashLogic` chrome and form snapshots onto a local `DashState`.

use super::model::DashState;
use super::navigation::DashTab;
use super::shared_logic::SharedDashLogic;

impl SharedDashLogic {
    /// Apply Esc/Menu chrome + Settings. Clears hover when layout identity changes.
    pub fn apply_chrome_to(&self, s: &mut DashState) -> bool {
        let layout_changed = s.open != self.open
            || s.tab != self.tab
            || s.connection.shell != self.shell
            || s.connection.step1_picker_open != self.step1_picker_open;
        let mut changed = layout_changed;
        if s.open != self.open {
            s.open = self.open;
            if !s.open {
                s.mic_mode_menu_open = false;
                s.clear_gateway_prefs_modal();
            }
            // Peer Menu/Esc toggled open during enter — Desktop must not auto-close on Live (#446).
            if s.room.home_session_actions_enabled && s.room.session_enter_active {
                s.room.session_enter_close_dash_on_live = false;
            }
        }
        // Session flags before tab gates: XR must see peer `in_session` /
        // `inventory_live` / session-shell worlds_* / session_enter_* in the same
        // chrome update as `tab=Room|Inventory` (x007f / x00b6 / x0123 / x0125).
        // Desktop never latches peer bits into `*_peer`, local `worlds_*`, or enter modal.
        if s.room.home_session_actions_enabled {
            if s.room.in_session_peer {
                s.room.in_session_peer = false;
                changed = true;
            }
            if s.room.inventory_live_peer {
                s.room.inventory_live_peer = false;
                changed = true;
            }
            // Desktop owns room_save_*, worlds_* shell, session_enter_*; peer must not overwrite.
        } else {
            if s.room.in_session_peer != self.in_session {
                s.room.in_session_peer = self.in_session;
                changed = true;
            }
            if s.room.inventory_live_peer != self.inventory_live {
                s.room.inventory_live_peer = self.inventory_live;
                changed = true;
            }
            if s.room_save_enabled != self.room_save_enabled {
                s.room_save_enabled = self.room_save_enabled;
                changed = true;
            }
            if s.room_save_status != self.room_save_status {
                s.room_save_status = self.room_save_status.clone();
                changed = true;
            }
            if s.room.worlds_waiting_host != self.worlds_waiting_host {
                s.room.worlds_waiting_host = self.worlds_waiting_host;
                changed = true;
            }
            if s.room.worlds_can_host_rescue != self.worlds_can_host_rescue {
                s.room.worlds_can_host_rescue = self.worlds_can_host_rescue;
                changed = true;
            }
            if s.room.worlds_can_takeover != self.worlds_can_takeover {
                s.room.worlds_can_takeover = self.worlds_can_takeover;
                changed = true;
            }
            if s.room.worlds_nominated_host != self.worlds_nominated_host {
                s.room.worlds_nominated_host = self.worlds_nominated_host;
                changed = true;
            }
            if s.room.worlds_key_stale != self.worlds_key_stale {
                s.room.worlds_key_stale = self.worlds_key_stale;
                changed = true;
            }
            if s.room.worlds_host_disconnect != self.worlds_host_disconnect {
                s.room.worlds_host_disconnect = self.worlds_host_disconnect;
                changed = true;
            }
            if s.room.worlds_in_room != self.worlds_in_room {
                s.room.worlds_in_room = self.worlds_in_room;
                changed = true;
            }
            if s.room.session_enter_active != self.session_enter_active {
                s.room.session_enter_active = self.session_enter_active;
                changed = true;
            }
            if (s.room.session_enter_progress - self.session_enter_progress).abs() >= f32::EPSILON {
                s.room.session_enter_progress = self.session_enter_progress;
                changed = true;
            }
            if s.room.session_enter_title != self.session_enter_title {
                s.room.session_enter_title = self.session_enter_title.clone();
                changed = true;
            }
            if s.room.session_enter_logs != self.session_enter_logs {
                s.room.session_enter_logs = self.session_enter_logs.clone();
                changed = true;
            }
        }
        // Live Inventory (x007f): peer Inventory tab is allowed when not blocked.
        // Room (x00b6): peer Room tab only when in-session.
        let peer_inventory = self.tab == DashTab::Inventory;
        let peer_room = self.tab == DashTab::Room;
        if s.tab != self.tab {
            if s.inventory_blocked() && peer_inventory {
                // keep local tab (Home/Settings/Exit) while Waiting / KeyStale / etc.
            } else if !s.room_tab_allowed() && peer_room {
                // keep local tab while not in a room.
            } else {
                s.tab = self.tab;
            }
        }
        if s.connection.shell != self.shell {
            s.connection.shell = self.shell;
            // Shell transitions invalidate pre-auth display prefs modal & focus snapshots (#1017).
            s.clear_gateway_prefs_modal();
            if self.shell == super::navigation::OnboardingShell::Step1Operator {
                s.clear_auth_secrets();
                s.auth_control_focus = None;
                s.auth_scroll = 0.0;
            }
        }
        if s.connection.step1_picker_open != self.step1_picker_open {
            s.connection.step1_picker_open = self.step1_picker_open;
        }
        if s.max_speed != self.max_speed {
            s.max_speed = self.max_speed;
            changed = true;
        }
        if s.max_speed_label != self.max_speed_label {
            s.max_speed_label = self.max_speed_label.clone();
            changed = true;
        }
        if s.turn != self.turn {
            s.turn = self.turn;
            changed = true;
        }
        if s.turn_mode_label != self.turn_mode_label {
            s.turn_mode_label = self.turn_mode_label.clone();
            changed = true;
        }
        if s.snap_degrees_label != self.snap_degrees_label {
            s.snap_degrees_label = self.snap_degrees_label.clone();
            changed = true;
        }
        if s.smooth_turn_label != self.smooth_turn_label {
            s.smooth_turn_label = self.smooth_turn_label.clone();
            changed = true;
        }
        if s.laser != self.laser {
            s.laser = self.laser;
            changed = true;
        }
        if s.server_operator != self.server_operator {
            s.server_operator = self.server_operator;
            changed = true;
        }
        if s.show_desktop_hud_help != self.show_desktop_hud_help {
            s.show_desktop_hud_help = self.show_desktop_hud_help;
            changed = true;
        }
        if s.reduced_motion != self.reduced_motion {
            s.reduced_motion = self.reduced_motion;
            changed = true;
        }
        if s.lightweight_display != self.lightweight_display {
            s.lightweight_display = self.lightweight_display;
            changed = true;
        }
        if s.show_fps_hud != self.show_fps_hud {
            s.show_fps_hud = self.show_fps_hud;
            changed = true;
        }
        if s.locale != self.locale {
            s.locale = self.locale;
            changed = true;
        }
        if layout_changed || !s.open {
            s.hover = None;
            s.pressed = None;
            s.clear_settings_scrollbar_drag();
            s.clear_organizing_scrollbar_drag();
            s.clear_step1_scrollbar_drag();
            s.clear_auth_scrollbar_drag();
        }
        changed
    }

    /// Apply Home / onboarding form fields (not password).
    pub fn apply_form_to(&self, s: &mut DashState) -> bool {
        let mut changed = false;
        let mut auth_height_changed = false;
        if s.connection.home_mode != self.home_mode {
            s.connection.home_mode = self.home_mode;
            // Same rule as the local Login/Register buttons: confirm never survives a switch (#503).
            s.connection.home_password_confirm.clear();
            s.auth_control_focus = None;
            changed = true;
            auth_height_changed = true;
        }
        if s.connection.home_focus != self.home_focus {
            s.connection.home_focus = self.home_focus;
            if self.home_focus.is_some() {
                s.auth_control_focus = None;
            }
            // Selection is local-only; drop it when peer focus moves (#362).
            s.connection.field_select_all = false;
            changed = true;
        }
        if s.connection.home_identifier != self.home_identifier {
            s.connection.home_identifier = self.home_identifier.clone();
            changed = true;
        }
        if s.connection.home_username != self.home_username {
            s.connection.home_username = self.home_username.clone();
            changed = true;
        }
        if s.connection.home_email != self.home_email {
            s.connection.home_email = self.home_email.clone();
            changed = true;
        }
        if s.connection.home_birthday != self.home_birthday {
            s.connection.home_birthday = self.home_birthday.clone();
            changed = true;
        }
        if s.connection.home_remember_me != self.home_remember_me {
            s.connection.home_remember_me = self.home_remember_me;
            changed = true;
        }
        if s.connection.home_tos_agreed != self.home_tos_agreed {
            s.connection.home_tos_agreed = self.home_tos_agreed;
            changed = true;
        }
        if s.connection.home_status != self.home_status {
            s.connection.home_status = self.home_status.clone();
            changed = true;
        }
        if s.connection.home_logged_in_as != self.home_logged_in_as {
            let signed_out =
                s.connection.home_logged_in_as.is_some() && self.home_logged_in_as.is_none();
            s.connection.home_logged_in_as = self.home_logged_in_as.clone();
            if signed_out {
                s.clear_auth_secrets();
                s.auth_control_focus = None;
                s.tos_control_focus = None;
            }
            changed = true;
        }
        let mut step1_height_changed = false;
        if s.connection.home_affiliation != self.home_affiliation {
            s.connection.home_affiliation = self.home_affiliation.clone();
            changed = true;
            step1_height_changed = true;
            auth_height_changed = true;
        }
        if s.connection.connection_status != self.connection_status {
            s.connection.connection_status = self.connection_status.clone();
            changed = true;
            step1_height_changed = true;
        }
        if s.room.home_create_open != self.home_create_open {
            s.room.home_create_open = self.home_create_open;
            changed = true;
        }
        if s.room.home_session_name != self.home_session_name {
            s.room.home_session_name = self.home_session_name.clone();
            changed = true;
        }
        if s.room.home_access_level != self.home_access_level {
            s.room.home_access_level = self.home_access_level;
            changed = true;
        }
        // Desktop never adopts a peer's tier (XR has no token); XR latches Desktop's tier.
        if !s.room.home_session_actions_enabled && s.room.viewer_age_tier != self.viewer_age_tier {
            s.room.viewer_age_tier = self.viewer_age_tier;
            changed = true;
        }
        // Re-clamp against *this* side's tier (Desktop: token-derived), so a peer that sends
        // `rating=nsfw` cannot raise a minor Desktop's selection.
        let want_rating = self.home_content_rating.clamp_for(s.room.viewer_age_tier);
        if s.room.home_content_rating != want_rating {
            s.room.home_content_rating = want_rating;
            changed = true;
        }
        if s.room.home_room_id != self.home_room_id {
            s.room.home_room_id = self.home_room_id.clone();
            changed = true;
        }
        // A peer surface changed the connection fields: a pending cleartext confirmation
        // was for the old values, and secrets must never carry across servers (s-978).
        if s.connection.operator != self.operator
            || s.connection.custom_host != self.custom_host
            || s.connection.custom_endpoints_manual != self.custom_endpoints_manual
            || s.connection.custom_auth_url != self.custom_auth_url
            || s.connection.custom_world_url != self.custom_world_url
            || s.connection.custom_assets_url != self.custom_assets_url
            || s.connection.custom_zenoh_connect != self.custom_zenoh_connect
        {
            s.connection.cleartext_remote_pending = None;
            s.clear_auth_secrets();
            s.auth_control_focus = None;
        }
        if s.connection.operator != self.operator {
            s.connection.operator = self.operator;
            changed = true;
        }
        if s.connection.custom_host != self.custom_host {
            s.connection.custom_host = self.custom_host.clone();
            changed = true;
        }
        if s.connection.custom_host_focus != self.custom_host_focus {
            s.connection.custom_host_focus = self.custom_host_focus;
            s.connection.field_select_all = false;
            changed = true;
        }
        if s.connection.custom_direct_open != self.custom_direct_open {
            s.connection.custom_direct_open = self.custom_direct_open;
            changed = true;
            step1_height_changed = true;
        }
        if s.connection.custom_advanced_open != self.custom_advanced_open {
            s.connection.custom_advanced_open = self.custom_advanced_open;
            changed = true;
            step1_height_changed = true;
        }
        if s.connection.custom_endpoints_manual != self.custom_endpoints_manual {
            s.connection.custom_endpoints_manual = self.custom_endpoints_manual;
            changed = true;
        }
        if s.connection.custom_auth_url != self.custom_auth_url {
            s.connection.custom_auth_url = self.custom_auth_url.clone();
            changed = true;
        }
        if s.connection.custom_world_url != self.custom_world_url {
            s.connection.custom_world_url = self.custom_world_url.clone();
            changed = true;
        }
        if s.connection.custom_assets_url != self.custom_assets_url {
            s.connection.custom_assets_url = self.custom_assets_url.clone();
            changed = true;
        }
        if s.connection.custom_zenoh_connect != self.custom_zenoh_connect {
            s.connection.custom_zenoh_connect = self.custom_zenoh_connect.clone();
            changed = true;
        }
        if s.connection.custom_endpoint_focus != self.custom_endpoint_focus {
            s.connection.custom_endpoint_focus = self.custom_endpoint_focus;
            s.connection.field_select_all = false;
            changed = true;
        }
        if step1_height_changed {
            s.clamp_step1_scroll();
        }
        if auth_height_changed {
            s.clamp_auth_scroll();
        }
        changed
    }

    /// Full apply (chrome + form). Per-surface fields untouched.
    pub fn apply_to(&self, s: &mut DashState) {
        self.apply_chrome_to(s);
        self.apply_form_to(s);
    }
}
