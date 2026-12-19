//! Dash enums / DashState / ConnectionEdit / RoomSession / SharedDash* (W5 · P2-1 boundary; x011a · x010c next unit).
//!
//! [`ConnectionEdit`] holds credential / connection-editing fields; [`RoomSession`] holds
//! room-entry / session-progression fields. Both are nested inside [`DashState`].
//!
//! Guarantees: public state shape and chrome/form CAS helpers match pre-split.
//! Non-guarantees: UI art; further field renaming.

use super::super::layout::{Color, Rect, WidgetId};
use super::home::{home_split_rects, HOME_PANE_PAD};
use super::metrics::{organizing_content_height, page_body_rect, settings_content_height};
use crate::prefs::access_level::AccessLevel;
use crate::prefs::content_rating::{AgeTier, ContentRating};
use crate::prefs::operator::{
    expand_custom, ConnectionProfile, Endpoints, OperatorKind, CUSTOM_DEFAULT_HOST,
};
use crate::spatial_lens::{InteractionLaserConfig, LaserFloatParam};
use crate::system_ui::voice_ui::VoiceView;
use crate::turn::{TurnSettings, DEFAULT_SMOOTH_TURN_DEG_PER_SEC, DEFAULT_SNAP_DEGREES};

/// Full-screen onboarding / hub phases (before or instead of classic Dash tabs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnboardingShell {
    Step1Operator,
    Step1FederationStub,
    Step2Auth,
    MainHub,
    /// Classic Home / Settings / Exit after Host a room / Settings.
    Dash,
}

impl OnboardingShell {
    /// Bottom tab strip visible (x0139: also during Step1 / Sign in).
    #[inline]
    pub const fn shows_bottom_tabs(self) -> bool {
        matches!(
            self,
            Self::Step1Operator
                | Self::Step1FederationStub
                | Self::Step2Auth
                | Self::MainHub
                | Self::Dash
        )
    }

    /// Mock nav strip is visual-only (muted, no hit) during Server / Sign in (x0139/x0141).
    #[inline]
    pub const fn locks_nav_tabs(self) -> bool {
        matches!(
            self,
            Self::Step1Operator | Self::Step1FederationStub | Self::Step2Auth
        )
    }

    /// Floating inset + rounded top/bottom chrome + center board (x0142).
    /// Same set as [`Self::shows_bottom_tabs`] (Server → Sign in → MainHub / Dash).
    #[inline]
    pub const fn float_chrome_bars(self) -> bool {
        self.shows_bottom_tabs()
    }
}

/// MainHub intent tabs: join sessions vs create/host worlds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MainHubTab {
    #[default]
    Participation,
    Organizing,
}

/// Session display-name cap (input + status; keep in sync with desktop join status).
pub const SESSION_NAME_MAX: usize = 48;
/// Fallback world name when `home_session_name` is left blank (#362).
pub const DEFAULT_SESSION_NAME: &str = "FRICK World";

/// New `room_id` for Create -> Start (16 lowercase hex, same shape as world-server
/// `Rooms.random_room_id/0`). Charset `[A-Za-z0-9_-]+`, max 64 bytes.
///
/// Not CSPRNG: time+seq mix is enough to avoid accidental reuse across Create opens;
/// collision/prediction risk is negligible for local room ids (no secrecy).
pub fn fresh_create_room_id() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // Mix time + a process-local counter so rapid Create opens do not collide.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mixed = nanos
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(u128::from(seq) << 48);
    format!("{:016x}", mixed as u64)
}
/// Login / register field cap (identifier, password, email, ...).
const HOME_ACCOUNT_FIELD_MAX: usize = 64;
/// Step1 Advanced endpoint URL / zenoh connect cap (x0127).
const CUSTOM_ENDPOINT_FIELD_MAX: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DashTab {
    /// Account shell (login / register / logout).
    Home,
    /// Pinned Exit Facet body.
    Exit,
    /// Official Settings Facet body.
    Settings,
    /// Inventory take-out (x006d).
    Inventory,
    /// In-room Room tab (x00b6).
    Room,
    /// Legacy / Join waiting shell carrier (no bottom tab; catalog is MainHub).
    Worlds,
}

/// Room tab sub-menus (Resonite Session-like; x00b6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RoomSubTab {
    #[default]
    Settings,
    Users,
    Permissions,
    /// Microphone, output volume, personal space, per-peer mute / block (x0152).
    Voice,
}

/// Settings left-pane category (local per surface; not mirrored Desktop↔XR).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsCategory {
    #[default]
    Locomotion,
    Interface,
    Laser,
    Voice,
    Connection,
    ServerOperator,
    Safety,
    Debug,
}

impl SettingsCategory {
    pub const ALL: [Self; 8] = [
        Self::Locomotion,
        Self::Interface,
        Self::Laser,
        Self::Voice,
        Self::Connection,
        Self::ServerOperator,
        Self::Safety,
        Self::Debug,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Locomotion => "Locomotion",
            Self::Interface => "Interface",
            Self::Laser => "Laser",
            Self::Voice => "Voice",
            Self::Connection => "Connection",
            Self::ServerOperator => "Server Operator",
            Self::Safety => "Safety",
            Self::Debug => "Debug",
        }
    }

    pub const fn widget_id(self) -> WidgetId {
        match self {
            Self::Locomotion => WidgetId::SettingsCatLocomotion,
            Self::Interface => WidgetId::SettingsCatInterface,
            Self::Laser => WidgetId::SettingsCatLaser,
            Self::Voice => WidgetId::SettingsCatVoice,
            Self::Connection => WidgetId::SettingsCatConnection,
            Self::ServerOperator => WidgetId::SettingsCatServerOperator,
            Self::Safety => WidgetId::SettingsCatSafety,
            Self::Debug => WidgetId::SettingsCatDebug,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeMode {
    Login,
    Register,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeField {
    Identifier,
    Password,
    /// Register-only re-entry of Password (#503). Secret like Password.
    PasswordConfirm,
    Username,
    Email,
    Birthday,
    /// Create-world session display name (x0037).
    SessionName,
    /// Settings advanced: fixed `ROOM_ID` for debug Join/Start (x007c Phase 4).
    RoomId,
    /// Room → Users: kick target sub (x0105).
    KickSub,
}

impl HomeField {
    /// Secret fields never route through OS IME / SendInput (P0-1).
    pub const fn is_secret(self) -> bool {
        matches!(self, Self::Password | Self::PasswordConfirm)
    }
}

/// Step1 Advanced endpoint field focus (x0127).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomEndpointField {
    Auth,
    World,
    Assets,
    Relay,
}

impl CustomEndpointField {
    pub const fn widget_id(self) -> WidgetId {
        match self {
            Self::Auth => WidgetId::OperatorCustomAuth,
            Self::World => WidgetId::OperatorCustomWorld,
            Self::Assets => WidgetId::OperatorCustomAssets,
            Self::Relay => WidgetId::OperatorCustomRelay,
        }
    }

    /// Settings Connection profile Advanced fields (x0129; same model as Step1).
    pub const fn settings_widget_id(self) -> WidgetId {
        match self {
            Self::Auth => WidgetId::SettingsConnAuth,
            Self::World => WidgetId::SettingsConnWorld,
            Self::Assets => WidgetId::SettingsConnAssets,
            Self::Relay => WidgetId::SettingsConnRelay,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auth => "Auth",
            Self::World => "World",
            Self::Assets => "Assets",
            Self::Relay => "Relay",
        }
    }
}

/// Warning shown on the Step1 subtitle / directly above the Settings Apply row (and on the
/// blocked Recent row) while a remote unencrypted connection awaits its confirming second
/// press.
pub const CLEARTEXT_REMOTE_WARNING: &str =
    "Unencrypted link to a remote host. Press again to confirm.";

/// One unconfirmed remote-cleartext Connect / Apply, bound to the screen it was shown on
/// (see [`DashState::block_unconfirmed_cleartext_remote`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleartextRemotePending {
    shell: OnboardingShell,
    tab: DashTab,
    endpoints: Endpoints,
}

/// Connection selection captured before a Settings Use press (see
/// [`DashState::connection_draft`]).
#[derive(Clone, Debug)]
pub struct ConnectionDraft {
    operator: OperatorKind,
    custom_host: String,
    manual: bool,
    advanced_open: bool,
    endpoints: Endpoints,
}

/// Credential / connection-editing state (W5 · P2-1 boundary).
///
/// Guarantees: field shapes and CAS semantics unchanged from pre-split DashState.
/// Non-guarantees: further renaming or sub-splitting within ConnectionEdit.
#[derive(Clone, Debug)]
pub struct ConnectionEdit {
    /// Home / account shell (x0018).
    pub home_mode: HomeMode,
    pub home_focus: Option<HomeField>,
    /// IME composition suffix for focused field paint (x0102). Not in SharedDashLogic.
    pub ime_preedit_paint: String,
    /// Full selection of the active editable field (Ctrl/Cmd+A or focus grab · #362).
    /// Not in SharedDashLogic — local paint / replace semantics only.
    pub field_select_all: bool,
    pub home_identifier: String,
    pub home_password: String,
    /// Register confirm field (#503). Per-surface like home_password; never in SharedDashLogic.
    pub home_password_confirm: String,
    pub home_username: String,
    pub home_email: String,
    pub home_birthday: String,
    pub home_remember_me: bool,
    /// Register: ToS checkbox (must be true to submit; x P3 hygiene).
    pub home_tos_agreed: bool,
    /// Per-field hint under the control (register validation · #527). Not in SharedDashLogic.
    /// Lives on [`ConnectionEdit`] even for [`HomeField::SessionName`] / [`HomeField::RoomId`]
    /// (data in [`RoomSession`]): one focus/error channel for the Home form across both nests.
    pub home_field_error: Option<(HomeField, String)>,
    pub home_status: String,
    pub home_logged_in_as: Option<String>,
    /// Onboarding / main-hub shell (Step1-3).
    pub shell: OnboardingShell,
    pub operator: OperatorKind,
    pub custom_host: String,
    /// Focus for Step1 easy host / Auth URL field.
    pub custom_host_focus: bool,
    /// Step1 Direct connect Advanced panel open (x0127).
    pub custom_advanced_open: bool,
    /// Step1 locale toggle mock only (x0138). Not mirrored; does not translate strings.
    pub step1_locale_ja: bool,
    /// When true, Connect uses the four Advanced fields as-is (x0127 individual mode).
    pub custom_endpoints_manual: bool,
    pub custom_auth_url: String,
    pub custom_world_url: String,
    pub custom_assets_url: String,
    pub custom_zenoh_connect: String,
    /// Focus among Advanced Auth/World/Assets/Relay fields (mutually exclusive with host).
    pub custom_endpoint_focus: Option<CustomEndpointField>,
    /// Remote cleartext endpoints the user was warned about and has not yet confirmed.
    /// A repeated Connect / Apply proceeds only with the identical resolved endpoints on the
    /// same screen; editing any connection field discards it. Never persisted.
    pub cleartext_remote_pending: Option<CleartextRemotePending>,
    /// Step1 Recent rows (x0128). Not mirrored via SharedDashLogic — each surface
    /// reloads from prefs (Desktop boot/logout/Connect; XR should call
    /// [`DashState::reload_connection_profiles`] when entering Step1).
    pub connection_profiles: Vec<ConnectionProfile>,
}

impl Default for ConnectionEdit {
    fn default() -> Self {
        let custom_ep = expand_custom(CUSTOM_DEFAULT_HOST);
        Self {
            home_mode: HomeMode::Login,
            // Step1 has no account fields; Identifier focus waits for Step2 (#362).
            home_focus: None,
            ime_preedit_paint: String::new(),
            // Select-all on focus replaces without backspacing (#362).
            field_select_all: false,
            home_identifier: String::new(),
            home_password: String::new(),
            home_password_confirm: String::new(),
            home_username: String::new(),
            home_email: String::new(),
            home_birthday: String::new(),
            home_remember_me: true,
            home_tos_agreed: false,
            home_field_error: None,
            home_status: "Sign in to create or join a world".into(),
            home_logged_in_as: None,
            shell: OnboardingShell::Step1Operator,
            operator: OperatorKind::Official,
            custom_host: CUSTOM_DEFAULT_HOST.into(),
            custom_host_focus: false,
            custom_advanced_open: false,
            step1_locale_ja: false,
            custom_endpoints_manual: false,
            custom_auth_url: custom_ep.auth_url,
            custom_world_url: custom_ep.world_url,
            custom_assets_url: custom_ep.assets_url,
            custom_zenoh_connect: custom_ep.zenoh_connect,
            custom_endpoint_focus: None,
            cleartext_remote_pending: None,
            connection_profiles: Vec::new(),
        }
    }
}

/// Room entry and session progression state (W5 · P2-1 boundary).
///
/// Guarantees: field shapes and CAS semantics unchanged from pre-split DashState.
/// Non-guarantees: further renaming or sub-splitting within RoomSession.
#[derive(Clone, Debug)]
pub struct RoomSession {
    /// When true, Home shows create-world placeholder panel (x0037).
    pub home_create_open: bool,
    pub home_session_name: String,
    pub home_access_level: AccessLevel,
    /// x0148: room `content_rating` sent on create. Never holds an adult band for a minor tier
    /// (see [`DashState::apply_viewer_age_tier`]); world AccessGate remains the SSoT (x0146).
    pub home_content_rating: ContentRating,
    /// x0148: viewer age tier from the (unverified) JWT claim; fail-closed `Minor`. UI hint only.
    pub viewer_age_tier: AgeTier,
    /// Zenoh / world `room_id` (from env); shown read-only on create panel.
    pub home_room_id: String,
    /// When false (XR), local HTTP is off; Start/Join/Worlds/Kick delegate to Desktop
    /// (x0123 / x0124). Not a reason to hide those CTAs.
    pub home_session_actions_enabled: bool,
    /// Worlds catalog rows (x007c): room_id, visibility, role_hint, owner_sub.
    pub worlds_rooms: Vec<(String, String, String, String)>,
    /// Selected catalog room_id (stable across Refresh reorder).
    pub worlds_selected: Option<String>,
    pub worlds_mine_only: bool,
    /// Participation catalog: first visible room index (windowed list).
    pub worlds_catalog_scroll: usize,
    /// Trackpad/wheel pixel accumulator before stepping one catalog row.
    pub worlds_catalog_scroll_accum: f32,
    pub worlds_status: String,
    /// Desktop-authored in-session flag mirrored via SharedDashLogic (XR Inventory gate).
    pub in_session_peer: bool,
    /// Desktop-authored Live flag (Inventory allowed - x007f); XR echoes via SharedDashLogic.
    pub inventory_live_peer: bool,
    /// In-room shell: waiting for host frames after Join (x007c).
    pub worlds_waiting_host: bool,
    /// Waiting overlay may show Host Rescue only when viewer owns the room (x007c).
    pub worlds_can_host_rescue: bool,
    /// Waiting overlay may show Takeover when session is dormant / lease-expired (x0080).
    pub worlds_can_takeover: bool,
    /// Local sub is handover candidate (x00a1; accept then auto-host when Server Operator ON).
    pub worlds_nominated_host: bool,
    /// Last Waiting host-session poll (x0080 nomination / takeover CTA).
    pub worlds_session_poll_at: Option<std::time::Instant>,
    /// Live -> WaitingHost after frames stall (distinct copy from first join wait).
    pub worlds_host_disconnect: bool,
    /// Last observed `last_frame_tick` used for first-Frame Live transition.
    pub worlds_seen_frame_tick: Option<u64>,
    /// Wall time of last *new* frame tick (enter UX). Stall uses SharedState host-alive.
    pub worlds_last_frame_at: Option<std::time::Instant>,
    /// True after successful Join/Host until Leave/Logout (gates stall UX).
    pub worlds_in_room: bool,
    /// Room key epoch advanced on Token refresh - Rejoin / Leave required (x007e).
    pub worlds_key_stale: bool,
    /// Create / Join / Host: modal until first host frame (or Cancel).
    pub session_enter_active: bool,
    /// Terms re-consent prompt (x014a). Surface-local (never mirrored): only the Desktop
    /// auth flow opens it, after world answered `tos_reconsent_required`.
    pub tos_reconsent: Option<crate::api::tos_gate::TosPrompt>,
    /// Enter opened the dash; first Live Frame may auto-close it. Cleared when the
    /// user changes `open` (local Esc/Menu `toggle`, or peer chrome snap) so Live
    /// must not clobber an intentional open (#446).
    pub session_enter_close_dash_on_live: bool,
    /// 0.0..=1.0 enter progress (discrete steps from auth worker).
    pub session_enter_progress: f32,
    pub session_enter_title: String,
    /// Newest last; capped in [`DashState::push_session_enter_log`].
    pub session_enter_logs: Vec<String>,
    /// Wall time when post-join Frame wait began (heartbeat elapsed).
    pub session_enter_wait_since: Option<std::time::Instant>,
    /// Wall time when the first host Frame arrived during enter (gates Presence grace · s-828).
    pub session_enter_first_frame_at: Option<std::time::Instant>,
    /// True after Manifest watermark observed during enter wait.
    pub session_enter_seen_manifest: bool,
    /// Last enter-wait detail / heartbeat log.
    pub session_enter_last_detail_at: Option<std::time::Instant>,
}

impl Default for RoomSession {
    fn default() -> Self {
        Self {
            home_create_open: false,
            // Empty + placeholder; avoids appending after prefilled default (#362).
            home_session_name: String::new(),
            home_access_level: AccessLevel::Public,
            home_content_rating: ContentRating::default(),
            viewer_age_tier: AgeTier::default(),
            home_room_id: "local".into(),
            home_session_actions_enabled: true,
            worlds_rooms: Vec::new(),
            worlds_selected: None,
            worlds_mine_only: false,
            worlds_catalog_scroll: 0,
            worlds_catalog_scroll_accum: 0.0,
            worlds_status: String::new(),
            in_session_peer: false,
            inventory_live_peer: false,
            worlds_waiting_host: false,
            worlds_can_host_rescue: false,
            worlds_can_takeover: false,
            worlds_nominated_host: false,
            worlds_session_poll_at: None,
            worlds_host_disconnect: false,
            worlds_seen_frame_tick: None,
            worlds_last_frame_at: None,
            worlds_in_room: false,
            worlds_key_stale: false,
            session_enter_active: false,
            tos_reconsent: None,
            session_enter_close_dash_on_live: false,
            session_enter_progress: 0.0,
            session_enter_title: String::new(),
            session_enter_logs: Vec::new(),
            session_enter_wait_since: None,
            session_enter_first_frame_at: None,
            session_enter_seen_manifest: false,
            session_enter_last_detail_at: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DashState {
    pub open: bool,
    pub tab: DashTab,
    pub time_label: String,
    pub fps_label: String,
    pub canvas_w: f32,
    pub canvas_h: f32,
    /// Personal max move speed (m/s). Displayed in Settings; edit via virtual keyboard later.
    pub max_speed: f32,
    pub max_speed_label: String,
    pub turn: TurnSettings,
    pub turn_mode_label: String,
    pub snap_degrees_label: String,
    pub smooth_turn_label: String,
    /// Interaction laser knobs (x00ee); prefs-backed, chrome-synced Desktop↔XR.
    pub laser: InteractionLaserConfig,
    /// XR companion present (x0053); when false, hotswitch row is muted.
    pub hotswitch_available: bool,
    pub hotswitch_auto: bool,
    pub hotswitch_suppressed: bool,
    pub hotswitch_label: String,
    /// Front-most hit under pointer / laser (Button hover).
    pub hover: Option<WidgetId>,
    /// Hit while primary is down (Button press).
    pub pressed: Option<WidgetId>,
    /// Credential / connection-editing state (W5 · P2-1 boundary).
    pub connection: ConnectionEdit,
    /// Room entry / session-progression state (W5 · P2-1 boundary).
    pub room: RoomSession,
    /// MainHub: Participation (default) vs Organizing.
    /// Not in [`SharedDashLogic`] - Desktop↔XR do not sync this sub-tab (same as `worlds_*`).
    pub main_hub_tab: MainHubTab,
    /// Local host / Organizing gate (Settings). Distinct from Step1 [`OperatorKind`].
    pub server_operator: bool,
    /// Show Desktop 3D idle controls hint HUD after 3s idle (Settings Interface · #361).
    pub show_desktop_hud_help: bool,
    /// Inventory Drive rows (x006d); filled by surface after refresh.
    pub inventory_nodes: Vec<(String, String, String)>, // node_id, kind, name
    pub inventory_selected: Option<usize>,
    /// One-shot take-out target (XR peer / lag); not mirrored.
    /// Consumed at InventoryTakeOut entry (discarded on busy/blocked - XR re-fires).
    pub inventory_take_out_override: Option<(String, String)>,
    /// Peer/Context Save PutBack correlation; consumed on put_back mirror publish (x00ce).
    pub inventory_put_back_correlation: Option<u64>,
    /// Scene mesh rows for put-back (x006e); `(entity_id, blake3)`.
    pub scene_meshes: Vec<(u32, String)>,
    /// Multi-select indices into `scene_meshes` (x007f put-back). Despawn uses first.
    pub scene_selected: Vec<usize>,
    pub inventory_status: String,
    /// Room tab sub-menu (local; not mirrored Desktop↔XR - x00b6).
    pub room_sub_tab: RoomSubTab,
    /// Soft UI: host Token **or** catalog owner match (#427 / x0098; Desktop authors;
    /// XR echoes via chrome - x00b7). Final auth: host Dual then world
    /// `active_host ∩ scene_writer` on the compute host.
    pub room_save_enabled: bool,
    /// Save Changes status line (saving / saved / forbidden / conflict). Desktop->XR chrome.
    pub room_save_status: String,
    /// Room → Users kick target sub (x0105; local; not chrome-synced).
    pub room_kick_sub: String,
    /// Kick status line (local).
    pub room_kick_status: String,
    /// Voice panel snapshot, pulled from `VoiceControl` (local to each surface; x0152).
    pub voice: VoiceView,
    /// Chrome mic waveform history (`0..=100` pitch samples; newest first / left).
    pub meter_wave: [u8; crate::system_ui::voice_ui::INPUT_WAVE_BINS],
    /// Peer chosen in the Voice list (`sub`; cleared when the peer leaves).
    pub voice_selected: Option<String>,
    /// Chrome mic-mode dropdown open (Mute / Normal selectable; stubs gray).
    pub mic_mode_menu_open: bool,
    /// Report dialog + Settings entry snapshot, pulled from `ReportFlow` (x0154; per surface).
    pub report: crate::voice::report::ReportSnapshot,
    /// Settings left-pane category (local per surface; not mirrored Desktop↔XR).
    pub settings_category: SettingsCategory,
    /// Settings body scroll offset (px); content above bottom tabs is clipped.
    pub settings_scroll: f32,
    /// Grab offset from scrollbar thumb top while dragging (`None` = idle).
    pub settings_scroll_drag: Option<f32>,
    /// MainHub Organizing body scroll offset (px); same continuous model as Settings.
    pub organizing_scroll: f32,
    /// Grab offset from Organizing scrollbar thumb top while dragging (`None` = idle).
    pub organizing_scroll_drag: Option<f32>,
}

impl Default for DashState {
    fn default() -> Self {
        let max_speed = alchemy_protocol::DEFAULT_MOVE_SPEED;
        let turn = TurnSettings::default();
        Self {
            open: false,
            tab: DashTab::Home,
            time_label: "00:00:00".into(),
            fps_label: "0 FPS".into(),
            canvas_w: 960.0,
            canvas_h: 540.0,
            max_speed,
            max_speed_label: format!("Max speed: {max_speed:.1} m/s"),
            turn,
            turn_mode_label: format!("Turn: {} (tap to toggle)", turn.mode.label()),
            snap_degrees_label: format!("Snap angle: {DEFAULT_SNAP_DEGREES:.0} deg"),
            smooth_turn_label: format!("Smooth rate: {DEFAULT_SMOOTH_TURN_DEG_PER_SEC:.0} deg/s"),
            laser: InteractionLaserConfig::default(),
            hotswitch_available: false,
            hotswitch_auto: true,
            hotswitch_suppressed: false,
            hotswitch_label: "VR hotswitch: Desktop-only".into(),
            hover: None,
            pressed: None,
            connection: ConnectionEdit::default(),
            room: RoomSession::default(),
            main_hub_tab: MainHubTab::Participation,
            server_operator: false,
            show_desktop_hud_help: true,
            inventory_nodes: Vec::new(),
            inventory_selected: None,
            inventory_take_out_override: None,
            inventory_put_back_correlation: None,
            scene_meshes: Vec::new(),
            scene_selected: Vec::new(),
            inventory_status: String::new(),
            room_sub_tab: RoomSubTab::Settings,
            room_save_enabled: false,
            room_save_status: String::new(),
            room_kick_sub: String::new(),
            room_kick_status: String::new(),
            voice: VoiceView::default(),
            meter_wave: [0; crate::system_ui::voice_ui::INPUT_WAVE_BINS],
            voice_selected: None,
            mic_mode_menu_open: false,
            report: Default::default(),
            settings_category: SettingsCategory::Locomotion,
            settings_scroll: 0.0,
            settings_scroll_drag: None,
            organizing_scroll: 0.0,
            organizing_scroll_drag: None,
        }
    }
}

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
    pub home_create_open: bool,
    pub home_session_name: String,
    pub home_access_level: AccessLevel,
    pub home_content_rating: ContentRating,
    pub viewer_age_tier: AgeTier,
    pub home_room_id: String,
    pub operator: OperatorKind,
    pub custom_host: String,
    pub custom_host_focus: bool,
    pub custom_advanced_open: bool,
    pub custom_endpoints_manual: bool,
    pub custom_auth_url: String,
    pub custom_world_url: String,
    pub custom_assets_url: String,
    pub custom_zenoh_connect: String,
    pub custom_endpoint_focus: Option<CustomEndpointField>,
    pub server_operator: bool,
    pub show_desktop_hud_help: bool,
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
fn dash_in_session_for_store(s: &DashState) -> bool {
    if s.room.home_session_actions_enabled {
        s.session_shell_active()
    } else {
        s.room.in_session_peer
    }
}

/// Live-only Inventory gate (x007f): in-room, not waiting / KeyStale / entering.
fn dash_inventory_live_for_store(s: &DashState) -> bool {
    if s.room.home_session_actions_enabled {
        s.inventory_live_allowed()
    } else {
        s.room.inventory_live_peer
    }
}

/// Desktop authors session-shell worlds_* into SharedDash; XR ignores them for chrome_eq
/// so a chrome push cannot force a revision bump / clobber (x0123).
fn session_shell_worlds_eq(logic: &SharedDashLogic, s: &DashState) -> bool {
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
fn session_enter_eq(logic: &SharedDashLogic, s: &DashState) -> bool {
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
            home_create_open: s.room.home_create_open,
            home_session_name: s.room.home_session_name.clone(),
            home_access_level: s.room.home_access_level,
            home_content_rating: s.room.home_content_rating,
            viewer_age_tier: s.room.viewer_age_tier,
            home_room_id: s.room.home_room_id.clone(),
            operator: s.connection.operator,
            custom_host: s.connection.custom_host.clone(),
            custom_host_focus: s.connection.custom_host_focus,
            custom_advanced_open: s.connection.custom_advanced_open,
            custom_endpoints_manual: s.connection.custom_endpoints_manual,
            custom_auth_url: s.connection.custom_auth_url.clone(),
            custom_world_url: s.connection.custom_world_url.clone(),
            custom_assets_url: s.connection.custom_assets_url.clone(),
            custom_zenoh_connect: s.connection.custom_zenoh_connect.clone(),
            custom_endpoint_focus: s.connection.custom_endpoint_focus,
            server_operator: s.server_operator,
            show_desktop_hud_help: s.show_desktop_hud_help,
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
            && self.max_speed == s.max_speed
            && self.max_speed_label == s.max_speed_label
            && self.turn == s.turn
            && self.turn_mode_label == s.turn_mode_label
            && self.snap_degrees_label == s.snap_degrees_label
            && self.smooth_turn_label == s.smooth_turn_label
            && self.laser == s.laser
            && self.server_operator == s.server_operator
            && self.show_desktop_hud_help == s.show_desktop_hud_help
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
        self.max_speed = s.max_speed;
        self.max_speed_label = s.max_speed_label.clone();
        self.turn = s.turn;
        self.turn_mode_label = s.turn_mode_label.clone();
        self.snap_degrees_label = s.snap_degrees_label.clone();
        self.smooth_turn_label = s.smooth_turn_label.clone();
        self.laser = s.laser;
        self.server_operator = s.server_operator;
        self.show_desktop_hud_help = s.show_desktop_hud_help;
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
        self.custom_advanced_open = s.connection.custom_advanced_open;
        self.custom_endpoints_manual = s.connection.custom_endpoints_manual;
        self.custom_auth_url = s.connection.custom_auth_url.clone();
        self.custom_world_url = s.connection.custom_world_url.clone();
        self.custom_assets_url = s.connection.custom_assets_url.clone();
        self.custom_zenoh_connect = s.connection.custom_zenoh_connect.clone();
        self.custom_endpoint_focus = s.connection.custom_endpoint_focus;
    }

    /// Apply Esc/Menu chrome + Settings. Clears hover when layout identity changes.
    pub fn apply_chrome_to(&self, s: &mut DashState) -> bool {
        let layout_changed =
            s.open != self.open || s.tab != self.tab || s.connection.shell != self.shell;
        let mut changed = layout_changed;
        if s.open != self.open {
            s.open = self.open;
            if !s.open {
                s.mic_mode_menu_open = false;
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
        if layout_changed || !s.open {
            s.hover = None;
            s.pressed = None;
            s.clear_settings_scrollbar_drag();
            s.clear_organizing_scrollbar_drag();
        }
        changed
    }

    /// Apply Home / onboarding form fields (not password).
    pub fn apply_form_to(&self, s: &mut DashState) -> bool {
        let mut changed = false;
        if s.connection.home_mode != self.home_mode {
            s.connection.home_mode = self.home_mode;
            // Same rule as the local Login/Register buttons: confirm never survives a switch (#503).
            s.connection.home_password_confirm.clear();
            changed = true;
        }
        if s.connection.home_focus != self.home_focus {
            s.connection.home_focus = self.home_focus;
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
            s.connection.home_logged_in_as = self.home_logged_in_as.clone();
            changed = true;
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
        // was for the old values.
        if s.connection.operator != self.operator
            || s.connection.custom_host != self.custom_host
            || s.connection.custom_endpoints_manual != self.custom_endpoints_manual
            || s.connection.custom_auth_url != self.custom_auth_url
            || s.connection.custom_world_url != self.custom_world_url
            || s.connection.custom_assets_url != self.custom_assets_url
            || s.connection.custom_zenoh_connect != self.custom_zenoh_connect
        {
            s.connection.cleartext_remote_pending = None;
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
        if s.connection.custom_advanced_open != self.custom_advanced_open {
            s.connection.custom_advanced_open = self.custom_advanced_open;
            changed = true;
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
        changed
    }

    /// Full apply (chrome + form). Per-surface fields untouched.
    pub fn apply_to(&self, s: &mut DashState) {
        self.apply_chrome_to(s);
        self.apply_form_to(s);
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

/// Button / hit target color: press darkens, hover lightens.
pub fn interact_color(base: Color, hovered: bool, pressed: bool) -> Color {
    if pressed {
        Color::rgba(
            (base.r * 0.72).clamp(0.0, 1.0),
            (base.g * 0.72).clamp(0.0, 1.0),
            (base.b * 0.72).clamp(0.0, 1.0),
            base.a,
        )
    } else if hovered {
        Color::rgba(
            (base.r + 0.18).min(1.0),
            (base.g + 0.18).min(1.0),
            (base.b + 0.22).min(1.0),
            base.a,
        )
    } else {
        base
    }
}

impl DashState {
    pub(crate) fn interact(&self, id: WidgetId, base: Color) -> Color {
        interact_color(base, self.hover == Some(id), self.pressed == Some(id))
    }

    /// Insert one chrome pitch sample at the left. Returns whether any bin changed.
    ///
    /// Unvoiced (`0`) scrolls in from the left like any other sample so the
    /// trailing waveform drains rightward instead of vanishing in one frame.
    /// Cost: a full drain can trigger up to [`crate::system_ui::voice_ui::INPUT_WAVE_BINS`]
    /// chrome-only rebuilds via pull (`wave_changed`).
    pub(crate) fn push_meter_wave(&mut self, pitch_pct: u8) -> bool {
        let pitch = pitch_pct.min(100);
        let mut changed = false;
        let last = crate::system_ui::voice_ui::INPUT_WAVE_BINS - 1;
        // Shift older samples right so the newest appears on the left.
        for i in (1..=last).rev() {
            if self.meter_wave[i] != self.meter_wave[i - 1] {
                changed = true;
            }
            self.meter_wave[i] = self.meter_wave[i - 1];
        }
        if self.meter_wave[0] != pitch {
            changed = true;
        }
        self.meter_wave[0] = pitch;
        changed
    }

    pub fn refresh_turn_labels(&mut self) {
        self.turn_mode_label = format!("Turn: {} (tap to toggle)", self.turn.mode.label());
        self.snap_degrees_label = format!("Snap angle: {:.0} deg", self.turn.snap_degrees);
        self.smooth_turn_label = format!("Smooth rate: {:.0} deg/s", self.turn.smooth_deg_per_sec);
    }

    pub fn toggle_turn_mode(&mut self) {
        self.turn.mode = self.turn.mode.toggle();
        self.refresh_turn_labels();
    }

    pub fn refresh_hotswitch_label(&mut self) {
        self.hotswitch_label = if !self.hotswitch_available {
            "VR hotswitch: Desktop-only (needs OpenXR)".into()
        } else if self.hotswitch_suppressed {
            "VR hotswitch auto: suppressed (F8 still works)".into()
        } else if self.hotswitch_auto {
            "VR hotswitch auto: ON (F8 manual)".into()
        } else {
            "VR hotswitch auto: OFF (F8 manual)".into()
        };
    }

    pub fn toggle_hotswitch_auto(&mut self) {
        if !self.hotswitch_available {
            return;
        }
        self.hotswitch_auto = !self.hotswitch_auto;
        self.refresh_hotswitch_label();
    }

    /// Current Advanced / stored Custom endpoint bundle (x0127).
    pub fn custom_endpoints(&self) -> Endpoints {
        Endpoints {
            auth_url: self.connection.custom_auth_url.clone(),
            world_url: self.connection.custom_world_url.clone(),
            assets_url: self.connection.custom_assets_url.clone(),
            zenoh_connect: self.connection.custom_zenoh_connect.clone(),
        }
    }

    /// Apply an Endpoints bundle into the Advanced fields (does not flip manual).
    pub fn set_custom_endpoints(&mut self, ep: &Endpoints) {
        self.connection.custom_auth_url = ep.auth_url.clone();
        self.connection.custom_world_url = ep.world_url.clone();
        self.connection.custom_assets_url = ep.assets_url.clone();
        self.connection.custom_zenoh_connect = ep.zenoh_connect.clone();
    }

    /// Easy-host edit path: re-expand 4 fields and leave individual mode (x0127).
    pub fn refresh_custom_endpoints_from_host(&mut self) {
        // Any edit that re-expands the endpoints discards a pending cleartext confirmation.
        self.connection.cleartext_remote_pending = None;
        let ep = expand_custom(&self.connection.custom_host);
        self.set_custom_endpoints(&ep);
        self.connection.custom_endpoints_manual = false;
    }

    /// Reload Step1 / Settings Recent rows from disk prefs (x0128 / x0129).
    pub fn reload_connection_profiles(&mut self) {
        self.connection.connection_profiles = crate::prefs::operator::load().recent_profiles();
    }

    /// True when easy/Advanced connection fields accept text (Step1 or Settings Connection · x0129).
    pub fn connection_endpoint_edit_active(&self) -> bool {
        self.connection.shell == OnboardingShell::Step1Operator
            || (self.connection.shell == OnboardingShell::Dash
                && self.tab == DashTab::Settings
                && self.settings_category == SettingsCategory::Connection)
    }

    /// Display name for the currently selected connection (Settings Current · x0129).
    pub fn current_connection_display_name(&self) -> String {
        match self.connection.operator {
            OperatorKind::Official => crate::prefs::operator::FRICK_PUBLIC_DISPLAY_NAME.to_string(),
            OperatorKind::Custom => {
                let ep = if self.connection.custom_endpoints_manual {
                    self.custom_endpoints()
                } else {
                    expand_custom(&self.connection.custom_host)
                };
                crate::prefs::operator::display_name_for_connection(
                    &self.connection.custom_host,
                    &ep,
                )
            }
            OperatorKind::Federation => "Federation (coming soon)".into(),
        }
    }

    /// Resolved 4 endpoints for Current summary / Apply preview (x0129).
    pub fn current_connection_endpoints(&self) -> Endpoints {
        let manual = self.custom_endpoints();
        crate::prefs::operator::endpoints_for(
            self.connection.operator,
            &self.connection.custom_host,
            self.connection.custom_endpoints_manual,
            &manual,
        )
    }

    /// Confirmation gate before Connect / Apply (P0-1 · unencrypted link to a remote host).
    ///
    /// **Mutates state** (records / consumes [`Self::cleartext_remote_pending`]). Returns
    /// `true` when the action must **stop** here: the first attempt with remote cleartext
    /// endpoints ([`crate::prefs::operator::endpoint_is_cleartext_remote`]) is recorded and the
    /// page shows [`CLEARTEXT_REMOTE_WARNING`] (see [`Self::cleartext_remote_warning`]).
    /// Repeating on the **same screen** with the identical resolved endpoints proceeds (and
    /// consumes the confirmation). A confirmation is not shared across screens, and any edit
    /// that re-expands or changes the endpoint fields discards it. Endpoints that are not
    /// flagged never block and clear any pending confirmation.
    pub fn block_unconfirmed_cleartext_remote(&mut self) -> bool {
        let endpoints = self.current_connection_endpoints();
        if !crate::prefs::operator::endpoint_is_cleartext_remote(&endpoints) {
            self.connection.cleartext_remote_pending = None;
            return false;
        }
        let attempt = CleartextRemotePending {
            shell: self.connection.shell,
            tab: self.tab,
            endpoints,
        };
        if self.connection.cleartext_remote_pending.as_ref() == Some(&attempt) {
            self.connection.cleartext_remote_pending = None;
            return false;
        }
        self.connection.cleartext_remote_pending = Some(attempt);
        true
    }

    /// Warning to render while a remote-cleartext confirmation is pending on this screen.
    pub fn cleartext_remote_warning(&self) -> Option<&'static str> {
        self.connection
            .cleartext_remote_pending
            .as_ref()
            .filter(|p| p.shell == self.connection.shell && p.tab == self.tab)
            .map(|_| CLEARTEXT_REMOTE_WARNING)
    }

    /// Like [`Self::cleartext_remote_warning`], but only when the pending confirmation is
    /// for exactly `ep` (marks the one Recent row that was blocked).
    pub fn cleartext_remote_warning_for(&self, ep: &Endpoints) -> Option<&'static str> {
        self.connection
            .cleartext_remote_pending
            .as_ref()
            .filter(|p| p.shell == self.connection.shell && p.tab == self.tab && p.endpoints == *ep)
            .map(|_| CLEARTEXT_REMOTE_WARNING)
    }

    /// Drop a pending confirmation once the user is no longer on the screen it was shown on
    /// (called on every UI rebuild), so returning later starts over.
    pub fn discard_cleartext_remote_if_off_screen(&mut self) {
        if self
            .connection
            .cleartext_remote_pending
            .as_ref()
            .is_some_and(|p| p.shell != self.connection.shell || p.tab != self.tab)
        {
            self.connection.cleartext_remote_pending = None;
        }
    }

    /// Snapshot of the editable connection selection (Settings Use reverts it when blocked).
    pub fn connection_draft(&self) -> ConnectionDraft {
        ConnectionDraft {
            operator: self.connection.operator,
            custom_host: self.connection.custom_host.clone(),
            manual: self.connection.custom_endpoints_manual,
            advanced_open: self.connection.custom_advanced_open,
            endpoints: self.custom_endpoints(),
        }
    }

    /// Restore a [`ConnectionDraft`] **without** touching a pending cleartext confirmation.
    pub fn restore_connection_draft(&mut self, draft: ConnectionDraft) {
        self.connection.operator = draft.operator;
        self.connection.custom_host = draft.custom_host;
        self.connection.custom_endpoints_manual = draft.manual;
        self.connection.custom_advanced_open = draft.advanced_open;
        self.set_custom_endpoints(&draft.endpoints);
    }

    /// Focus Step1 / Settings easy host field (clears Advanced field focus).
    pub fn focus_custom_host(&mut self) {
        let newly = !self.connection.custom_host_focus;
        self.connection.custom_host_focus = true;
        self.connection.custom_endpoint_focus = None;
        self.connection.home_focus = None;
        self.connection.field_select_all = newly;
    }

    /// Focus one Advanced endpoint field (clears easy-host focus).
    pub fn focus_custom_endpoint(&mut self, field: CustomEndpointField) {
        let newly = self.connection.custom_endpoint_focus != Some(field);
        self.connection.custom_endpoint_focus = Some(field);
        self.connection.custom_host_focus = false;
        self.connection.home_focus = None;
        self.connection.field_select_all = newly;
    }

    fn custom_endpoint_target_mut(&mut self, field: CustomEndpointField) -> &mut String {
        match field {
            CustomEndpointField::Auth => &mut self.connection.custom_auth_url,
            CustomEndpointField::World => &mut self.connection.custom_world_url,
            CustomEndpointField::Assets => &mut self.connection.custom_assets_url,
            CustomEndpointField::Relay => &mut self.connection.custom_zenoh_connect,
        }
    }

    /// Mark the active editable field as fully selected (replace on next edit · #362).
    pub fn select_all_focused_field(&mut self) -> bool {
        if self.connection_endpoint_edit_active()
            && (self.connection.custom_host_focus
                || self.connection.custom_endpoint_focus.is_some())
        {
            self.connection.field_select_all = true;
            return true;
        }
        if self.home_field_edit_allowed() && self.connection.home_focus.is_some() {
            self.connection.field_select_all = true;
            return true;
        }
        false
    }

    /// Focus an account / hub field. Select-all only on focus *transition* (#362).
    /// Re-clicking the same field clears selection so the next key appends.
    pub fn focus_home_field(&mut self, field: HomeField) {
        let same_field = self.connection.home_focus == Some(field)
            && !self.connection.custom_host_focus
            && self.connection.custom_endpoint_focus.is_none();
        self.connection.home_focus = Some(field);
        self.connection.custom_host_focus = false;
        self.connection.custom_endpoint_focus = None;
        self.connection.field_select_all = !same_field;
    }

    pub fn set_home_field_error(&mut self, field: HomeField, message: impl Into<String>) {
        self.connection.home_field_error = Some((field, message.into()));
    }

    pub fn clear_home_field_error(&mut self) {
        self.connection.home_field_error = None;
    }

    pub fn home_field_error_for(&self, field: HomeField) -> Option<&str> {
        self.connection
            .home_field_error
            .as_ref()
            .filter(|(f, _)| *f == field)
            .map(|(_, msg)| msg.as_str())
    }

    pub fn append_home_text(&mut self, text: &str) {
        let has_insert = text.chars().any(|ch| !ch.is_control());
        if self.connection_endpoint_edit_active() && self.connection.custom_host_focus {
            // Empty Commit must not wipe a select-all selection / exit individual mode.
            if !has_insert {
                return;
            }
            if self.connection.field_select_all {
                self.connection.custom_host.clear();
                self.connection.field_select_all = false;
            }
            for ch in text.chars() {
                if !ch.is_control()
                    && self.connection.custom_host.chars().count() < CUSTOM_ENDPOINT_FIELD_MAX
                {
                    self.connection.custom_host.push(ch);
                }
            }
            // Easy edit re-expands Advanced preview and exits individual mode (x0127).
            self.refresh_custom_endpoints_from_host();
            return;
        }
        if self.connection_endpoint_edit_active() {
            if let Some(field) = self.connection.custom_endpoint_focus {
                // Empty Commit must not flip individual mode.
                if !has_insert {
                    return;
                }
                let clear_first = self.connection.field_select_all;
                if clear_first {
                    self.connection.field_select_all = false;
                }
                {
                    let target = self.custom_endpoint_target_mut(field);
                    if clear_first {
                        target.clear();
                    }
                    for ch in text.chars() {
                        if !ch.is_control() && target.chars().count() < CUSTOM_ENDPOINT_FIELD_MAX {
                            target.push(ch);
                        }
                    }
                }
                self.connection.custom_endpoints_manual = true;
                self.connection.cleartext_remote_pending = None;
                return;
            }
        }
        if !self.home_field_edit_allowed() {
            return;
        }
        let Some(field) = self.connection.home_focus else {
            return;
        };
        // Birthday only accepts date digits/hyphens. Any other character in the
        // insert (typical of a lagged password Ctrl+V) rejects the whole write so
        // digits inside a password cannot appear in cleartext (#527 / related #362).
        // Checked before select-all clear so a rejected paste is side-effect free.
        // Limit: digit/hyphen-only secrets can still land; letters in a password are the
        // common case this blocks. IME preedit paint is separate and not a clipboard path.
        if matches!(field, HomeField::Birthday) && has_insert {
            let dirty = text
                .chars()
                .any(|ch| !ch.is_control() && !ch.is_ascii_digit() && ch != '-');
            if dirty {
                return;
            }
        }
        let target = match field {
            HomeField::Identifier => &mut self.connection.home_identifier,
            HomeField::Password => &mut self.connection.home_password,
            HomeField::PasswordConfirm => &mut self.connection.home_password_confirm,
            HomeField::Username => &mut self.connection.home_username,
            HomeField::Email => &mut self.connection.home_email,
            HomeField::Birthday => &mut self.connection.home_birthday,
            HomeField::SessionName => &mut self.room.home_session_name,
            HomeField::RoomId => &mut self.room.home_room_id,
            HomeField::KickSub => &mut self.room_kick_sub,
        };
        if self.connection.field_select_all && has_insert {
            target.clear();
            self.connection.field_select_all = false;
        }
        let max = match field {
            HomeField::SessionName => SESSION_NAME_MAX,
            HomeField::Birthday => 10,
            HomeField::RoomId | HomeField::KickSub => HOME_ACCOUNT_FIELD_MAX,
            _ => HOME_ACCOUNT_FIELD_MAX,
        };
        for ch in text.chars() {
            // Count Unicode scalars (same unit as desktop `.chars().take(SESSION_NAME_MAX)`).
            if !ch.is_control() && target.chars().count() < max {
                target.push(ch);
            }
        }
        if self
            .connection
            .home_field_error
            .as_ref()
            .is_some_and(|(f, _)| *f == field)
        {
            self.clear_home_field_error();
        }
    }

    pub fn home_backspace(&mut self) {
        if self.connection_endpoint_edit_active() && self.connection.custom_host_focus {
            let mut changed = false;
            if self.connection.field_select_all {
                self.connection.field_select_all = false;
                if !self.connection.custom_host.is_empty() {
                    self.connection.custom_host.clear();
                    changed = true;
                }
            } else if self.connection.custom_host.pop().is_some() {
                changed = true;
            }
            if changed {
                self.refresh_custom_endpoints_from_host();
            }
            return;
        }
        if self.connection_endpoint_edit_active() {
            if let Some(field) = self.connection.custom_endpoint_focus {
                let clear_all = self.connection.field_select_all;
                if clear_all {
                    self.connection.field_select_all = false;
                }
                let mut changed = false;
                {
                    let target = self.custom_endpoint_target_mut(field);
                    if clear_all {
                        if !target.is_empty() {
                            target.clear();
                            changed = true;
                        }
                    } else if target.pop().is_some() {
                        changed = true;
                    }
                }
                if changed {
                    self.connection.custom_endpoints_manual = true;
                    self.connection.cleartext_remote_pending = None;
                }
                return;
            }
        }
        if !self.home_field_edit_allowed() {
            return;
        }
        let Some(field) = self.connection.home_focus else {
            return;
        };
        let err_field = field;
        let target = match field {
            HomeField::Identifier => &mut self.connection.home_identifier,
            HomeField::Password => &mut self.connection.home_password,
            HomeField::PasswordConfirm => &mut self.connection.home_password_confirm,
            HomeField::Username => &mut self.connection.home_username,
            HomeField::Email => &mut self.connection.home_email,
            HomeField::Birthday => &mut self.connection.home_birthday,
            HomeField::SessionName => &mut self.room.home_session_name,
            HomeField::RoomId => &mut self.room.home_room_id,
            HomeField::KickSub => &mut self.room_kick_sub,
        };
        if self.connection.field_select_all {
            target.clear();
            self.connection.field_select_all = false;
        } else {
            target.pop();
        }
        if self
            .connection
            .home_field_error
            .as_ref()
            .is_some_and(|(f, _)| *f == err_field)
        {
            self.clear_home_field_error();
        }
    }

    /// x0105 / x0124: Kick control — in-room owner (catalog `role_hint`).
    /// XR (`home_session_actions_enabled=false`) still shows Kick; surface delegates HTTP.
    /// Catalog miss (Advanced ROOM_ID) leaves enablement to the server (`owner_only`).
    pub fn room_kick_ui_enabled(&self) -> bool {
        if self.connection.home_logged_in_as.is_none() || !self.room.worlds_in_room {
            return false;
        }
        match self
            .room
            .worlds_rooms
            .iter()
            .find(|(id, ..)| id == &self.room.home_room_id)
        {
            Some((_, _, role_hint, _)) => role_hint == "owner",
            None => true,
        }
    }

    /// Defense in depth for hub / create / RoomId (SystemUi still gates Settings tab).
    fn home_field_edit_allowed(&self) -> bool {
        let Some(field) = self.connection.home_focus else {
            return false;
        };
        if self.connection.home_logged_in_as.is_none() {
            return !matches!(
                field,
                HomeField::SessionName | HomeField::RoomId | HomeField::KickSub
            );
        }
        match field {
            HomeField::SessionName => self.room.home_create_open,
            // RoomId / KickSub: DashState cannot see tab; SystemUi gates the tab.
            HomeField::RoomId | HomeField::KickSub => !self.room.home_create_open,
            // Logged-in hub has no account fields.
            HomeField::Identifier
            | HomeField::Password
            | HomeField::PasswordConfirm
            | HomeField::Username
            | HomeField::Email
            | HomeField::Birthday => false,
        }
    }

    pub fn cycle_home_focus(&mut self) {
        if self.connection.home_logged_in_as.is_some() {
            if self.room.home_create_open {
                self.focus_home_field(HomeField::SessionName);
            }
            // Hub: no focus cycle (would walk invisible login fields).
            return;
        }
        let fields: &[HomeField] = match self.connection.home_mode {
            HomeMode::Login => &[HomeField::Identifier, HomeField::Password],
            HomeMode::Register => &[
                HomeField::Username,
                HomeField::Email,
                HomeField::Password,
                HomeField::PasswordConfirm,
                HomeField::Birthday,
            ],
        };
        let next = match self.connection.home_focus {
            None => fields.first().copied(),
            Some(cur) => {
                let i = fields.iter().position(|f| *f == cur).unwrap_or(0);
                Some(fields[(i + 1) % fields.len()])
            }
        };
        self.connection.home_focus = next;
        self.connection.custom_host_focus = false;
        self.connection.custom_endpoint_focus = None;
        // Tab into a field selects contents so typing replaces (#362).
        self.connection.field_select_all = next.is_some();
    }
}

impl DashState {
    /// x0148: store the viewer's age tier and drop an adult create-rating a minor cannot hold.
    pub fn apply_viewer_age_tier(&mut self, tier: AgeTier) {
        self.room.viewer_age_tier = tier;
        self.room.home_content_rating = self.room.home_content_rating.clamp_for(tier);
    }

    /// x0148: show the create-panel rating picker only to a signed-in adult.
    /// A minor sees no adult band (nothing to choose; room is created `all_ages`).
    pub fn content_rating_picker_visible(&self) -> bool {
        self.connection.home_logged_in_as.is_some() && self.room.viewer_age_tier.is_adult()
    }

    /// True while Join/Host has an active room session (Waiting / Live / KeyStale / Entering).
    pub fn session_shell_active(&self) -> bool {
        self.room.session_enter_active
            || self.room.worlds_in_room
            || self.room.worlds_waiting_host
            || self.room.worlds_key_stale
    }

    /// Open the enter modal (Create / Join / Host until first frame or Cancel).
    pub fn begin_session_enter(&mut self, title: &str) {
        self.room.session_enter_active = true;
        self.room.session_enter_close_dash_on_live = true;
        self.room.session_enter_progress = 0.05;
        self.set_session_enter_title(title);
        self.room.session_enter_logs.clear();
        self.room.session_enter_wait_since = None;
        self.room.session_enter_first_frame_at = None;
        self.room.session_enter_seen_manifest = false;
        self.room.session_enter_last_detail_at = None;
    }

    pub fn set_session_enter_progress(&mut self, progress: f32) {
        self.room.session_enter_progress = progress.clamp(0.0, 1.0);
    }

    /// Set enter-modal title; folds typographic punct so English chrome stays Tier1 MSDF (#330).
    pub fn set_session_enter_title(&mut self, title: impl AsRef<str>) {
        self.room.session_enter_title = fold_chrome_ascii_punct(title.as_ref());
    }

    /// Copy folded [`Self::session_enter_title`] into home/worlds status.
    ///
    /// Use when status **is** the progress title (begin enter / EnterProgress / Binding).
    /// After bus bind, prefer [`Self::set_enter_time_status`] for a distinct message and do
    /// **not** re-mirror on heartbeat title ticks (#330).
    pub fn mirror_session_enter_title_to_status(&mut self) {
        if self.room.session_enter_title.is_empty() {
            return;
        }
        self.connection.home_status = self.room.session_enter_title.clone();
        self.room.worlds_status = self.room.session_enter_title.clone();
    }

    /// Fold and set home/worlds status while the enter modal may still be up (#330).
    ///
    /// Distinct from the modal title (bus-bind / Manifest / Live transition). Survives
    /// heartbeat `set_session_enter_title` until the next explicit status write.
    pub fn set_enter_time_status(&mut self, status: impl AsRef<str>) {
        let s = fold_chrome_ascii_punct(status.as_ref());
        self.connection.home_status = s.clone();
        self.room.worlds_status = s;
    }

    pub fn push_session_enter_log(&mut self, line: impl AsRef<str>) {
        const MAX: usize = 14;
        let mut s = fold_chrome_ascii_punct(line.as_ref());
        if s.chars().count() > 110 {
            s = s.chars().take(107).collect::<String>() + "...";
        }
        if s.is_empty() {
            return;
        }
        self.room.session_enter_logs.push(s);
        if self.room.session_enter_logs.len() > MAX {
            let drop_n = self.room.session_enter_logs.len() - MAX;
            self.room.session_enter_logs.drain(0..drop_n);
        }
    }

    pub fn apply_session_enter_progress(&mut self, progress: f32, title: &str, log: &str) {
        if !self.room.session_enter_active {
            self.begin_session_enter(title);
        } else if !title.is_empty() {
            self.set_session_enter_title(title);
        }
        self.set_session_enter_progress(progress);
        if !log.is_empty() {
            self.push_session_enter_log(log);
        }
    }

    /// Mark post-join wait (bus bound; listening for Manifest then Frame).
    pub fn mark_session_enter_bus_bound(&mut self) {
        let now = std::time::Instant::now();
        self.room.session_enter_wait_since = Some(now);
        self.room.session_enter_first_frame_at = None;
        self.room.session_enter_seen_manifest = false;
        self.room.session_enter_last_detail_at = Some(now);
        self.apply_session_enter_progress(
            0.90,
            "Waiting for host publish...",
            "Room bus bound - listening for Manifest then Frame",
        );
    }

    pub fn end_session_enter(&mut self) {
        self.room.session_enter_active = false;
        self.room.session_enter_close_dash_on_live = false;
        self.room.session_enter_progress = 0.0;
        self.room.session_enter_title.clear();
        self.room.session_enter_logs.clear();
        self.room.session_enter_wait_since = None;
        self.room.session_enter_first_frame_at = None;
        self.room.session_enter_seen_manifest = false;
        self.room.session_enter_last_detail_at = None;
    }

    /// Live session allows Inventory (x007f). Waiting / KeyStale / Entering stay blocked.
    pub fn inventory_live_allowed(&self) -> bool {
        self.room.worlds_in_room
            && !self.room.worlds_waiting_host
            && !self.room.worlds_key_stale
            && !self.room.session_enter_active
    }

    /// Inventory blocked outside Live while a session shell is active.
    /// Desktop: local `worlds_*`. XR: Desktop-authored flags via `*_peer`.
    pub fn inventory_blocked(&self) -> bool {
        if self.room.home_session_actions_enabled {
            self.session_shell_active() && !self.inventory_live_allowed()
        } else {
            self.room.in_session_peer && !self.room.inventory_live_peer
        }
    }

    /// Room tab allowed while in a room session (Waiting / Live / KeyStale / Entering - x00b6).
    /// Desktop: local `worlds_*`. XR: Desktop-authored `in_session` via `in_session_peer`.
    pub fn room_tab_allowed(&self) -> bool {
        if self.room.home_session_actions_enabled {
            self.session_shell_active()
        } else {
            self.room.in_session_peer
        }
    }

    /// Live session gate for Save Changes (x00b7).
    /// Same Live gate as Inventory: Desktop `inventory_live_allowed`, XR `inventory_live_peer`
    /// (Waiting / KeyStale / Entering are not Live on either surface).
    pub fn room_save_live(&self) -> bool {
        if self.room.home_session_actions_enabled {
            self.inventory_live_allowed()
        } else {
            self.room.inventory_live_peer
        }
    }

    /// True while a Save put is in flight (`saving*` prefix; hit debounce - x00b7).
    /// Narrower than paint progress: bind-wait statuses are progress-colored but not busy.
    pub fn room_save_busy(&self) -> bool {
        self.room_save_status.starts_with("saving")
    }

    /// Soft-armed Save appearance: Live + host/owner soft gate + not busy.
    /// Final auth: host Dual (`sub == scene.owner_sub` or host-role), then world
    /// Save via compute host (`active_host ∩ scene_writer`).
    pub fn room_save_soft_enabled(&self) -> bool {
        self.room_save_live() && self.room_save_enabled && !self.room_save_busy()
    }

    /// Whether Save Changes registers a hit target (#329).
    /// Live + not busy: soft-disabled guests can click for a reason; not-Live stays non-hit.
    pub fn room_save_hit_enabled(&self) -> bool {
        self.room_save_live() && !self.room_save_busy()
    }

    /// Value written to SharedDashLogic.in_session for Desktop↔XR chrome sync.
    pub fn in_session_for_store(&self) -> bool {
        dash_in_session_for_store(self)
    }

    /// Center page-body panel (Settings / Home / Exit). Same geometry as `rebuild` center.
    pub fn settings_panel_rect(&self) -> Rect {
        page_body_rect(self)
    }

    /// Settings right-pane content board (excludes the left category rail).
    pub fn settings_content_rect(&self) -> Rect {
        super::metrics::settings_split_rects(self.settings_panel_rect()).1
    }

    /// Max Settings scroll for current canvas / bottom-tab chrome.
    pub fn settings_max_scroll(&self) -> f32 {
        let panel_h = self.settings_content_rect().h;
        (settings_content_height(self) - panel_h).max(0.0)
    }

    /// Clamp `settings_scroll` after resize / content-height changes.
    pub fn clamp_settings_scroll(&mut self) {
        let max = self.settings_max_scroll();
        self.settings_scroll = self.settings_scroll.clamp(0.0, max);
    }

    /// `delta_y` > 0 scrolls content up (reveal lower widgets). Clamped.
    pub fn scroll_settings_by(&mut self, delta_y: f32) {
        self.clamp_settings_scroll();
        let max = self.settings_max_scroll();
        self.settings_scroll = (self.settings_scroll + delta_y).clamp(0.0, max);
    }

    /// Current Settings scrollbar geometry, if content overflows.
    pub(crate) fn settings_scrollbar_geom(&self) -> Option<super::metrics::SettingsScrollbarGeom> {
        let panel = self.settings_content_rect();
        super::metrics::settings_scrollbar_geom(
            panel,
            settings_content_height(self),
            self.settings_scroll,
        )
    }

    /// Begin a scrollbar drag. Thumb keeps the press offset; track jumps so the
    /// pointer sits on the thumb center. Returns `false` when there is no bar
    /// or the thumb cannot travel.
    pub(crate) fn begin_settings_scrollbar_drag(&mut self, py: f32, on_thumb: bool) -> bool {
        let Some(geom) = self.settings_scrollbar_geom() else {
            self.settings_scroll_drag = None;
            return false;
        };
        if geom.travel <= 0.0 {
            self.settings_scroll_drag = None;
            return false;
        }
        let grab = if on_thumb {
            (py - geom.thumb.y).clamp(0.0, geom.thumb.h)
        } else {
            geom.thumb.h * 0.5
        };
        self.settings_scroll_drag = Some(grab);
        self.apply_settings_scrollbar_pointer(py);
        true
    }

    /// Update `settings_scroll` from pointer Y while a drag is active.
    /// Returns `true` when scroll changed.
    pub(crate) fn apply_settings_scrollbar_pointer(&mut self, py: f32) -> bool {
        let Some(grab) = self.settings_scroll_drag else {
            return false;
        };
        let Some(geom) = self.settings_scrollbar_geom() else {
            self.settings_scroll_drag = None;
            return false;
        };
        let Some(next) = super::metrics::settings_scroll_from_pointer_y(&geom, py, grab) else {
            // Degenerate track: drop the grab so we do not eat other hits.
            self.settings_scroll_drag = None;
            return false;
        };
        if (next - self.settings_scroll).abs() < 0.01 {
            return false;
        }
        self.settings_scroll = next.clamp(0.0, geom.max_scroll);
        true
    }

    /// End scrollbar drag (pointer up / dash close / leave Settings).
    pub(crate) fn clear_settings_scrollbar_drag(&mut self) {
        self.settings_scroll_drag = None;
    }

    /// Organizing body panel (MainHub tabs + status reserved above `body_y`).
    pub fn organizing_body_rect(&self) -> Rect {
        let content = self.worlds_participation_content_rect();
        let body_y = content.y + Self::WORLDS_HUB_CHROME_H;
        let body_h = (content.h - Self::WORLDS_HUB_CHROME_H).max(80.0);
        Rect::new(content.x, body_y, content.w, body_h)
    }

    pub fn organizing_max_scroll(&self) -> f32 {
        let body_h = self.organizing_body_rect().h;
        (organizing_content_height(self) - body_h).max(0.0)
    }

    pub fn clamp_organizing_scroll(&mut self) {
        let max = self.organizing_max_scroll();
        self.organizing_scroll = self.organizing_scroll.clamp(0.0, max);
    }

    /// `delta_y` > 0 scrolls Organizing content up (reveal Host / Create). Clamped.
    pub fn scroll_organizing_by(&mut self, delta_y: f32) {
        self.clamp_organizing_scroll();
        let max = self.organizing_max_scroll();
        self.organizing_scroll = (self.organizing_scroll + delta_y).clamp(0.0, max);
    }

    /// Current Organizing scrollbar geometry, if content overflows.
    pub(crate) fn organizing_scrollbar_geom(
        &self,
    ) -> Option<super::metrics::SettingsScrollbarGeom> {
        let body = self.organizing_body_rect();
        super::metrics::settings_scrollbar_geom(
            body,
            organizing_content_height(self),
            self.organizing_scroll,
        )
    }

    /// Begin an Organizing scrollbar drag. Thumb keeps the press offset; track jumps so the
    /// pointer sits on the thumb center. Returns `false` when there is no bar or no travel.
    pub(crate) fn begin_organizing_scrollbar_drag(&mut self, py: f32, on_thumb: bool) -> bool {
        let Some(geom) = self.organizing_scrollbar_geom() else {
            self.organizing_scroll_drag = None;
            return false;
        };
        if geom.travel <= 0.0 {
            self.organizing_scroll_drag = None;
            return false;
        }
        let grab = if on_thumb {
            (py - geom.thumb.y).clamp(0.0, geom.thumb.h)
        } else {
            geom.thumb.h * 0.5
        };
        self.organizing_scroll_drag = Some(grab);
        self.apply_organizing_scrollbar_pointer(py);
        true
    }

    /// Update `organizing_scroll` from pointer Y while a drag is active.
    /// Returns `true` when scroll changed.
    pub(crate) fn apply_organizing_scrollbar_pointer(&mut self, py: f32) -> bool {
        let Some(grab) = self.organizing_scroll_drag else {
            return false;
        };
        let Some(geom) = self.organizing_scrollbar_geom() else {
            self.organizing_scroll_drag = None;
            return false;
        };
        let Some(next) = super::metrics::settings_scroll_from_pointer_y(&geom, py, grab) else {
            self.organizing_scroll_drag = None;
            return false;
        };
        if (next - self.organizing_scroll).abs() < 0.01 {
            return false;
        }
        self.organizing_scroll = next.clamp(0.0, geom.max_scroll);
        true
    }

    /// End Organizing scrollbar drag (pointer up / dash close / leave Organizing).
    pub(crate) fn clear_organizing_scrollbar_drag(&mut self) {
        self.organizing_scroll_drag = None;
    }

    /// How many Participation rows fit in `list_h` (matches `build_main_hub_participation_view`).
    pub fn worlds_catalog_visible_rows(list_h: f32) -> usize {
        const ROW_H: f32 = 36.0;
        const GAP: f32 = 4.0;
        (((list_h - 16.0) / (ROW_H + GAP)).floor() as usize).clamp(1, 8)
    }

    pub fn worlds_catalog_max_scroll(&self, list_h: f32) -> usize {
        let visible = Self::worlds_catalog_visible_rows(list_h);
        self.room.worlds_rooms.len().saturating_sub(visible)
    }

    /// Friends stub + Public header height above the catalog list (single source for layout/scroll).
    pub const WORLDS_CATALOG_HEADER_H: f32 = 24.0 + 40.0 + 28.0; // title + friends + public header
    /// Gap above Join + Join button height (bottom pane pad is [`HOME_PANE_PAD`], not here).
    pub const WORLDS_CATALOG_JOIN_RESERVE: f32 = 8.0 + 36.0;
    /// MainHub chrome above Participation body: status + tabs + gap (matches `build_main_hub_view_inner`).
    pub const WORLDS_HUB_CHROME_H: f32 = 80.0;
    /// Narrow MainHub logout strip when the left rail is collapsed.
    pub const WORLDS_NARROW_LOGOUT_STRIP_H: f32 = 36.0;

    /// Participation content box inside the main board (split + [`HOME_PANE_PAD`]).
    fn worlds_participation_content_rect(&self) -> Rect {
        let panel = self.settings_panel_rect();
        let (split, _, main) = home_split_rects(panel);
        let pad = HOME_PANE_PAD;
        let mut y = main.y + pad;
        let mut h = (main.h - pad * 2.0).max(80.0);
        if !split && self.connection.home_logged_in_as.is_some() {
            y += Self::WORLDS_NARROW_LOGOUT_STRIP_H;
            h = (h - Self::WORLDS_NARROW_LOGOUT_STRIP_H).max(80.0);
        }
        Rect::new(main.x + pad, y, (main.w - pad * 2.0).max(1.0), h)
    }

    /// Participation catalog list height (same offsets as `build_main_hub_participation_view`).
    pub fn worlds_catalog_list_h(&self) -> f32 {
        let content = self.worlds_participation_content_rect();
        let body_h = (content.h - Self::WORLDS_HUB_CHROME_H).max(80.0);
        (body_h - Self::WORLDS_CATALOG_HEADER_H - Self::WORLDS_CATALOG_JOIN_RESERVE).max(72.0)
    }

    pub fn worlds_catalog_list_rect(&self) -> Rect {
        let content = self.worlds_participation_content_rect();
        let body_y = content.y + Self::WORLDS_HUB_CHROME_H;
        let list_y = body_y + Self::WORLDS_CATALOG_HEADER_H;
        Rect::new(content.x, list_y, content.w, self.worlds_catalog_list_h())
    }

    /// Organizing "My worlds" window size (matches `MAIN_MY_WORLD_ROW_IDS`).
    pub const WORLDS_ORGANIZING_VISIBLE_ROWS: usize = 8;

    pub fn worlds_organizing_max_scroll(&self) -> usize {
        self.room
            .worlds_rooms
            .len()
            .saturating_sub(Self::WORLDS_ORGANIZING_VISIBLE_ROWS)
    }

    /// Active catalog max scroll for the current MainHub tab.
    pub fn worlds_active_catalog_max_scroll(&self) -> usize {
        if self.main_hub_tab == MainHubTab::Organizing && self.server_operator {
            self.worlds_organizing_max_scroll()
        } else {
            self.worlds_catalog_max_scroll(self.worlds_catalog_list_h())
        }
    }

    pub fn clamp_worlds_catalog_scroll(&mut self) {
        let max = self.worlds_active_catalog_max_scroll();
        if self.room.worlds_catalog_scroll > max {
            self.room.worlds_catalog_scroll = max;
        }
    }

    /// Scroll catalog by room rows (`delta_rows` > 0 -> later rooms).
    pub fn scroll_worlds_catalog_by(&mut self, delta_rows: i32) {
        let max = self.worlds_active_catalog_max_scroll() as i32;
        let next = (self.room.worlds_catalog_scroll as i32 + delta_rows).clamp(0, max);
        self.room.worlds_catalog_scroll = next as usize;
    }

    /// Accumulate wheel/trackpad pixels; step one row per ~40px.
    pub fn scroll_worlds_catalog_pixels(&mut self, delta_y: f32) -> bool {
        const STEP_PX: f32 = 40.0;
        self.room.worlds_catalog_scroll_accum += delta_y;
        let mut stepped = false;
        while self.room.worlds_catalog_scroll_accum >= STEP_PX {
            self.room.worlds_catalog_scroll_accum -= STEP_PX;
            let before = self.room.worlds_catalog_scroll;
            self.scroll_worlds_catalog_by(1);
            stepped |= self.room.worlds_catalog_scroll != before;
            if self.room.worlds_catalog_scroll == before {
                self.room.worlds_catalog_scroll_accum = 0.0;
                break;
            }
        }
        while self.room.worlds_catalog_scroll_accum <= -STEP_PX {
            self.room.worlds_catalog_scroll_accum += STEP_PX;
            let before = self.room.worlds_catalog_scroll;
            self.scroll_worlds_catalog_by(-1);
            stepped |= self.room.worlds_catalog_scroll != before;
            if self.room.worlds_catalog_scroll == before {
                self.room.worlds_catalog_scroll_accum = 0.0;
                break;
            }
        }
        stepped
    }
}

/// Map Settings Laser ± WidgetIds to `(param, direction)`.
pub fn laser_float_nudge(id: WidgetId) -> Option<(LaserFloatParam, i8)> {
    match id {
        WidgetId::LaserSmoothDec => Some((LaserFloatParam::SmoothSpeed, -1)),
        WidgetId::LaserSmoothInc => Some((LaserFloatParam::SmoothSpeed, 1)),
        WidgetId::LaserModStartDec => Some((LaserFloatParam::ModulateStartAngle, -1)),
        WidgetId::LaserModStartInc => Some((LaserFloatParam::ModulateStartAngle, 1)),
        WidgetId::LaserModEndDec => Some((LaserFloatParam::ModulateEndAngle, -1)),
        WidgetId::LaserModEndInc => Some((LaserFloatParam::ModulateEndAngle, 1)),
        WidgetId::LaserModExpDec => Some((LaserFloatParam::ModulateExponent, -1)),
        WidgetId::LaserModExpInc => Some((LaserFloatParam::ModulateExponent, 1)),
        WidgetId::LaserModMulDec => Some((LaserFloatParam::ModulateSpeedMultiplier, -1)),
        WidgetId::LaserModMulInc => Some((LaserFloatParam::ModulateSpeedMultiplier, 1)),
        WidgetId::LaserStickDec => Some((LaserFloatParam::Stickiness, -1)),
        WidgetId::LaserStickInc => Some((LaserFloatParam::Stickiness, 1)),
        WidgetId::LaserPrimaryMinDec => Some((LaserFloatParam::ShowPrimaryMin, -1)),
        WidgetId::LaserPrimaryMinInc => Some((LaserFloatParam::ShowPrimaryMin, 1)),
        _ => None,
    }
}
pub fn access_widget(level: AccessLevel) -> WidgetId {
    match level {
        AccessLevel::Private => WidgetId::HomeAccessPrivate,
        AccessLevel::Lan => WidgetId::HomeAccessLan,
        AccessLevel::Friends => WidgetId::HomeAccessFriends,
        AccessLevel::FriendsPlus => WidgetId::HomeAccessFriendsPlus,
        AccessLevel::Followers => WidgetId::HomeAccessFollowers,
        AccessLevel::FollowersPlus => WidgetId::HomeAccessFollowersPlus,
        AccessLevel::Public => WidgetId::HomeAccessPublic,
    }
}

pub fn access_level_from_widget(id: WidgetId) -> Option<AccessLevel> {
    AccessLevel::ALL
        .into_iter()
        .find(|level| access_widget(*level) == id)
}

/// x0148: Home create-panel widget for each room `content_rating` band.
pub fn rating_widget(rating: ContentRating) -> WidgetId {
    match rating {
        ContentRating::AllAges => WidgetId::HomeRatingAllAges,
        ContentRating::AdultSocial => WidgetId::HomeRatingAdultSocial,
        ContentRating::Nsfw => WidgetId::HomeRatingNsfw,
    }
}

pub fn rating_from_widget(id: WidgetId) -> Option<ContentRating> {
    ContentRating::ALL
        .into_iter()
        .find(|rating| rating_widget(*rating) == id)
}
