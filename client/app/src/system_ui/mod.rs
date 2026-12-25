//! system_ui - personal DashRoot (x000f + x0018 Home + x0037 create).
//!
//! Guarantees: ESC/Menu toggle (via surface), hit-tested chrome, Exit Pinned Facet,
//! onboarding shell (Step1 operator -> Step2 auth -> Main hub), Home account /
//! create-world form (Desktop text input), Button hover/press color, client exit /
//! auth / start-session action plumbing, Settings defaults (read-only).
//! Dash is personal - never published on Room `frame`.
//! x0053: logical [`SharedDashLogic`] is SharedState-owned; hover / password /
//! canvas stay per-surface. Chrome/form push are field-split with chrome CAS;
//! `PresentationGate` is SoT for hotswitch auto/suppressed.
//! Hierarchy virtual lens (x0094) mounts in Settings from Epoch `euler_order`.
//! x00f8 S3: paint via [`paint`] + [`dash_panel`] -> SpatialLensGpu (no CPU Canvas).
//! x00fa F3: Desktop IME Preedit/Commit receive hook (`ime_preedit`; underline paint → later).
//! s-1120: Dash chrome / enter / page / popup run through `dash/uix_layer` (`DashLayer`) +
//! `dash/uix_pages` (`DashUixPages` / local `SceneStore` + `world_ui::UixEngine`).
//! x0101: official virtual keyboard docks on Dash and feeds Active Focus text sink.
//! x0102: XR KB → SharedState ImeBridge (OS IME); preedit + candidate strip paint.
//! P0-1: secret fields ([`HomeField::is_secret`]) bypass IME / SendInput and write via
//! [`Self::on_text_input`]; Desktop SendInput is gated by foreground HWND match.
//! Non-guarantees: OpenXR types inside this module, user Facet rearrange, Vault layout
//! persist, WorldRoot, auth/world HTTP (surface modules), final UI art,
//! Uber-SDF Spatial Lens panels, Federation directory / friends active-session list (future);
//! IME preedit underline / caret rect polish; user-authored KB mount (Fc/U2);
//! macOS/Linux XR IME / TSF-only parity.

pub mod catalog_thumbnails;
mod click;
mod connection;
mod dash;
pub mod dash_panel;
mod dash_sync;
pub mod facet;
mod focus;
mod ime;
mod inventory_peer;
mod keyboard_sink;
mod layout;
mod overlay_ime;
pub mod paint;
mod pointer;
mod pull;
mod rebuild;
mod report_ui;
mod scroll_input;
mod text_input;
pub mod voice_ui;
mod worlds_peer;

/// Minimum spacing between voice-state re-reads in [`SystemUi::pull_voice`].
const VOICE_PULL_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

pub(crate) use dash::welcome_layout_rects;
#[allow(unused_imports)] // public re-export; store.logic type for callers
pub use dash::SharedDashLogic;
#[allow(unused_imports)] // public re-export (ConnectionEdit / RoomSession · P2-1)
pub use dash::{
    access_level_from_widget, fresh_create_room_id, is_replaceable_home_status, rating_from_widget,
    ConnectionEdit, ConnectionPhase, ConnectionStatusState, CustomEndpointField, DashState,
    DashTab, HomeField, HomeMode, MainHubTab, OnboardingShell, OperatorVerificationStatus,
    RoomSession, RoomSubTab, SettingsCategory, SharedDashStore, DEFAULT_SESSION_NAME,
    HOST_CONNECTION_LOST_MSG, INTENT_BIND_PENDING_STATUS, SESSION_NAME_MAX,
};
#[allow(unused_imports)] // re-export for surfaces / tests
pub use dash_panel::{DashHudKey, DashPackKey, DashPanelPack};
pub use inventory_peer::{
    rematch_inventory_selection, rematch_scene_selection, InventoryMirror, InventoryPeerRequest,
};
pub use layout::{Color, Rect, WidgetId};
pub use report_ui::ReportOp;
pub use voice_ui::VoiceUiOp;
pub use worlds_peer::{
    rematch_worlds_selection, WorldsCatalogRow, WorldsCatalogState, WorldsMirror, WorldsPeerRequest,
};

use std::sync::Mutex;

use crate::ime_candidates::{build_candidates_view, CandidatesState};
use crate::prefs::content_rating::ContentRating;
use crate::prefs::operator::OperatorKind;
use crate::scene::SharedState;
use crate::surface::{ImeKeyInject, ImeSnapshot};
use crate::virtual_keyboard::{
    apply_keyboard_hover_colors, build_keyboard_view, KeyboardEvent, PaintDirty, PressResult,
    VirtualKeyboardState,
};
use dash::{
    build_chrome_hud_view, build_chrome_view, build_page_view, page_overlay_kind, DashLayer,
    PageOverlayKind,
};
use paint::AdaptedLayout;

/// Owns dash state + retained UIX chrome/page paint (GPU paint lives in SpatialLensGpu).
pub struct SystemUi {
    pub state: DashState,
    /// Static chrome (± enter modal) UIX layer (s-1120).
    chrome_view: DashLayer,
    /// Dynamic top-bar HUD overlay (clock, FPS, voice input meter — #574).
    /// Rebuilt independently from static chrome / page so 1–10 Hz ticks never invalidate
    /// the retained surface cache or re-upload page prims.
    hud_view: DashLayer,
    /// Chrome popups (mic-mode menu, …) packed **after** page so the center board cannot occlude them.
    popup_view: DashLayer,
    /// Single page-body overlay (Settings / Home / Exit / Worlds / Inventory / Room / Onboarding / Modals).
    page_view: DashLayer,
    /// Kind currently baked into `page_view` (None when cleared).
    page_view_kind: Option<PageOverlayKind>,
    /// Local `world_ui` UIX host for all Dash pages, chrome, and popups (s-1119 / s-1120).
    uix_pages: dash::DashUixPages,
    /// Official virtual keyboard board paint (non-Dash overlay · x0101). Empty when hidden.
    keyboard_view: AdaptedLayout,
    pub(crate) keyboard: VirtualKeyboardState,
    /// XR OS IME candidate strip paint (x0102). Empty when no candidates.
    candidates_view: AdaptedLayout,
    pub(crate) candidates: CandidatesState,
    /// XR-only: show official KB board while a text field has focus.
    /// Desktop keeps `false` (OS/IME owns typing).
    pub vr_keyboard_enabled: bool,
    /// Bumped only when `build_page_view` runs (x00fb S2 / x00fc).
    #[cfg_attr(not(test), allow(dead_code))]
    page_view_epoch: u64,
    /// Bumped whenever `build_chrome_view` runs (issue #316 / #574 static pack cache).
    chrome_view_epoch: u64,
    /// Bumped whenever `build_chrome_hud_view` runs (issue #574 dynamic HUD pack cache).
    hud_view_epoch: u64,
    /// Cached UNIX second of the last `set_time_now` formatting (avoids per-frame OS clock/alloc).
    last_clock_unix_sec: u64,
    last_fps_instant: std::time::Instant,
    frames_in_window: u32,
    fps: f32,
    /// Last applied / published [`SharedDashStore::revision`] (form).
    dash_logic_rev: u64,
    /// Last applied / published [`SharedDashStore::chrome_revision`].
    dash_chrome_rev: u64,
    /// Local chrome edits not yet CAS-pushed.
    dash_chrome_dirty: bool,
    /// Local form edits not yet pushed.
    dash_form_dirty: bool,
    /// Last applied [`crate::scene::SharedState::inventory_mirror`] revision (XR).
    inventory_mirror_rev: u64,
    /// Last applied [`crate::scene::SharedState::worlds_mirror`] revision (XR · x0124).
    worlds_mirror_rev: u64,
    /// When [`Self::pull_voice`] last re-read the voice state (frame-rate throttle).
    voice_pulled_at: Option<std::time::Instant>,
    /// Settings Voice already asked for one `list_devices` this open (avoid per-frame re-arm).
    voice_devices_refresh_armed: bool,
    /// Desktop IME composition buffer (x00fa). Painted as field suffix (x0102).
    ime_preedit: String,
    /// Last applied [`ImeSnapshot::generation`] (XR pull).
    ime_snap_gen: u64,
    /// Pending XR KB → Desktop OS IME injects (drained by surface · x0102).
    pending_ime_injects: Vec<ImeKeyInject>,
}

impl SystemUi {
    /// True iff the Home / MainHub catalog page is the currently active top-most page overlay (s-992).
    ///
    /// Returns `false` when Dash is closed, in-room, or covered by modals (`VoiceReport`,
    /// `GatewayPrefs`, `TosReconsent`, `SessionEnter`).
    pub fn main_hub_catalog_visible(&self) -> bool {
        page_overlay_kind(&self.state) == Some(PageOverlayKind::MainHub)
    }

    pub fn new() -> Self {
        Self {
            state: DashState::default(),
            chrome_view: DashLayer::default(),
            hud_view: DashLayer::default(),
            popup_view: DashLayer::default(),
            page_view: DashLayer::default(),
            page_view_kind: None,
            uix_pages: dash::DashUixPages::new(),
            keyboard_view: AdaptedLayout::default(),
            keyboard: VirtualKeyboardState::default(),
            candidates_view: AdaptedLayout::default(),
            candidates: CandidatesState::default(),
            vr_keyboard_enabled: false,
            page_view_epoch: 0,
            chrome_view_epoch: 0,
            hud_view_epoch: 0,
            last_clock_unix_sec: 0,
            last_fps_instant: std::time::Instant::now(),
            frames_in_window: 0,
            fps: 0.0,
            dash_logic_rev: 0,
            dash_chrome_rev: 0,
            dash_chrome_dirty: false,
            dash_form_dirty: false,
            inventory_mirror_rev: 0,
            worlds_mirror_rev: 0,
            voice_pulled_at: None,
            voice_devices_refresh_armed: false,
            ime_preedit: String::new(),
            ime_snap_gen: 0,
            pending_ime_injects: Vec::new(),
        }
    }

    /// Tick clock / FPS labels while Dash is open (paint is SpatialLensGpu).
    ///
    /// If `open` but chrome was never rebuilt (e.g. surface set `open = true` only),
    /// seed the clock into state and rebuild **once** so pack/hit share a layout (x00ff).
    /// Avoids `set_time_now` immediately re-rebuilding chrome on the recovery frame.
    pub fn prepare_dash_frame(&mut self) {
        if self.state.open && self.chrome_view.paint.prims.is_empty() {
            self.last_clock_unix_sec = current_unix_sec();
            self.state.time_label = chrono_lite_now();
            self.rebuild();
            // Count this frame toward FPS without a second chrome rebuild.
            self.frames_in_window = self.frames_in_window.saturating_add(1);
            return;
        }
        self.set_time_now();
        self.tick_fps();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    None,
    ExitClientOnly,
    ExitClientAndHost,
    /// Step1 NEXT: write selected operator endpoints into SharedState + prefs.
    ApplyOperatorEndpoints,
    /// Step1 / Step2 connection status: re-run non-blocking pre-connect probe for selected target (s-993).
    RetryConnectionProbe,
    /// Home tab: POST login (session only; no auto-join - x0037).
    AuthLogin,
    /// Home tab: POST register (session only; no auto-join - x0037).
    AuthRegister,
    /// Home tab: logout + leave room locally (x0018).
    AuthLogout,
    /// Operator ID mismatch banner: explicitly clear saved binding for current `auth_url` + sign out (s-965).
    ResetOperatorMismatch,
    /// Create panel / Settings Advanced: ensure visibility + local host when Applied (x0037 / x007c).
    StartSession,
    /// Settings Advanced: guest join fixed `home_room_id` (Waiting shell - x007c Phase 4).
    JoinRoom,
    /// Settings: VR hotswitch auto toggled (surface writes PresentationGate).
    HotswitchAutoChanged,
    /// Settings: Server Operator toggled (persist to onboarding prefs).
    ServerOperatorChanged,
    /// Settings: Desktop idle controls hint HUD toggled (persist to onboarding prefs - #361).
    DesktopHudHelpChanged,
    /// Pre-auth or Settings Interface: display/lightweight prefs toggled (persist locally; no network - s-987).
    DisplayPrefsChanged,
    /// Pre-auth / Gateway locale toggled (persist locally; no network or endpoint changes - s-988).
    LocaleChanged,
    /// Settings Laser knobs changed (persist to laser prefs - x00ee).
    LaserConfigChanged,
    /// Inventory: tab opened - Drive list + scene mesh sync (#431).
    InventoryOpen,
    /// Inventory: reload Drive nodes from assets (x006d).
    InventoryRefresh,
    /// Inventory: take-out selected blob via host control plane (x006d).
    InventoryTakeOut,
    /// Inventory: put-back selected scene mesh as Prefab (x006e).
    InventoryPutBack,
    /// Context radial Save -> Drive put_back (x00ce); payload = held entity id.
    GrabRadialSave(u32),
    /// Context radial Duplicate -> live subtree clone (S11); payload = held entity id.
    GrabRadialDuplicate(u32),
    /// Inventory: despawn selected scene mesh via host control plane (x007b).
    InventoryDespawn,
    /// Inventory: promote selected Prefab Drive node to a Spatial VCS repository (s-1105).
    InventoryVcsPromote,
    /// Inventory: commit selected Prefab / subtree to local Spatial VCS store (s-1105).
    InventoryVcsCommit,
    /// Inventory: push local Spatial VCS branch to assets-server (s-1105).
    InventoryVcsPush,
    /// Worlds: refresh catalog (x007c).
    WorldsRefresh,
    /// Terms re-consent prompt: user pressed "I agree" for the shown version (x014a).
    TosReconsentAccept,
    /// Worlds: Join as guest for selected room (x007c).
    WorldsJoinGuest,
    /// Worlds: Host selected catalog room (owner detail CTA - x007c).
    WorldsHostRoom,
    /// Worlds: Host Rescue while Waiting - always the joined room, ignore catalog selection.
    WorldsHostRescue,
    /// Worlds: Manual Takeover while Waiting and session dormant (x0080).
    WorldsTakeover,
    /// Worlds: Leave room bus back to catalog (x007c).
    WorldsLeave,
    /// Worlds: KeyStale Rejoin (Leave -> Join same room - x007e).
    WorldsRejoin,
    /// Room -> Session: merge session_overlay into canonical (x00b7).
    RoomSaveChanges,
    /// Room -> Users: owner kick (x0105).
    RoomKick,
    /// Voice panel / chrome mic button (x0152). Applied against `SharedState::voice` by whichever
    /// surface received the click (Desktop and XR both can; no peer round-trip).
    Voice(VoiceUiOp),
    /// Voice report dialog button (x0154); applied against `SharedState::voice.reports` by
    /// whichever surface received the click. Only its Send step reaches the network.
    Report(ReportOp),
    /// "Keep audio for report and leave room" (x0154): keep the target's audio as the explicit
    /// draft, then Leave exactly like [`Self::WorldsLeave`].
    ReportKeepAndLeave,
    /// Room → AI: toggle explicit user consent ON/OFF (s-998; omitted from standard builds).
    #[cfg(feature = "ai-experimental")]
    RoomAiToggleConsent,
    /// Room → AI: refresh pre-send confirmation snapshot for selected box (s-998).
    #[cfg(feature = "ai-experimental")]
    RoomAiPreview,
    /// Room → AI: confirm frozen snapshot and send to local Mock (s-998).
    #[cfg(feature = "ai-experimental")]
    RoomAiConfirmSend,
    /// Room → AI: set client-local anchor point for box-row placement (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiSetBoxRowAnchor,
    /// Room → AI: prepare pre-send confirmation for red 3-box row proposal (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiPreviewBoxRow,
    /// Room → AI: explicitly approve local box-row preview and publish one `EditSpawnPrefab` (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiApproveBoxRow,
    /// Room → AI: discard local box-row preview with zero world side effects (s-1002).
    #[cfg(feature = "ai-experimental")]
    RoomAiDiscardBoxRow,
}

/// Current UNIX timestamp in whole seconds (used to gate 1 Hz clock formatting).
pub(super) fn current_unix_sec() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Format wall-clock components as zero-padded `HH:MM:SS`.
fn format_hms(h: u32, m: u32, s: u32) -> String {
    format!("{h:02}:{m:02}:{s:02}")
}

/// UTC `HH:MM:SS` from UNIX epoch (fallback when OS local time is unavailable).
#[cfg(not(windows))]
fn chrono_lite_now_utc() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 86400;
    format_hms((s / 3600) as u32, ((s % 3600) / 60) as u32, (s % 60) as u32)
}

/// Local wall clock for chrome (`time_label`). OS TZ / DST via platform APIs.
fn chrono_lite_now() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime returns a populated SYSTEMTIME by value.
        let st = unsafe { GetLocalTime() };
        format_hms(
            u32::from(st.wHour),
            u32::from(st.wMinute),
            u32::from(st.wSecond),
        )
    }
    #[cfg(unix)]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        // Desktop targets use 64-bit time_t; on 32-bit time_t this overflows (Y2038).
        let Ok(secs): Result<libc::time_t, _> = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
            .try_into()
        else {
            // Same path as localtime_r failure — avoid a saturated local wall clock.
            return chrono_lite_now_utc();
        };
        let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
        // SAFETY: localtime_r writes a valid tm on success; null means failure → UTC fallback.
        let ptr = unsafe { libc::localtime_r(&secs, tm.as_mut_ptr()) };
        if ptr.is_null() {
            return chrono_lite_now_utc();
        }
        // SAFETY: localtime_r initialized tm when it returned non-null.
        let tm = unsafe { tm.assume_init() };
        format_hms(tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32)
    }
    #[cfg(not(any(windows, unix)))]
    {
        chrono_lite_now_utc()
    }
}

#[cfg(test)]
mod tests;
