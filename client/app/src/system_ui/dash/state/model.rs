//! Core Dash state structs (`ConnectionEdit`, `RoomSession`, `DashState`) and defaults.

use super::super::super::layout::WidgetId;
use super::connection_status::ConnectionStatusState;
use super::inventory_vcs::InventoryVcsState;
use super::navigation::{
    CustomEndpointField, DashTab, HomeField, HomeMode, MainHubTab, OnboardingShell, RoomSubTab,
    SettingsCategory,
};
use crate::api::auth::AffiliationState;
use crate::prefs::access_level::AccessLevel;
use crate::prefs::content_rating::{AgeTier, ContentRating};
use crate::prefs::operator::{
    expand_custom, ConnectionProfile, Endpoints, GatewayLocale, OperatorKind, CUSTOM_DEFAULT_HOST,
};
use crate::spatial_lens::InteractionLaserConfig;
use crate::system_ui::voice_ui::VoiceView;
use crate::turn::{TurnSettings, DEFAULT_SMOOTH_TURN_DEG_PER_SEC, DEFAULT_SNAP_DEGREES};

/// One unconfirmed remote-cleartext Connect / Apply, bound to the screen it was shown on
/// (see [`DashState::block_unconfirmed_cleartext_remote`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleartextRemotePending {
    pub(super) shell: OnboardingShell,
    pub(super) tab: DashTab,
    pub(super) endpoints: Endpoints,
}

/// Saved focus state captured when opening the pre-auth display preferences panel so
/// closing it restores the exact prior screen and keyboard focus (s-987).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GatewayPrefsReturnFocus {
    pub home_focus: Option<HomeField>,
    pub auth_control_focus: Option<WidgetId>,
    pub custom_host_focus: bool,
    pub custom_endpoint_focus: Option<CustomEndpointField>,
    pub field_select_all: bool,
}

/// Connection selection captured before a Settings Use press (see
/// [`DashState::connection_draft`]).
#[derive(Clone, Debug)]
pub struct ConnectionDraft {
    pub(super) operator: OperatorKind,
    pub(super) custom_host: String,
    pub(super) manual: bool,
    pub(super) direct_open: bool,
    pub(super) advanced_open: bool,
    pub(super) endpoints: Endpoints,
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
    /// Minimal operator affiliation fetched from `GET /api/v1/auth/me` (s-964).
    /// Cleared immediately on sign-out / operator switch; synced via `SharedDashLogic`.
    pub home_affiliation: AffiliationState,
    /// Fenced connection & s-966 operator verification status for the selected target (s-993).
    pub connection_status: ConnectionStatusState,
    /// Onboarding / main-hub shell (Step1-3).
    pub shell: OnboardingShell,
    /// Step1 secondary connection picker open (s-976: false shows Welcome when no profiles exist).
    pub step1_picker_open: bool,
    /// Connection draft captured when opening the Step1 picker from Welcome (restored on Back).
    /// Surface-local; never mirrored via SharedDashLogic.
    pub step1_welcome_draft: Option<ConnectionDraft>,
    pub operator: OperatorKind,
    pub custom_host: String,
    /// Focus for Step1 easy host / Auth URL field.
    pub custom_host_focus: bool,
    /// Step1 Direct connect section expanded (s-977 progressive disclosure).
    pub custom_direct_open: bool,
    /// Step1 Direct connect Advanced panel open (x0127).
    pub custom_advanced_open: bool,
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
            home_affiliation: AffiliationState::Pending,
            connection_status: ConnectionStatusState::default(),
            shell: OnboardingShell::Step1Operator,
            step1_picker_open: false,
            step1_welcome_draft: None,
            operator: OperatorKind::Official,
            custom_host: CUSTOM_DEFAULT_HOST.into(),
            custom_host_focus: false,
            custom_direct_open: false,
            custom_advanced_open: false,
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
    /// Worlds catalog rows (x007c / s-991).
    pub worlds_rooms: Vec<crate::system_ui::WorldsCatalogRow>,
    /// Ready catalog thumbnail atlas UVs keyed by `room_id -> (thumbnail_uri, [u0, v0, u1, v1])` (s-992).
    /// Cleared immediately on catalog clear, logout, or operator switch.
    pub worlds_thumbnail_uvs: std::collections::HashMap<String, (String, [f32; 4])>,
    /// Selected catalog room_id (stable across Refresh reorder).
    pub worlds_selected: Option<String>,
    pub worlds_mine_only: bool,
    /// Participation catalog: first visible room index (windowed list).
    pub worlds_catalog_scroll: usize,
    /// Trackpad/wheel pixel accumulator before stepping one catalog row.
    pub worlds_catalog_scroll_accum: f32,
    pub worlds_status: String,
    /// Explicit fetch lifecycle for the Worlds catalog (s-989).
    pub worlds_catalog_state: crate::system_ui::WorldsCatalogState,
    /// Verified last-entered `room_id` present in the current catalog for the confirmed
    /// `(operator_id, user_id)` boundary (s-990). Cleared on sign-out / switch / catalog miss.
    pub home_resume_room: Option<String>,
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
    /// s-1115: cached federated exhibits from site A's `GET /api/v1/federation/exhibits`.
    /// Kept strictly separate from `worlds_rooms` (never mixed into the local room catalog).
    pub federated_exhibits: Vec<crate::api::federation::FederatedExhibit>,
    /// s-1115: when set, MainHub shows the "ここから先は相手の運営です" confirmation modal
    /// before switching endpoints via `ApplyOperatorEndpoints`.
    pub federation_visit_confirm: Option<crate::api::federation::FederatedExhibit>,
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
            worlds_thumbnail_uvs: std::collections::HashMap::new(),
            worlds_selected: None,
            worlds_mine_only: false,
            worlds_catalog_scroll: 0,
            worlds_catalog_scroll_accum: 0.0,
            worlds_status: String::new(),
            worlds_catalog_state: crate::system_ui::WorldsCatalogState::Idle,
            home_resume_room: None,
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
            federated_exhibits: Vec::new(),
            federation_visit_confirm: None,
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
    /// Surface-local layout density (`Density::Compact` on Desktop, `Density::Vr` on XR; s-994).
    /// Never synced via [`SharedDashLogic`].
    pub density: alchemy_ui_core::Density,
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
    /// Reduce motion / skip sequential animations (pre-auth preferences & Settings · s-987).
    pub reduced_motion: bool,
    /// Lightweight display mode for constrained GPUs (pre-auth preferences & Settings · s-987).
    pub lightweight_display: bool,
    /// Show diagnostic FPS readout in top-bar HUD (default false · s-987).
    pub show_fps_hud: bool,
    /// Selected Gateway UI language (persisted locally · synced via SharedDashLogic · s-988).
    pub locale: GatewayLocale,
    /// Pre-auth display preferences panel open (surface-local modal · s-987).
    pub gateway_prefs_open: bool,
    /// Saved focus snapshot restored when closing the pre-auth preferences panel (s-987).
    pub gateway_prefs_return_focus: Option<GatewayPrefsReturnFocus>,
    /// Active keyboard focus inside the pre-auth preferences panel (s-987).
    pub gateway_prefs_focus: Option<WidgetId>,
    /// Inventory Drive rows (x006d); filled by surface after refresh.
    pub inventory_nodes: Vec<(String, String, String)>, // node_id, kind, name
    pub inventory_selected: Option<usize>,
    /// One-shot take-out target (XR peer / lag); not mirrored.
    /// Consumed at InventoryTakeOut entry (discarded on busy/blocked - XR re-fires).
    pub inventory_take_out_override: Option<(String, String)>,
    /// Peer/Context Save PutBack correlation; consumed on put_back mirror publish (x00ce).
    pub inventory_put_back_correlation: Option<u64>,
    /// Spatial VCS UI state (promoted repos, branch/message, status, XR override; s-1105).
    pub inventory_vcs: InventoryVcsState,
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
    /// Narrow Settings (<640dp): true when viewing a category detail with a Back header (s-979).
    pub settings_narrow_detail: bool,
    /// Settings body scroll offset (px); content above bottom tabs is clipped.
    pub settings_scroll: f32,
    /// Grab offset from scrollbar thumb top while dragging (`None` = idle).
    pub settings_scroll_drag: Option<f32>,
    /// Shared page-body scroll offset for Room / Inventory / Home / Report / ToS (s-979).
    pub page_scroll: f32,
    /// Grab offset from shared page-body scrollbar thumb top while dragging (s-979).
    pub page_scroll_drag: Option<f32>,
    /// MainHub Organizing body scroll offset (px); same continuous model as Settings.
    pub organizing_scroll: f32,
    /// Grab offset from Organizing scrollbar thumb top while dragging (`None` = idle).
    pub organizing_scroll_drag: Option<f32>,
    /// Step1 connection picker body scroll offset (px; s-977).
    pub step1_scroll: f32,
    /// Grab offset from Step1 picker scrollbar thumb top while dragging (`None` = idle).
    pub step1_scroll_drag: Option<f32>,
    /// Signed-out Auth form body scroll offset (px; s-978).
    pub auth_scroll: f32,
    /// Grab offset from Auth form scrollbar thumb top while dragging (`None` = idle).
    pub auth_scroll_drag: Option<f32>,
    /// Keyboard focus on a non-text Auth control (checkbox, submit, mode tab, back, reset; s-978).
    /// Mutually exclusive with `connection.home_focus` when navigating Auth via keyboard.
    pub auth_control_focus: Option<WidgetId>,
    /// Keyboard focus on ToS re-consent dialog buttons (`TosReconsentAgree` / `TosReconsentClose`; s-978).
    pub tos_control_focus: Option<WidgetId>,
    /// Read-only snapshot for Room → AI sub-tab (s-998; omitted from standard builds).
    #[cfg(feature = "ai-experimental")]
    pub ai_summary: crate::ai_consent::AiUiSummary,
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
            density: alchemy_ui_core::Density::Compact,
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
            reduced_motion: false,
            lightweight_display: false,
            show_fps_hud: false,
            locale: GatewayLocale::default(),
            gateway_prefs_open: false,
            gateway_prefs_return_focus: None,
            gateway_prefs_focus: None,
            inventory_nodes: Vec::new(),
            inventory_selected: None,
            inventory_take_out_override: None,
            inventory_put_back_correlation: None,
            inventory_vcs: InventoryVcsState::default(),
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
            settings_narrow_detail: false,
            settings_scroll: 0.0,
            settings_scroll_drag: None,
            page_scroll: 0.0,
            page_scroll_drag: None,
            organizing_scroll: 0.0,
            organizing_scroll_drag: None,
            step1_scroll: 0.0,
            step1_scroll_drag: None,
            auth_scroll: 0.0,
            auth_scroll_drag: None,
            auth_control_focus: None,
            tos_control_focus: None,
            #[cfg(feature = "ai-experimental")]
            ai_summary: crate::ai_consent::AiUiSummary::default(),
        }
    }
}
