//! Shared Desktop↔XR Dash logical snapshot (`SharedDashLogic`) and revisioned store.

use super::connection_status::ConnectionStatusState;
use super::model::DashState;
use super::navigation::{CustomEndpointField, DashTab, HomeField, HomeMode, OnboardingShell};
use crate::prefs::access_level::AccessLevel;
use crate::prefs::content_rating::{AgeTier, ContentRating};
use crate::prefs::operator::{GatewayLocale, OperatorKind};
use crate::spatial_lens::InteractionLaserConfig;
use crate::turn::TurnSettings;

/// Logical dash fields shared Desktop ↔ XR (x0053).
///
/// Conflict policy:
/// - **Chrome** (`open` / `tab` / `shell` / Settings / `in_session`): own
///   `chrome_revision`. Pull while not chrome-dirty (form-dirty OK). Push is CAS
///   on `chrome_revision` and writes chrome fields only.
/// - **`in_session`**: Desktop authors from `worlds_*` only; XR echoes into
///   `in_session_peer`. Desktop never latches peer `in_session` into
///   `in_session_peer`. CAS miss with `store.in_session != local` restores
///   Desktop shell/tab/open landing and retries push (Leave false / Join true).
/// - **Form** (Home / onboarding strings): own `revision`. Pull blocked while
///   form-dirty; push writes form fields only (never clobbers peer chrome).
///
/// Not shared (per-surface): `time_label` / `fps_label` / `canvas_*` / `hover` /
/// `pressed` / `home_session_actions_enabled` / `hotswitch_available` /
/// derived `hotswitch_label` / `home_password` / `home_password_confirm` /
/// `in_session_peer` / `inventory_live_peer` / poll timers /
/// enter wait Instant fields (not the modal chrome itself).
/// Catalog `worlds_rooms` / status travel Desktop→XR via [`crate::system_ui::WorldsMirror`]
/// (x0124), not SharedDashLogic.
/// Session-shell flags below (`worlds_waiting_host` …) **are** chrome-synced
/// (Desktop authors; XR latches into local `worlds_*` - x0123).
/// Enter modal (`session_enter_*`) is also chrome-synced (x0125).
/// Hotswitch auto/suppressed SoT is [`crate::surface::PresentationGate`], not here.
/// Room Save soft-enable + status are chrome-synced (Desktop authors - x00b7).
#[derive(Clone, Debug)]
pub struct SharedDashLogic {
    pub open: bool,
    pub tab: DashTab,
    pub shell: OnboardingShell,
    pub step1_picker_open: bool,
    pub max_speed: f32,
    pub max_speed_label: String,
    pub turn: TurnSettings,
    pub turn_mode_label: String,
    pub snap_degrees_label: String,
    pub smooth_turn_label: String,
    pub laser: InteractionLaserConfig,
    pub home_mode: HomeMode,
    pub home_focus: Option<HomeField>,
    pub home_identifier: String,
    pub home_username: String,
    pub home_email: String,
    pub home_birthday: String,
    pub home_remember_me: bool,
    pub home_tos_agreed: bool,
    pub home_status: String,
    pub home_logged_in_as: Option<String>,
    pub home_affiliation: crate::api::auth::AffiliationState,
    pub connection_status: ConnectionStatusState,
    pub home_create_open: bool,
    pub home_session_name: String,
    pub home_access_level: AccessLevel,
    pub home_content_rating: ContentRating,
    pub viewer_age_tier: AgeTier,
    pub home_room_id: String,
    pub operator: OperatorKind,
    pub custom_host: String,
    pub custom_host_focus: bool,
    pub custom_direct_open: bool,
    pub custom_advanced_open: bool,
    pub custom_endpoints_manual: bool,
    pub custom_auth_url: String,
    pub custom_world_url: String,
    pub custom_assets_url: String,
    pub custom_zenoh_connect: String,
    pub custom_endpoint_focus: Option<CustomEndpointField>,
    pub server_operator: bool,
    pub show_desktop_hud_help: bool,
    pub reduced_motion: bool,
    pub lightweight_display: bool,
    pub show_fps_hud: bool,
    pub locale: GatewayLocale,
    /// Desktop session shell active - XR uses this to block Inventory without local worlds_*.
    pub in_session: bool,
    /// Desktop Live (Inventory allowed - x007f). XR echoes into `inventory_live_peer`.
    pub inventory_live: bool,
    /// Desktop soft Save enable (host Token or owner Dual). XR echoes into `room_save_enabled` (x00b7 / #427).
    pub room_save_enabled: bool,
    /// Desktop Save status line. XR echoes into `room_save_status` (x00b7).
    pub room_save_status: String,
    /// Desktop Waiting-for-host (x0123). XR latches into local `worlds_waiting_host`.
    pub worlds_waiting_host: bool,
    /// Desktop Host Rescue eligibility (x0123). XR latches into local `worlds_can_host_rescue`.
    pub worlds_can_host_rescue: bool,
    /// Desktop Takeover eligibility (x0123 UI sync; XR execute → WorldsPeerRequest · x0124).
    pub worlds_can_takeover: bool,
    /// Desktop nominated-host flag (x0123). XR latches into local `worlds_nominated_host`.
    pub worlds_nominated_host: bool,
    /// Desktop KeyStale shell (x0123). XR latches into local `worlds_key_stale`.
    pub worlds_key_stale: bool,
    /// Desktop host-disconnect Waiting copy (x0123).
    pub worlds_host_disconnect: bool,
    /// Desktop joined-room shell (x0123). XR latches into local `worlds_in_room`.
    pub worlds_in_room: bool,
    /// Desktop enter modal active (Start/Join/Host until first frame · x0125).
    pub session_enter_active: bool,
    /// Desktop enter progress 0..=1 (x0125).
    pub session_enter_progress: f32,
    /// Desktop enter title (x0125).
    pub session_enter_title: String,
    /// Desktop enter log lines (capped · x0125).
    pub session_enter_logs: Vec<String>,
}

impl Default for SharedDashLogic {
    fn default() -> Self {
        Self::from_state(&DashState::default())
    }
}

/// Fold typographic ellipsis / dashes to ASCII so enter chrome stays on Tier1 MSDF
/// until i18n lands (issue #330): modal title/logs, title→status mirrors, and distinct
/// enter-time `home_status` / `worlds_status` via [`DashState::set_enter_time_status`]
/// (bus-bind / Manifest / Live). Leaves CJK and other non-ASCII alone.
pub(crate) fn fold_chrome_ascii_punct(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '…' => out.push_str("..."),
            '—' | '–' => out.push('-'),
            _ => out.push(ch),
        }
    }
    out
}

/// Desktop authors `in_session` from `worlds_*` only. XR echoes `in_session_peer`
/// so a CAS-miss adopt cannot re-latch Desktop after Leave.
pub(super) fn dash_in_session_for_store(s: &DashState) -> bool {
    if s.room.home_session_actions_enabled {
        s.session_shell_active()
    } else {
        s.room.in_session_peer
    }
}

/// Live-only Inventory gate (x007f): in-room, not waiting / KeyStale / entering.
pub(super) fn dash_inventory_live_for_store(s: &DashState) -> bool {
    if s.room.home_session_actions_enabled {
        s.inventory_live_allowed()
    } else {
        s.room.inventory_live_peer
    }
}

/// Desktop authors session-shell worlds_* into SharedDash; XR ignores them for chrome_eq
/// so a chrome push cannot force a revision bump / clobber (x0123).
pub(super) fn session_shell_worlds_eq(logic: &SharedDashLogic, s: &DashState) -> bool {
    if !s.room.home_session_actions_enabled {
        return true;
    }
    logic.worlds_waiting_host == s.room.worlds_waiting_host
        && logic.worlds_can_host_rescue == s.room.worlds_can_host_rescue
        && logic.worlds_can_takeover == s.room.worlds_can_takeover
        && logic.worlds_nominated_host == s.room.worlds_nominated_host
        && logic.worlds_key_stale == s.room.worlds_key_stale
        && logic.worlds_host_disconnect == s.room.worlds_host_disconnect
        && logic.worlds_in_room == s.room.worlds_in_room
}

/// Desktop authors enter modal into SharedDash; XR ignores for chrome_eq (x0125).
pub(super) fn session_enter_eq(logic: &SharedDashLogic, s: &DashState) -> bool {
    if !s.room.home_session_actions_enabled {
        return true;
    }
    logic.session_enter_active == s.room.session_enter_active
        && (logic.session_enter_progress - s.room.session_enter_progress).abs() < f32::EPSILON
        && logic.session_enter_title == s.room.session_enter_title
        && logic.session_enter_logs == s.room.session_enter_logs
}

impl SharedDashLogic {
    pub fn from_state(s: &DashState) -> Self {
        Self {
            open: s.open,
            tab: s.tab,
            shell: s.connection.shell,
            step1_picker_open: s.connection.step1_picker_open,
            max_speed: s.max_speed,
            max_speed_label: s.max_speed_label.clone(),
            turn: s.turn,
            turn_mode_label: s.turn_mode_label.clone(),
            snap_degrees_label: s.snap_degrees_label.clone(),
            smooth_turn_label: s.smooth_turn_label.clone(),
            laser: s.laser,
            home_mode: s.connection.home_mode,
            home_focus: s.connection.home_focus,
            home_identifier: s.connection.home_identifier.clone(),
            home_username: s.connection.home_username.clone(),
            home_email: s.connection.home_email.clone(),
            home_birthday: s.connection.home_birthday.clone(),
            home_remember_me: s.connection.home_remember_me,
            home_tos_agreed: s.connection.home_tos_agreed,
            home_status: s.connection.home_status.clone(),
            home_logged_in_as: s.connection.home_logged_in_as.clone(),
            home_affiliation: s.connection.home_affiliation.clone(),
            connection_status: s.connection.connection_status.clone(),
            home_create_open: s.room.home_create_open,
            home_session_name: s.room.home_session_name.clone(),
            home_access_level: s.room.home_access_level,
            home_content_rating: s.room.home_content_rating,
            viewer_age_tier: s.room.viewer_age_tier,
            home_room_id: s.room.home_room_id.clone(),
            operator: s.connection.operator,
            custom_host: s.connection.custom_host.clone(),
            custom_host_focus: s.connection.custom_host_focus,
            custom_direct_open: s.connection.custom_direct_open,
            custom_advanced_open: s.connection.custom_advanced_open,
            custom_endpoints_manual: s.connection.custom_endpoints_manual,
            custom_auth_url: s.connection.custom_auth_url.clone(),
            custom_world_url: s.connection.custom_world_url.clone(),
            custom_assets_url: s.connection.custom_assets_url.clone(),
            custom_zenoh_connect: s.connection.custom_zenoh_connect.clone(),
            custom_endpoint_focus: s.connection.custom_endpoint_focus,
            server_operator: s.server_operator,
            show_desktop_hud_help: s.show_desktop_hud_help,
            reduced_motion: s.reduced_motion,
            lightweight_display: s.lightweight_display,
            show_fps_hud: s.show_fps_hud,
            locale: s.locale,
            in_session: dash_in_session_for_store(s),
            inventory_live: dash_inventory_live_for_store(s),
            room_save_enabled: s.room_save_enabled,
            room_save_status: s.room_save_status.clone(),
            // Desktop SoT only; XR from_state must not seed false over a live store.
            worlds_waiting_host: if s.room.home_session_actions_enabled {
                s.room.worlds_waiting_host
            } else {
                false
            },
            worlds_can_host_rescue: if s.room.home_session_actions_enabled {
                s.room.worlds_can_host_rescue
            } else {
                false
            },
            worlds_can_takeover: if s.room.home_session_actions_enabled {
                s.room.worlds_can_takeover
            } else {
                false
            },
            worlds_nominated_host: if s.room.home_session_actions_enabled {
                s.room.worlds_nominated_host
            } else {
                false
            },
            worlds_key_stale: if s.room.home_session_actions_enabled {
                s.room.worlds_key_stale
            } else {
                false
            },
            worlds_host_disconnect: if s.room.home_session_actions_enabled {
                s.room.worlds_host_disconnect
            } else {
                false
            },
            worlds_in_room: if s.room.home_session_actions_enabled {
                s.room.worlds_in_room
            } else {
                false
            },
            session_enter_active: if s.room.home_session_actions_enabled {
                s.room.session_enter_active
            } else {
                false
            },
            session_enter_progress: if s.room.home_session_actions_enabled {
                s.room.session_enter_progress
            } else {
                0.0
            },
            session_enter_title: if s.room.home_session_actions_enabled {
                s.room.session_enter_title.clone()
            } else {
                String::new()
            },
            session_enter_logs: if s.room.home_session_actions_enabled {
                s.room.session_enter_logs.clone()
            } else {
                Vec::new()
            },
        }
    }

    pub fn chrome_eq(&self, s: &DashState) -> bool {
        self.open == s.open
            && self.tab == s.tab
            && self.shell == s.connection.shell
            && self.step1_picker_open == s.connection.step1_picker_open
            && self.max_speed == s.max_speed
            && self.max_speed_label == s.max_speed_label
            && self.turn == s.turn
            && self.turn_mode_label == s.turn_mode_label
            && self.snap_degrees_label == s.snap_degrees_label
            && self.smooth_turn_label == s.smooth_turn_label
            && self.laser == s.laser
            && self.server_operator == s.server_operator
            && self.show_desktop_hud_help == s.show_desktop_hud_help
            && self.reduced_motion == s.reduced_motion
            && self.lightweight_display == s.lightweight_display
            && self.show_fps_hud == s.show_fps_hud
            && self.locale == s.locale
            && self.in_session == dash_in_session_for_store(s)
            && self.inventory_live == dash_inventory_live_for_store(s)
            && self.room_save_enabled == s.room_save_enabled
            && self.room_save_status == s.room_save_status
            && session_shell_worlds_eq(self, s)
            && session_enter_eq(self, s)
    }

    pub fn form_eq(&self, s: &DashState) -> bool {
        self.home_mode == s.connection.home_mode
            && self.home_focus == s.connection.home_focus
            && self.home_identifier == s.connection.home_identifier
            && self.home_username == s.connection.home_username
            && self.home_email == s.connection.home_email
            && self.home_birthday == s.connection.home_birthday
            && self.home_remember_me == s.connection.home_remember_me
            && self.home_tos_agreed == s.connection.home_tos_agreed
            && self.home_status == s.connection.home_status
            && self.home_logged_in_as == s.connection.home_logged_in_as
            && self.home_affiliation == s.connection.home_affiliation
            && self.connection_status == s.connection.connection_status
            && self.home_create_open == s.room.home_create_open
            && self.home_session_name == s.room.home_session_name
            && self.home_access_level == s.room.home_access_level
            && self.home_content_rating == s.room.home_content_rating
            // x0148: tier is Desktop-authored (XR never pushes it) — XR must not see a diff here.
            && (!s.room.home_session_actions_enabled || self.viewer_age_tier == s.room.viewer_age_tier)
            && self.home_room_id == s.room.home_room_id
            && self.operator == s.connection.operator
            && self.custom_host == s.connection.custom_host
            && self.custom_host_focus == s.connection.custom_host_focus
            && self.custom_direct_open == s.connection.custom_direct_open
            && self.custom_advanced_open == s.connection.custom_advanced_open
            && self.custom_endpoints_manual == s.connection.custom_endpoints_manual
            && self.custom_auth_url == s.connection.custom_auth_url
            && self.custom_world_url == s.connection.custom_world_url
            && self.custom_assets_url == s.connection.custom_assets_url
            && self.custom_zenoh_connect == s.connection.custom_zenoh_connect
            && self.custom_endpoint_focus == s.connection.custom_endpoint_focus
    }

    /// Write chrome fields only (push path - does not touch form).
    pub fn write_chrome_from(&mut self, s: &DashState) {
        self.open = s.open;
        self.tab = s.tab;
        self.shell = s.connection.shell;
        self.step1_picker_open = s.connection.step1_picker_open;
        self.max_speed = s.max_speed;
        self.max_speed_label = s.max_speed_label.clone();
        self.turn = s.turn;
        self.turn_mode_label = s.turn_mode_label.clone();
        self.snap_degrees_label = s.snap_degrees_label.clone();
        self.smooth_turn_label = s.smooth_turn_label.clone();
        self.laser = s.laser;
        self.server_operator = s.server_operator;
        self.show_desktop_hud_help = s.show_desktop_hud_help;
        self.reduced_motion = s.reduced_motion;
        self.lightweight_display = s.lightweight_display;
        self.show_fps_hud = s.show_fps_hud;
        self.locale = s.locale;
        self.in_session = dash_in_session_for_store(s);
        self.inventory_live = dash_inventory_live_for_store(s);
        self.room_save_enabled = s.room_save_enabled;
        self.room_save_status = s.room_save_status.clone();
        // Desktop authors session-shell worlds_* / enter modal SoT. XR only latches
        // on apply and must not clobber the store when pushing unrelated chrome
        // (x0123 / x0125).
        if s.room.home_session_actions_enabled {
            self.worlds_waiting_host = s.room.worlds_waiting_host;
            self.worlds_can_host_rescue = s.room.worlds_can_host_rescue;
            self.worlds_can_takeover = s.room.worlds_can_takeover;
            self.worlds_nominated_host = s.room.worlds_nominated_host;
            self.worlds_key_stale = s.room.worlds_key_stale;
            self.worlds_host_disconnect = s.room.worlds_host_disconnect;
            self.worlds_in_room = s.room.worlds_in_room;
            self.session_enter_active = s.room.session_enter_active;
            self.session_enter_progress = s.room.session_enter_progress;
            self.session_enter_title = s.room.session_enter_title.clone();
            self.session_enter_logs = s.room.session_enter_logs.clone();
        }
    }

    /// Write form fields only (push path - does not touch chrome / password).
    pub fn write_form_from(&mut self, s: &DashState) {
        self.home_mode = s.connection.home_mode;
        self.home_focus = s.connection.home_focus;
        self.home_identifier = s.connection.home_identifier.clone();
        self.home_username = s.connection.home_username.clone();
        self.home_email = s.connection.home_email.clone();
        self.home_birthday = s.connection.home_birthday.clone();
        self.home_remember_me = s.connection.home_remember_me;
        self.home_tos_agreed = s.connection.home_tos_agreed;
        self.home_status = s.connection.home_status.clone();
        self.home_logged_in_as = s.connection.home_logged_in_as.clone();
        self.home_affiliation = s.connection.home_affiliation.clone();
        self.connection_status = s.connection.connection_status.clone();
        self.home_create_open = s.room.home_create_open;
        self.home_session_name = s.room.home_session_name.clone();
        self.home_access_level = s.room.home_access_level;
        self.home_content_rating = s.room.home_content_rating;
        // x0148: Desktop holds the token and is the only writer of the tier (like `worlds_*`);
        // a stale / token-less XR push must not flip it back to Adult.
        if s.room.home_session_actions_enabled {
            self.viewer_age_tier = s.room.viewer_age_tier;
        }
        self.home_room_id = s.room.home_room_id.clone();
        self.operator = s.connection.operator;
        self.custom_host = s.connection.custom_host.clone();
        self.custom_host_focus = s.connection.custom_host_focus;
        self.custom_direct_open = s.connection.custom_direct_open;
        self.custom_advanced_open = s.connection.custom_advanced_open;
        self.custom_endpoints_manual = s.connection.custom_endpoints_manual;
        self.custom_auth_url = s.connection.custom_auth_url.clone();
        self.custom_world_url = s.connection.custom_world_url.clone();
        self.custom_assets_url = s.connection.custom_assets_url.clone();
        self.custom_zenoh_connect = s.connection.custom_zenoh_connect.clone();
        self.custom_endpoint_focus = s.connection.custom_endpoint_focus;
    }
}

/// Revisioned store for [`SharedDashLogic`] inside `SharedState`.
#[derive(Clone, Debug, Default)]
pub struct SharedDashStore {
    /// Form-field revision. Pull skipped while local form-dirty; push bumps only
    /// when form content actually changes (`form_eq` short-circuit).
    pub revision: u64,
    /// Chrome / Settings revision. Pull skipped while local chrome-dirty; push
    /// is CAS on this value and writes chrome fields only.
    pub chrome_revision: u64,
    pub logic: SharedDashLogic,
}
