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
//! x00ff / x0100: Dash chrome / enter / page and Context radial are [`AdaptedLayout`].
//! x0101: official virtual keyboard docks on Dash and feeds Active Focus text sink.
//! x0102: XR KB → SharedState ImeBridge (OS IME); preedit + candidate strip paint.
//! P0-1: secret fields ([`HomeField::is_secret`]) bypass IME / SendInput and write via
//! [`Self::on_text_input`]; Desktop SendInput is gated by foreground HWND match.
//! Non-guarantees: OpenXR types inside this module, user Facet rearrange, Vault layout
//! persist, WorldRoot, auth/world HTTP (surface modules), final UI art,
//! Uber-SDF Spatial Lens panels, Federation directory / friends active-session list (future);
//! IME preedit underline / caret rect polish; user-authored KB mount (Fc/U2);
//! macOS/Linux XR IME / TSF-only parity.

mod dash;
pub mod dash_panel;
pub mod facet;
mod focus;
mod ime;
mod inventory_peer;
mod keyboard_sink;
mod layout;
pub mod paint;
mod report_ui;
mod ui_bridge;
pub mod voice_ui;
mod worlds_peer;

/// Minimum spacing between voice-state re-reads in [`SystemUi::pull_voice`].
const VOICE_PULL_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

#[allow(unused_imports)] // public re-export; store.logic type for callers
pub use dash::SharedDashLogic;
pub use dash::{
    access_level_from_widget, fresh_create_room_id, rating_from_widget, CustomEndpointField,
    DashState, DashTab, HomeField, HomeMode, MainHubTab, OnboardingShell, RoomSubTab,
    SharedDashStore, INTENT_BIND_PENDING_STATUS, SESSION_NAME_MAX,
};
#[allow(unused_imports)] // re-export for surfaces / tests
pub use dash_panel::{DashPackKey, DashPanelPack};
pub use inventory_peer::{
    rematch_inventory_selection, rematch_scene_selection, InventoryMirror, InventoryPeerRequest,
};
pub use layout::{Color, Rect, WidgetId};
pub use report_ui::ReportOp;
pub use voice_ui::VoiceUiOp;
pub use worlds_peer::{rematch_worlds_selection, WorldsMirror, WorldsPeerRequest};

use std::sync::Mutex;

use crate::content_rating::ContentRating;
use crate::ime_candidates::{build_candidates_view, CandidatesState};
use crate::operator_prefs::OperatorKind;
use crate::scene::SharedState;
use crate::surface::{ImeKeyInject, ImeSnapshot};
use crate::virtual_keyboard::{
    apply_keyboard_hover_colors, build_keyboard_view, KeyboardEvent, PaintDirty, PressResult,
    VirtualKeyboardState,
};
use dash::{build_chrome_view, build_page_view, page_overlay_kind, PageOverlayKind};
use paint::AdaptedLayout;

/// Owns dash state + retained chrome/page paint (GPU paint lives in SpatialLensGpu).
pub struct SystemUi {
    pub state: DashState,
    /// Chrome (± enter modal) paint/hit (x00ff).
    chrome_view: AdaptedLayout,
    /// Single page-body overlay (Settings / Home / Exit — x00fb / x00fc).
    page_view: AdaptedLayout,
    /// Kind currently baked into `page_view` (None when cleared).
    page_view_kind: Option<PageOverlayKind>,
    /// Official virtual keyboard board paint (x0101). Empty when hidden.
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
    /// Bumped whenever `build_chrome_view` runs (issue #316 pack cache).
    chrome_view_epoch: u64,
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
    /// Desktop IME composition buffer (x00fa). Painted as field suffix (x0102).
    ime_preedit: String,
    /// Last applied [`ImeSnapshot::generation`] (XR pull).
    ime_snap_gen: u64,
    /// Pending XR KB → Desktop OS IME injects (drained by surface · x0102).
    pending_ime_injects: Vec<ImeKeyInject>,
}

impl SystemUi {
    pub fn new() -> Self {
        Self {
            state: DashState::default(),
            chrome_view: AdaptedLayout::default(),
            page_view: AdaptedLayout::default(),
            page_view_kind: None,
            keyboard_view: AdaptedLayout::default(),
            keyboard: VirtualKeyboardState::default(),
            candidates_view: AdaptedLayout::default(),
            candidates: CandidatesState::default(),
            vr_keyboard_enabled: false,
            page_view_epoch: 0,
            chrome_view_epoch: 0,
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
            ime_preedit: String::new(),
            ime_snap_gen: 0,
            pending_ime_injects: Vec::new(),
        }
    }

    /// Pull Bitmask / Tape X-Ray from shared Epoch snapshots (Settings panel).
    ///
    /// Layout dirty is **structure-only** (row/mask/depth). Pose text is formatted
    /// only when `refresh_text` is true (HierarchyRelayout) or structure changed -
    /// Redraw paths pass `false` to avoid per-frame string alloc while Settings is open.
    ///
    /// Note: Settings-open Redraw still computes [`XrayStructureKey`] (cheap; may take
    /// topology lock). Pose formatting is the expensive path and stays gated.
    pub fn pull_epoch_xray(&mut self, shared: &SharedState, refresh_text: bool) -> bool {
        if !self.state.open || self.state.tab != DashTab::Settings {
            return false;
        }
        let _ = crate::epoch_view::ensure_xray_row(&shared.epoch);
        let structure =
            crate::epoch_view::xray_structure_key_from_state(&shared.epoch).unwrap_or_default();
        let structure_dirty = self.state.epoch_xray_structure != structure;
        if structure_dirty || refresh_text {
            self.state.epoch_xray_text =
                crate::epoch_view::xray_text_from_state(&shared.epoch).unwrap_or_default();
        }
        if !structure_dirty {
            return false;
        }
        self.state.epoch_xray_structure = structure;
        true
    }

    /// Pull Hierarchy virtual window from Epoch topology (Settings - x0094).
    ///
    /// Layout dirty is structure-only (`HierarchyRowView` Eq). Pose stays in X-Ray.
    /// When Settings is closed, skip the walk so Redraw does not touch hierarchy.
    pub fn pull_hierarchy(&mut self, shared: &SharedState) -> bool {
        if !self.state.open || self.state.tab != DashTab::Settings {
            return false;
        }
        // Collapse scrub runs on ingest (`clear` + `scrub`); no per-pull scrub.
        if let Some(row) = self.state.hierarchy_selected {
            let curr = shared.epoch.snapshots.load_curr();
            let live = curr
                .readiness
                .get(row as usize)
                .is_some_and(|m| !m.contains(alchemy_shared_sim::ReadinessMask::TOMBSTONE));
            if live {
                shared.epoch.set_xray_row(Some(row));
            } else {
                self.state.hierarchy_selected = None;
            }
        }
        let mut scroll = self.state.hierarchy_scroll;
        let mut next = crate::epoch_view::hierarchy_panel_rows(&shared.epoch, scroll, 8);
        while next.is_empty() && scroll > 0 {
            scroll -= 1;
            next = crate::epoch_view::hierarchy_panel_rows(&shared.epoch, scroll, 8);
        }
        self.state.hierarchy_scroll = scroll;
        if self.state.hierarchy_rows == next {
            return false;
        }
        self.state.hierarchy_rows = next;
        true
    }

    /// Shared Desktop / XR path for Hierarchy scroll / select / collapse (x0094).
    pub fn apply_hierarchy_relayout(&mut self, shared: &SharedState) {
        let _ = self.pull_hierarchy(shared);
        let _ = self.pull_epoch_xray(shared, true);
        self.rebuild();
    }

    pub fn apply_hierarchy_collapse_toggle(&mut self, shared: &SharedState, row: u32) {
        if let Ok(mut collapsed) = shared.epoch.hierarchy_collapsed.lock() {
            if collapsed.contains(&row) {
                collapsed.remove(&row);
            } else {
                collapsed.insert(row);
            }
        }
        self.apply_hierarchy_relayout(shared);
    }

    /// XR: adopt Desktop Drive list + inventory status when mirror advances.
    ///
    /// Returns `(layout_dirty, put_back)` where `put_back` is `Some((ok, correlation))`
    /// only when this revision carried an explicit put_back outcome (x00ce Context Save).
    pub fn pull_inventory_mirror(
        &mut self,
        shared: &SharedState,
    ) -> (bool, Option<(bool, Option<u64>)>) {
        let Ok(m) = shared.inventory_mirror.lock() else {
            return (false, None);
        };
        if m.revision == self.inventory_mirror_rev {
            return (false, None);
        }
        let prev_node_id = self.state.inventory_selected.and_then(|i| {
            self.state
                .inventory_nodes
                .get(i)
                .map(|(id, _, _)| id.clone())
        });
        self.state.inventory_nodes = m.nodes.clone();
        self.state.inventory_selected =
            rematch_inventory_selection(&self.state.inventory_nodes, prev_node_id.as_deref());
        self.state.inventory_status = m.status.clone();
        let put_back = m
            .last_put_back_ok
            .map(|ok| (ok, m.last_put_back_correlation));
        self.inventory_mirror_rev = m.revision;
        (true, put_back)
    }

    /// XR: adopt Desktop Worlds catalog + status when mirror advances (x0124).
    pub fn pull_worlds_mirror(&mut self, shared: &SharedState) -> bool {
        let Ok(m) = shared.worlds_mirror.lock() else {
            return false;
        };
        if m.revision == self.worlds_mirror_rev {
            return false;
        }
        let prev_sel = self.state.worlds_selected.clone();
        self.state.worlds_rooms = m.rooms.clone();
        self.state.worlds_selected =
            rematch_worlds_selection(&self.state.worlds_rooms, prev_sel.as_deref());
        self.state.worlds_status = m.status.clone();
        self.state.clamp_worlds_catalog_scroll();
        self.worlds_mirror_rev = m.revision;
        true
    }

    /// Voice panel + chrome mic icon: re-read [`crate::voice_control::VoiceControl`] and the room's
    /// peer list (x0152). Returns `true` when the painted snapshot changed (caller rebuilds).
    ///
    /// Both surfaces call this every frame, so it re-reads at most every [`VOICE_PULL_EVERY`]
    /// (the snapshot owns a few `String`s); button presses refresh immediately instead.
    pub fn pull_voice(&mut self, shared: &SharedState) -> bool {
        let now = std::time::Instant::now();
        if self
            .voice_pulled_at
            .is_some_and(|t| now.saturating_duration_since(t) < VOICE_PULL_EVERY)
        {
            return false;
        }
        self.pull_voice_now(shared, now)
    }

    fn pull_voice_now(&mut self, shared: &SharedState, now: std::time::Instant) -> bool {
        self.voice_pulled_at = Some(now);
        // Presence is read under its lock and the policy locks are taken inside it (lock order
        // Presence → voice policy → friend cache, same as avatar rendering).
        let view = match shared.presence_peer_entities.lock() {
            Ok(peers) => voice_ui::VoiceView::capture(
                &shared.voice.control,
                peers.keys().map(String::as_str),
                now,
            ),
            Err(_) => voice_ui::VoiceView::capture(&shared.voice.control, std::iter::empty(), now),
        };
        // Report dialog + Settings entry (x0154). Taken outside the Presence lock (it only needs
        // the flow's own lock and the ring).
        let report = shared
            .voice
            .reports
            .snapshot_with(|| shared.get_world_url(), now);
        if view == self.state.voice && report == self.state.report {
            return false;
        }
        // A selection that left the room must not keep Mute / Block armed on a stranger row.
        if let Some(sel) = self.state.voice_selected.as_deref() {
            if !view.peers.iter().any(|p| p.sub == sel) {
                self.state.voice_selected = None;
            }
        }
        self.state.voice = view;
        self.state.report = report;
        true
    }

    /// Run a report dialog button against the shared flow, then refresh the snapshot (x0154).
    /// Returns `true` when `op` was [`ReportOp::KeepDraft`] and audio was actually kept.
    pub fn apply_report_op(&mut self, shared: &SharedState, op: ReportOp) -> bool {
        let now = std::time::Instant::now();
        if matches!(op, ReportOp::OpenSelected | ReportOp::OpenPicker) {
            // Opening the dialog blurs any text field of the page under it.
            self.state.home_focus = None;
            self.clear_settings_connection_focus();
            self.clear_ime_paint();
        }
        let kept = {
            let room = shared.get_room_id();
            let token = shared.auth.lock().ok().and_then(|g| g.access_token.clone());
            let rows = self
                .state
                .report
                .modal
                .as_ref()
                .map_or(&[][..], |m| m.rows.as_slice());
            let ctx = report_ui::OpCtx {
                room_id: &room,
                selected: self.state.voice_selected.as_deref(),
                pick_rows: rows,
                world_url: shared.get_world_url(),
                access_token: token,
            };
            report_ui::apply_op(&shared.voice.reports, op, &ctx, now)
        };
        self.pull_voice_now(shared, now);
        self.rebuild();
        kept
    }

    /// Run a voice button against the shared voice state, then refresh the snapshot.
    pub fn apply_voice_op(&mut self, shared: &SharedState, op: VoiceUiOp) {
        voice_ui::apply_op(
            &shared.voice.control,
            op,
            self.state.voice_selected.as_deref(),
        );
        self.pull_voice_now(shared, std::time::Instant::now());
        self.rebuild();
    }
    /// XR: keep scene mesh rows in sync with Manifest-derived SharedState.
    pub fn sync_inventory_scene_meshes(&mut self, shared: &SharedState) -> bool {
        let meshes = shared.scene_meshes();
        if meshes == self.state.scene_meshes {
            return false;
        }
        let prev: Vec<u32> = self
            .state
            .scene_selected
            .iter()
            .filter_map(|&i| self.state.scene_meshes.get(i).map(|(eid, _)| *eid))
            .collect();
        self.state.scene_meshes = meshes;
        self.state.scene_selected = rematch_scene_selection(&self.state.scene_meshes, &prev);
        true
    }

    /// Mark chrome (`open`/`tab`/`shell`/Settings) dirty.
    pub fn mark_dash_chrome_dirty(&mut self) {
        self.dash_chrome_dirty = true;
    }

    /// Mark form (Home / onboarding) dirty.
    pub fn mark_dash_form_dirty(&mut self) {
        self.dash_form_dirty = true;
    }

    /// Mark both chrome and form dirty (mixed shell+status updates).
    pub fn mark_dash_logic_dirty(&mut self) {
        self.dash_chrome_dirty = true;
        self.dash_form_dirty = true;
    }

    /// Block MainHub / Inventory while in-session (Desktop `worlds_*` or XR `in_session_peer`).
    /// Local session: keep Dash shell so Session UI stays reachable.
    fn block_nav_while_session(&mut self, msg: &str) -> bool {
        if !self.state.inventory_blocked() {
            return false;
        }
        if self.state.session_shell_active() {
            self.state.shell = OnboardingShell::Dash;
        }
        self.state.worlds_status = msg.into();
        self.state.home_status = msg.into();
        self.mark_dash_form_dirty();
        self.rebuild();
        true
    }

    /// FRICK public / Direct connect: apply endpoints and open Step2 auth.
    fn advance_step1_operator(&mut self) -> UiAction {
        if self.state.operator == OperatorKind::Federation {
            return UiAction::None;
        }
        if !self.state.home_session_actions_enabled {
            self.state.home_status =
                "Connection select / login is Desktop-only (use Desktop client)".into();
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        // Individual mode is Custom-only (x0127). Leaving Custom must clear the flag
        // and re-expand Advanced fields so Step2Back display matches the next Connect.
        if self.state.operator != OperatorKind::Custom {
            self.state.custom_endpoints_manual = false;
            self.state.custom_advanced_open = false;
            self.state.refresh_custom_endpoints_from_host();
        }
        // Remote plain http/tcp: stay on Step1 until the user confirms (P0-1).
        if self.state.block_unconfirmed_cleartext_remote() {
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        self.state.custom_host_focus = false;
        self.state.custom_endpoint_focus = None;
        self.state.shell = OnboardingShell::Step2Auth;
        self.state.tab = DashTab::Home;
        self.state.focus_home_field(HomeField::Identifier);
        self.state.home_status = "Sign in to continue".into();
        self.mark_dash_logic_dirty();
        self.rebuild();
        UiAction::ApplyOperatorEndpoints
    }

    /// Recent row Connect (x0128): restore stored 4 endpoints as Custom individual mode.
    fn connect_recent_profile(&mut self, index: usize) -> UiAction {
        let Some(profile) = self.state.connection_profiles.get(index).cloned() else {
            return UiAction::None;
        };
        self.state.operator = OperatorKind::Custom;
        self.state.custom_endpoints_manual = true;
        self.state.custom_advanced_open = false;
        // Keep Auth URL in easy-host so Step2Back / host edit cannot invent a bad expand.
        self.state.custom_host = profile.auth_url.clone();
        self.state.set_custom_endpoints(&profile.endpoints());
        self.advance_step1_operator()
    }

    /// Recent row Delete (x0128): drop from prefs + Step1 list. FRICK public is not listed here.
    fn delete_recent_profile(&mut self, index: usize) -> UiAction {
        let Some(id) = self
            .state
            .connection_profiles
            .get(index)
            .map(|p| p.id.clone())
        else {
            return UiAction::None;
        };
        crate::operator_prefs::update_prefs(|prefs| {
            prefs.remove_profile_by_id(&id);
        });
        self.state.reload_connection_profiles();
        self.mark_dash_logic_dirty();
        self.rebuild();
        UiAction::None
    }

    /// Gate Settings Connection profile Apply / Switch (x0129) before mutating operator.
    fn settings_connection_change_allowed(&mut self) -> bool {
        if !self.state.home_session_actions_enabled {
            self.state.home_status =
                "Connection change is Desktop-only (use Desktop client)".into();
            self.mark_dash_form_dirty();
            self.rebuild();
            return false;
        }
        if self.state.session_shell_active() {
            self.state.home_status = "Leave the room before changing connection".into();
            self.mark_dash_form_dirty();
            self.rebuild();
            return false;
        }
        true
    }

    /// Settings Connection profile Apply / Switch (x0129).
    ///
    /// Reuses Desktop `ApplyOperatorEndpoints`. In-session: Leave first (no hot-swap).
    /// Logged-in: clear local login presentation and land on Step2 for re-auth.
    fn apply_settings_connection_profile(&mut self) -> UiAction {
        if self.state.operator == OperatorKind::Federation {
            return UiAction::None;
        }
        if !self.settings_connection_change_allowed() {
            return UiAction::None;
        }
        if self.state.operator != OperatorKind::Custom {
            self.state.custom_endpoints_manual = false;
            self.state.custom_advanced_open = false;
            self.state.refresh_custom_endpoints_from_host();
        }
        // Remote plain http/tcp: stay on Settings until the user confirms (P0-1).
        if self.state.block_unconfirmed_cleartext_remote() {
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        self.state.custom_host_focus = false;
        self.state.custom_endpoint_focus = None;
        let need_reauth = self.state.home_logged_in_as.is_some();
        if need_reauth {
            self.state.home_logged_in_as = None;
            self.state.home_create_open = false;
        }
        self.state.shell = OnboardingShell::Step2Auth;
        self.state.tab = DashTab::Home;
        self.state.focus_home_field(HomeField::Identifier);
        self.state.home_status = if need_reauth {
            "Connection changed — sign in again".into()
        } else {
            "Sign in to continue".into()
        };
        self.mark_dash_logic_dirty();
        self.rebuild();
        UiAction::ApplyOperatorEndpoints
    }

    /// Settings Switch → FRICK public (x0129).
    fn settings_switch_frick_public(&mut self) -> UiAction {
        if !self.settings_connection_change_allowed() {
            return UiAction::None;
        }
        self.state.operator = OperatorKind::Official;
        self.state.custom_endpoints_manual = false;
        self.state.custom_advanced_open = false;
        self.state.refresh_custom_endpoints_from_host();
        self.apply_settings_connection_profile()
    }

    /// Settings Switch → Recent profile (x0129).
    fn settings_switch_recent_profile(&mut self, index: usize) -> UiAction {
        if !self.settings_connection_change_allowed() {
            return UiAction::None;
        }
        let Some(profile) = self.state.connection_profiles.get(index).cloned() else {
            return UiAction::None;
        };
        let draft = self.state.connection_draft();
        self.state.operator = OperatorKind::Custom;
        self.state.custom_endpoints_manual = true;
        self.state.custom_advanced_open = false;
        self.state.custom_host = profile.auth_url.clone();
        self.state.set_custom_endpoints(&profile.endpoints());
        let action = self.apply_settings_connection_profile();
        if action == UiAction::None {
            // Blocked (unconfirmed remote cleartext): the selection was not applied, so
            // "Current" must keep showing the real connection. Pressing Use again resolves
            // to the same endpoints and passes the gate.
            self.state.restore_connection_draft(draft);
            self.mark_dash_form_dirty();
            self.rebuild();
        }
        action
    }

    /// Pull from a dash store (testable without full [`SharedState`]).
    ///
    /// Chrome merges while form-dirty (Esc/Menu during typing). Chrome pull is
    /// skipped while chrome-dirty so a pending Esc is not wiped before CAS push.
    /// Form merges only when form-clean.
    pub fn pull_dash_store(&mut self, dash: &Mutex<SharedDashStore>) -> bool {
        let Ok(store) = dash.lock() else {
            return false;
        };
        let mut changed = false;
        if !self.dash_chrome_dirty && store.chrome_revision != self.dash_chrome_rev {
            let peer_inventory = store.logic.tab == DashTab::Inventory;
            let peer_room = store.logic.tab == DashTab::Room;
            changed |= store.logic.apply_chrome_to(&mut self.state);
            self.dash_chrome_rev = store.chrome_revision;
            // Reject Companion Inventory while Desktop session is live - push Home back.
            if peer_inventory
                && self.state.inventory_blocked()
                && self.state.tab != DashTab::Inventory
            {
                self.mark_dash_chrome_dirty();
            }
            // Reject Companion Room while Desktop is not in a room (x00b6).
            if peer_room && !self.state.room_tab_allowed() && self.state.tab != DashTab::Room {
                self.mark_dash_chrome_dirty();
            }
        }
        let mut entered_secret = false;
        if !self.dash_form_dirty && store.revision != self.dash_logic_rev {
            let prev_focus = self.state.home_focus;
            changed |= store.logic.apply_form_to(&mut self.state);
            self.dash_logic_rev = store.revision;
            // Peer Tab/click → Password: cancel composition on this surface too (P0-1).
            let before = self.pending_ime_injects.len();
            self.maybe_enter_secret_focus(prev_focus);
            entered_secret = self.pending_ime_injects.len() > before;
        }
        drop(store);
        if changed || entered_secret {
            self.state.refresh_hotswitch_label();
            self.rebuild();
        }
        changed || entered_secret
    }

    pub fn pull_dash_logic(&mut self, shared: &SharedState) -> bool {
        self.pull_dash_store(&shared.dash)
    }

    /// Force-adopt SharedDash **form** (ignores `dash_form_dirty`).
    ///
    /// Used when consuming XR `ApplyOperatorEndpoints`: a dirty Desktop form must not
    /// leave stale `operator` / `custom_host` in place while the request flag is taken.
    ///
    /// Returns `false` only when the dash mutex could not be locked (caller must not
    /// consume the request flag). `true` means form was read — fields may be unchanged.
    pub fn force_pull_dash_form(&mut self, dash: &Mutex<SharedDashStore>) -> bool {
        let Ok(store) = dash.lock() else {
            return false;
        };
        let prev_focus = self.state.home_focus;
        let changed = store.logic.apply_form_to(&mut self.state);
        self.dash_logic_rev = store.revision;
        // Drop local form-dirty: state now matches store (XR SoT for this request).
        self.dash_form_dirty = false;
        drop(store);
        let before = self.pending_ime_injects.len();
        self.maybe_enter_secret_focus(prev_focus);
        let entered_secret = self.pending_ime_injects.len() > before;
        if changed || entered_secret {
            self.state.refresh_hotswitch_label();
            self.rebuild();
        }
        true
    }

    /// Push dirty chrome/form separately. Chrome uses CAS on `chrome_revision`.
    pub fn push_dash_store(&mut self, dash: &Mutex<SharedDashStore>) {
        if !self.dash_chrome_dirty && !self.dash_form_dirty {
            return;
        }
        let Ok(mut store) = dash.lock() else {
            return;
        };
        let mut rebuild_after = false;

        if self.dash_form_dirty {
            if !store.logic.form_eq(&self.state) {
                store.logic.write_form_from(&self.state);
                store.revision = store.revision.saturating_add(1);
            }
            self.dash_logic_rev = store.revision;
            self.dash_form_dirty = false;
        }

        if self.dash_chrome_dirty {
            if store.chrome_revision == self.dash_chrome_rev {
                if !store.logic.chrome_eq(&self.state) {
                    store.logic.write_chrome_from(&self.state);
                    store.chrome_revision = store.chrome_revision.saturating_add(1);
                }
                self.dash_chrome_rev = store.chrome_revision;
                self.dash_chrome_dirty = false;
            } else {
                // Peer chrome advanced: adopt Esc/Menu/settings; session landing is Desktop-owned.
                log::info!(
                    "dash chrome CAS miss: local_rev={} store_rev={} - adopting peer chrome",
                    self.dash_chrome_rev,
                    store.chrome_revision
                );
                let peer_in_session = store.logic.in_session;
                let local_in_session = self.state.in_session_for_store();
                let saved_shell = self.state.shell;
                let saved_tab = self.state.tab;
                let saved_open = self.state.open;
                rebuild_after = store.logic.apply_chrome_to(&mut self.state);
                self.dash_chrome_rev = store.chrome_revision;
                self.dash_chrome_dirty = false;
                if self.state.home_session_actions_enabled && local_in_session != peer_in_session {
                    // Leave (local false / peer true) or Join (local true / peer false):
                    // keep Desktop shell landing and retry push so store.in_session matches.
                    self.state.shell = saved_shell;
                    self.state.tab = saved_tab;
                    self.state.open = saved_open;
                    self.dash_chrome_dirty = true;
                    rebuild_after = true;
                }
            }
        }
        drop(store);
        if rebuild_after {
            self.state.refresh_hotswitch_label();
            self.rebuild();
        }
    }

    pub fn push_dash_logic(&mut self, shared: &SharedState) {
        self.push_dash_store(&shared.dash)
    }

    /// Set logical **Dash** canvas size for layout / hit (x00f8 S3: fixed board px, not window).
    /// Official KB keeps its own [`crate::virtual_keyboard::KB_CANVAS_*`] (XR board · x0101).
    pub fn set_canvas_size(&mut self, width: u32, height: u32) {
        self.state.canvas_w = width.max(1) as f32;
        self.state.canvas_h = height.max(1) as f32;
        self.state.clamp_settings_scroll();
        self.state.clamp_organizing_scroll();
        self.rebuild();
    }

    pub fn toggle(&mut self) {
        self.state.open = !self.state.open;
        // Local Esc/Menu owns open/closed; first Live Frame must not force-close (#446).
        self.state.session_enter_close_dash_on_live = false;
        if !self.state.open {
            self.state.hover = None;
            self.state.pressed = None;
        }
        self.mark_dash_chrome_dirty();
        self.rebuild();
    }

    /// Organizing: continuous body scroll first; at the end, page My worlds rows (wheel + ↑↓).
    /// Returns true when either stage moved.
    fn scroll_organizing_with_row_fallback(&mut self, delta_y: f32) -> bool {
        if self.state.organizing_max_scroll() > 0.0 {
            let before = self.state.organizing_scroll;
            self.state.scroll_organizing_by(delta_y);
            if self.state.organizing_scroll != before {
                return true;
            }
        }
        self.state.worlds_organizing_max_scroll() > 0
            && self.state.scroll_worlds_catalog_pixels(delta_y)
    }

    /// Mouse wheel / trackpad scroll (canvas pixels).
    /// Settings / Organizing: continuous pixel scroll. Participation catalog: discrete row steps.
    /// Positive `delta_y` scrolls content up (reveal lower widgets / later rooms).
    pub fn on_scroll(&mut self, px: f32, py: f32, delta_y: f32) {
        if !self.state.open {
            return;
        }
        // The report dialog is not scrollable and covers the page behind it (x0154).
        if self.state.report.modal.is_some() {
            return;
        }
        if self.state.tab == DashTab::Settings {
            if !self.state.settings_panel_rect().contains(px, py) {
                return;
            }
            if self.state.settings_max_scroll() <= 0.0 {
                return;
            }
            self.state.scroll_settings_by(delta_y);
            self.rebuild();
            return;
        }
        if self.state.shell != OnboardingShell::MainHub
            || self.state.home_logged_in_as.is_none()
            || self.state.session_shell_active()
        {
            return;
        }
        match self.state.main_hub_tab {
            MainHubTab::Organizing => {
                if !self.state.server_operator {
                    return;
                }
                let body = self.state.organizing_body_rect();
                if !body.contains(px, py) {
                    return;
                }
                if self.scroll_organizing_with_row_fallback(delta_y) {
                    self.rebuild();
                }
            }
            MainHubTab::Participation => {
                if self.state.worlds_active_catalog_max_scroll() == 0 {
                    return;
                }
                if !self.state.worlds_catalog_list_rect().contains(px, py) {
                    return;
                }
                if self.state.scroll_worlds_catalog_pixels(delta_y) {
                    self.rebuild();
                }
            }
        }
    }

    /// Pointer / laser UV in **Dash** canvas pixels. `primary_down` = mouse LMB or XR Select.
    /// Surfaces pass coordinates only - this module does not know OpenXR / winit.
    /// Official KB is a separate board — use [`Self::on_keyboard_pointer`] (XR).
    pub fn on_pointer(&mut self, px: f32, py: f32, primary_down: bool) {
        if !self.state.open {
            if self.state.hover.is_some() || self.state.pressed.is_some() {
                self.state.hover = None;
                self.state.pressed = None;
                self.rebuild();
            }
            return;
        }
        let hit = self.hit_test(px, py);
        let pressed = if primary_down { hit } else { None };
        if hit != self.state.hover || pressed != self.state.pressed {
            self.state.hover = hit;
            self.state.pressed = pressed;
            self.rebuild();
        }
    }

    /// XR: pointer on the official keyboard board (dedicated canvas · x0101).
    /// Clears Dash widget hover while the ray is on the KB.
    pub fn on_keyboard_pointer(&mut self, px: f32, py: f32) {
        if !self.keyboard.visible {
            return;
        }
        let kb_dirty = self.keyboard.set_pointer(px, py);
        if self.state.hover.is_some() || self.state.pressed.is_some() {
            self.state.hover = None;
            self.state.pressed = None;
            if self.state.open {
                self.rebuild();
            }
        } else if kb_dirty {
            self.sync_keyboard_view();
        }
    }

    /// XR: Select click on the official keyboard board UV.
    pub fn on_keyboard_click(&mut self, px: f32, py: f32) -> UiAction {
        match self.keyboard.press(px, py) {
            PressResult::Consumed(Some(ev)) => self.apply_keyboard_event(ev),
            PressResult::Consumed(None) => {
                if self.keyboard.needs_paint() {
                    self.sync_keyboard_view();
                }
                UiAction::None
            }
            PressResult::Miss => UiAction::None,
        }
    }

    /// XR: ray left the keyboard board onto Dash / empty space.
    pub fn clear_keyboard_pointer(&mut self) {
        if self.keyboard.clear_pointer() {
            self.sync_keyboard_view();
        }
    }

    pub fn clear_pointer(&mut self) {
        let had_widget = self.state.hover.is_some() || self.state.pressed.is_some();
        let kb_cleared = self.keyboard.clear_pointer();
        let cand_cleared = self.candidates.clear_pointer();
        if cand_cleared {
            build_candidates_view(&mut self.candidates_view, &mut self.candidates);
        }
        if had_widget {
            self.state.hover = None;
            self.state.pressed = None;
            if self.state.open {
                self.rebuild();
            } else if kb_cleared {
                self.sync_keyboard_view();
            }
        } else if kb_cleared {
            self.sync_keyboard_view();
        }
    }

    pub fn set_time_now(&mut self) {
        let now = chrono_lite_now();
        if self.state.time_label != now {
            self.state.time_label = now;
            if self.state.open {
                self.rebuild_chrome_only();
            }
        }
    }

    pub fn tick_fps(&mut self) {
        self.frames_in_window += 1;
        let elapsed = self.last_fps_instant.elapsed();
        if elapsed >= std::time::Duration::from_secs(1) {
            self.fps = self.frames_in_window as f32 / elapsed.as_secs_f32();
            self.frames_in_window = 0;
            self.last_fps_instant = std::time::Instant::now();
            let label = format!("{:.0} FPS", self.fps);
            if self.state.fps_label != label {
                self.state.fps_label = label;
                if self.state.open {
                    self.rebuild_chrome_only();
                }
            }
        }
    }

    pub fn rebuild(&mut self) {
        self.rebuild_dash(true);
    }

    /// Clock / FPS: chrome view only. Keep page overlay if still valid (x00fb S2).
    fn rebuild_chrome_only(&mut self) {
        self.rebuild_dash(false);
    }

    fn rebuild_dash(&mut self, rebuild_page_overlay: bool) {
        self.state.discard_cleartext_remote_if_off_screen();
        self.state.clamp_settings_scroll();
        self.state.clamp_organizing_scroll();
        // Heal itself lives in build_chrome_view; we only notice stale Room so
        // Desktop↔XR chrome sync gets a dirty push (x00b6).
        let stale_room = self.state.tab == DashTab::Room && !self.state.room_tab_allowed();
        build_chrome_view(&mut self.chrome_view, &mut self.state);
        self.chrome_view_epoch = self.chrome_view_epoch.saturating_add(1);
        // Enter modal lives at the end of chrome and must win paint+hit. Page overlay
        // is skipped while enter is active (x00fb / x00fc). Rebuild when forced, empty,
        // or kind changed so chrome-only ticks never keep a stale page body.
        match page_overlay_kind(&self.state) {
            None => {
                self.page_view.clear();
                self.page_view_kind = None;
            }
            Some(kind)
                if rebuild_page_overlay
                    || self.page_view.paint.prims.is_empty()
                    || self.page_view_kind != Some(kind) =>
            {
                self.state.ime_preedit_paint = self.ime_preedit.clone();
                build_page_view(&mut self.page_view, &self.state, kind);
                self.page_view_kind = Some(kind);
                self.page_view_epoch = self.page_view_epoch.saturating_add(1);
            }
            Some(_) => {}
        }
        if stale_room {
            debug_assert_eq!(self.state.tab, DashTab::Home);
            self.mark_dash_chrome_dirty();
        }
        self.sync_keyboard_from_focus();
        self.sync_candidates_view();
    }

    /// Show/hide official KB board from Active Focus (XR only · x0101).
    fn sync_keyboard_from_focus(&mut self) {
        use crate::virtual_keyboard::{KB_CANVAS_H, KB_CANVAS_W};
        self.keyboard.set_canvas(KB_CANVAS_W, KB_CANVAS_H);
        let want = self.vr_keyboard_enabled && self.accepts_text_input();
        self.keyboard.set_visible(want);
        if !want {
            self.keyboard_view.clear();
            let _ = self.keyboard.take_paint_dirty();
            return;
        }
        if self.keyboard_view.paint.prims.is_empty() {
            // Force a full bake when the overlay was cleared.
            let _ = self.keyboard.take_paint_dirty();
            build_keyboard_view(&mut self.keyboard_view, &mut self.keyboard);
            return;
        }
        if self.keyboard.needs_paint() {
            self.sync_keyboard_view();
        }
    }

    fn sync_keyboard_view(&mut self) {
        match self.keyboard.take_paint_dirty() {
            PaintDirty::Clean => {}
            PaintDirty::Hover => {
                apply_keyboard_hover_colors(&mut self.keyboard_view, &self.keyboard);
            }
            PaintDirty::Full => {
                build_keyboard_view(&mut self.keyboard_view, &mut self.keyboard);
            }
        }
    }

    /// Content key for Dash GPU pack reuse (issue #316).
    pub fn dash_pack_key(
        &self,
        canvas_w: f32,
        canvas_h: f32,
        width_m: f32,
        height_m: f32,
    ) -> DashPackKey {
        DashPackKey {
            chrome_epoch: self.chrome_view_epoch,
            page_epoch: self.page_view_epoch,
            canvas_w,
            canvas_h,
            width_m,
            height_m,
        }
    }

    /// Desktop screen pack: snaps chrome/page paint in place (x00fa). KB is XR-only.
    ///
    /// Prefer this over calling [`DashPanelPack::pack_dash_screen`] alone so hit=paint stays closed.
    /// Clean frames reuse the previous GPU pack (issue #316).
    pub fn pack_dash_screen(
        &mut self,
        pack: &mut DashPanelPack,
        canvas_w: f32,
        canvas_h: f32,
        panel_index: u16,
        prim_start: u32,
    ) -> bool {
        let key = self.dash_pack_key(canvas_w, canvas_h, canvas_w, canvas_h);
        let (chrome, page) = self.dash_pack_mut();
        pack.pack_dash_screen(
            chrome,
            canvas_w,
            canvas_h,
            page,
            panel_index,
            prim_start,
            key,
        )
    }

    /// Map keyboard producer events into Active Focus or OS IME inject queue (x0101 / x0102 / P0-1).
    ///
    /// Routing is [`keyboard_sink::plan_keyboard_event`]; this method only applies the plan.
    fn apply_keyboard_event(&mut self, ev: KeyboardEvent) -> UiAction {
        use keyboard_sink::{plan_keyboard_event, KeyboardSinkPlan};
        match plan_keyboard_event(ev, self.vr_keyboard_enabled, self.focus_is_secret()) {
            KeyboardSinkPlan::ImeInjects(injects) => {
                self.pending_ime_injects.extend(injects);
                UiAction::None
            }
            KeyboardSinkPlan::DirectText(text) => {
                self.on_text_input(&text);
                UiAction::None
            }
            KeyboardSinkPlan::DirectBackspace => {
                self.on_home_backspace();
                UiAction::None
            }
            KeyboardSinkPlan::DirectEnter => self.on_home_enter(),
            KeyboardSinkPlan::Ignore => UiAction::None,
            KeyboardSinkPlan::Hide { cancel_ime } => {
                if cancel_ime {
                    // IMM cancel only — never VK_ESCAPE (would toggle Dash closed).
                    self.pending_ime_injects
                        .push(ImeKeyInject::CancelComposition);
                }
                self.state.home_focus = None;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.field_select_all = false;
                self.ime_preedit.clear();
                self.candidates.clear();
                self.candidates_view.clear();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
        }
    }

    /// True when Active Focus is a secret field (password) — no IME / SendInput (P0-1).
    pub fn focus_is_secret(&self) -> bool {
        focus::focus_is_secret(self.state.home_focus)
    }

    /// Drop local composition paint (preedit / candidates / suffix).
    fn clear_ime_paint(&mut self) {
        self.ime_preedit.clear();
        self.state.ime_preedit_paint.clear();
        self.candidates.clear();
        self.candidates_view.clear();
    }

    /// Enter secret focus: queue OS cancel + clear local IME paint (P0-1).
    ///
    /// Shared by Password click, Tab cycle, and peer focus pull. Desktop poll merges
    /// [`Self::pending_ime_injects`] so Solo (no XR) still Imm-cancels. XR must
    /// [`Self::flush_ime_injects_to_bridge`] promptly (not only on KB hit).
    fn enter_secret_focus(&mut self) {
        self.pending_ime_injects
            .push(ImeKeyInject::CancelComposition);
        self.clear_ime_paint();
    }

    /// If `home_focus` just became secret, run [`Self::enter_secret_focus`].
    fn maybe_enter_secret_focus(&mut self, prev_focus: Option<HomeField>) {
        if focus::secret_focus_entered(prev_focus, self.state.home_focus) {
            self.enter_secret_focus();
        }
    }

    /// Drain XR KB → OS IME injects for SharedState (x0102).
    pub fn drain_ime_injects(&mut self) -> Vec<ImeKeyInject> {
        std::mem::take(&mut self.pending_ime_injects)
    }

    /// Push pending injects to the Desktop bridge immediately (x0102 / P0-1).
    ///
    /// Password click / peer pull queue `CancelComposition` without a KB hit — XR must
    /// flush here so a later keystroke cannot deliver a stale cancel into a resumed IME.
    pub fn flush_ime_injects_to_bridge(&mut self, shared: &SharedState) {
        for inj in self.drain_ime_injects() {
            shared.ime_bridge.push_inject(inj);
        }
    }

    /// Apply Desktop-published composition snapshot (XR · x0102 / P0-1).
    pub fn pull_ime_snapshot(&mut self, shared: &SharedState) -> bool {
        self.apply_ime_snapshot(shared.ime_bridge.snapshot())
    }

    /// Generation-gated IME snapshot apply (testable without full SharedState).
    fn apply_ime_snapshot(&mut self, snap: ImeSnapshot) -> bool {
        use ime::ImeSnapshotApply;
        let plan = ime::plan_ime_snapshot_apply(
            &snap,
            self.ime_snap_gen,
            self.focus_is_secret(),
            &self.ime_preedit,
            self.state.ime_preedit_paint.is_empty(),
            self.candidates.visible,
            self.keyboard.ime_on,
        );
        match plan {
            ImeSnapshotApply::Unchanged => false,
            ImeSnapshotApply::ClearedForSecret { had_paint } => {
                self.ime_snap_gen = snap.generation;
                self.clear_ime_paint();
                self.keyboard
                    .set_ime_chrome(false, ime::ime_off_face_label());
                if self.keyboard.needs_paint() {
                    self.sync_keyboard_view();
                }
                self.sync_candidates_view();
                if had_paint {
                    self.rebuild();
                }
                true
            }
            ImeSnapshotApply::Applied { preedit_changed } => {
                self.ime_snap_gen = snap.generation;
                self.ime_preedit = snap.preedit;
                self.keyboard
                    .set_ime_chrome(snap.ime_open, snap.face.on_label());
                self.candidates
                    .set_candidates(&snap.candidates, snap.selected);
                if self.candidates.needs_paint() {
                    self.sync_candidates_view();
                }
                if self.keyboard.needs_paint() {
                    self.sync_keyboard_view();
                }
                // Always rebuild when preedit changes so cleared composition leaves the field paint.
                if preedit_changed {
                    self.rebuild();
                }
                true
            }
        }
    }

    /// Publish local preedit (+ empty candidates) for Solo Desktop without IMM (x0102).
    pub fn publish_ime_preedit_to_bridge(&self, shared: &SharedState) {
        shared.ime_bridge.publish_snapshot(ImeSnapshot {
            preedit: self.ime_preedit.clone(),
            candidates: Vec::new(),
            selected: None,
            ime_open: false,
            face: crate::surface::ImeFace::default(),
            generation: 0,
        });
    }

    pub fn page_overlay(&self) -> Option<&AdaptedLayout> {
        (!self.page_view.paint.prims.is_empty()).then_some(&self.page_view)
    }

    /// Official virtual keyboard paint (XR board · x0101). `None` when hidden / empty.
    pub fn keyboard_overlay(&self) -> Option<&AdaptedLayout> {
        (!self.keyboard_view.paint.prims.is_empty()).then_some(&self.keyboard_view)
    }

    /// OS IME candidate strip paint (XR board · x0102). `None` when empty.
    pub fn candidates_overlay(&self) -> Option<&AdaptedLayout> {
        (!self.candidates_view.paint.prims.is_empty()).then_some(&self.candidates_view)
    }

    pub(crate) fn sync_candidates_view(&mut self) {
        if !self.vr_keyboard_enabled || !self.accepts_text_input() || self.focus_is_secret() {
            self.candidates.clear();
            self.candidates_view.clear();
            return;
        }
        if self.candidates.needs_paint() || self.candidates_view.paint.prims.is_empty() {
            let _ = self.candidates.take_dirty();
            build_candidates_view(&mut self.candidates_view, &mut self.candidates);
        }
    }

    /// XR: pointer on the candidate strip board.
    pub fn on_candidates_pointer(&mut self, px: f32, py: f32) {
        if !self.candidates.visible {
            return;
        }
        if self.candidates.set_pointer(px, py) {
            build_candidates_view(&mut self.candidates_view, &mut self.candidates);
        }
        if self.state.hover.is_some() || self.state.pressed.is_some() {
            self.state.hover = None;
            self.state.pressed = None;
            if self.state.open {
                self.rebuild();
            }
        }
    }

    pub fn clear_candidates_pointer(&mut self) {
        if self.candidates.clear_pointer() {
            build_candidates_view(&mut self.candidates_view, &mut self.candidates);
        }
    }

    /// XR: click a candidate cell → request Desktop select (returns index).
    pub fn on_candidates_click(&mut self, px: f32, py: f32) -> Option<u32> {
        self.candidates.press(px, py)
    }

    /// Chrome (± enter) for pack / tests (x00ff).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn chrome_overlay(&self) -> Option<&AdaptedLayout> {
        (!self.chrome_view.paint.prims.is_empty()).then_some(&self.chrome_view)
    }

    /// Settings body only (not other page overlays). Prefer [`Self::page_overlay`] for pack/hit.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn settings_overlay(&self) -> Option<&AdaptedLayout> {
        matches!(self.page_view_kind, Some(PageOverlayKind::Settings))
            .then(|| self.page_overlay())
            .flatten()
    }

    /// Disjoint borrows for [`Self::pack_dash_screen`] (Desktop).
    ///
    /// Not `pub`: callers must use [`Self::pack_dash_screen`] (Desktop) or [`Self::dash_pack_ref`] (XR).
    fn dash_pack_mut(&mut self) -> (&mut AdaptedLayout, Option<&mut AdaptedLayout>) {
        let has_page = !self.page_view.paint.prims.is_empty();
        (
            &mut self.chrome_view,
            if has_page {
                Some(&mut self.page_view)
            } else {
                None
            },
        )
    }

    /// Shared refs for XR Dash pack (no in-place snap). KB packs separately via [`Self::keyboard_overlay`].
    pub fn dash_pack_ref(&self) -> (&AdaptedLayout, Option<&AdaptedLayout>) {
        (
            &self.chrome_view,
            (!self.page_view.paint.prims.is_empty()).then_some(&self.page_view),
        )
    }

    fn hit_test(&self, px: f32, py: f32) -> Option<WidgetId> {
        // Page body wins over chrome when both hit; enter modal clears page_view
        // and registers last on chrome so Cancel/blocker win in reverse order.
        let hit_in = |hits: &[paint::AdaptedHit]| {
            hits.iter()
                .rev()
                .find(|hit| {
                    let [x, y, w, h] = hit.rect;
                    px >= x && py >= y && px < x + w && py < y + h
                })
                .map(|hit| hit.widget)
        };
        hit_in(&self.page_view.hits).or_else(|| hit_in(&self.chrome_view.hits))
    }

    pub fn on_click(&mut self, px: f32, py: f32) -> UiAction {
        if !self.state.open {
            return UiAction::None;
        }
        let Some(hit) = self.hit_test(px, py) else {
            return UiAction::None;
        };
        if let Some(level) = access_level_from_widget(hit) {
            self.state.home_access_level = level;
            self.mark_dash_form_dirty();
            self.rebuild();
            return UiAction::None;
        }
        if let Some(rating) = rating_from_widget(hit) {
            // x0148: UI gate only — a minor cannot pick an adult band (world 403s regardless).
            if self.state.content_rating_picker_visible()
                && rating.allowed_for(self.state.viewer_age_tier)
            {
                self.state.home_content_rating = rating;
                self.mark_dash_form_dirty();
                self.rebuild();
            }
            return UiAction::None;
        }
        // The report dialog covers the page: a navigation press dismisses it rather than changing
        // the tab hidden behind it (a second press then navigates, Exit included).
        if self.state.report.modal.is_some()
            && matches!(
                hit,
                WidgetId::TabHome
                    | WidgetId::TabInventory
                    | WidgetId::TabRoom
                    | WidgetId::TabSettings
                    | WidgetId::TabWorlds
                    | WidgetId::TabExit
            )
        {
            return UiAction::Report(ReportOp::Close);
        }
        match hit {
            // Retired from top chrome (x0140); keep arm for exhaustiveness.
            WidgetId::CloseSession => UiAction::None,
            // Server / Sign in: common strip keeps only Exit interactive.
            WidgetId::TabHome
            | WidgetId::TabInventory
            | WidgetId::TabRoom
            | WidgetId::TabSettings
            | WidgetId::TabWorlds
                if self.state.shell.locks_nav_tabs() =>
            {
                UiAction::None
            }
            WidgetId::TabExit => {
                self.clear_settings_room_focus();
                self.state.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Exit;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::TabSettings => {
                // Allowed during session so Server Operator can be enabled for Host Rescue.
                self.state.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Settings;
                self.state.settings_scroll = 0.0;
                // Connection profile list + Current summary (x0129) share prefs with Step1.
                self.state.reload_connection_profiles();
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::TabWorlds => {
                // Worlds bottom tab removed - route to MainHub catalog (not during session).
                if self.block_nav_while_session("Leave session before opening Main hub") {
                    return UiAction::None;
                }
                self.clear_settings_room_focus();
                self.state.home_create_open = false;
                self.state.shell = OnboardingShell::MainHub;
                self.state.tab = DashTab::Home;
                self.state.main_hub_tab = MainHubTab::Participation;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::WorldsRefresh
            }
            WidgetId::TabInventory => {
                if self.block_nav_while_session("Inventory is available when Live (x007f)") {
                    return UiAction::None;
                }
                self.clear_settings_room_focus();
                self.state.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Inventory;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                // Desktop loads Drive list + scene meshes on open (#431).
                UiAction::InventoryOpen
            }
            WidgetId::TabRoom => {
                if !self.state.room_tab_allowed() {
                    self.state.worlds_status = "Join a room to open Room".into();
                    self.state.home_status = "Join a room to open Room".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                self.clear_settings_room_focus();
                self.state.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Room;
                // Always land on Session sub so Leave / host CTA are visible.
                self.state.room_sub_tab = RoomSubTab::Settings;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubSettings => {
                self.state.room_sub_tab = RoomSubTab::Settings;
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubUsers => {
                self.state.room_sub_tab = RoomSubTab::Users;
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubPermissions => {
                self.state.room_sub_tab = RoomSubTab::Permissions;
                self.rebuild();
                UiAction::None
            }
            WidgetId::RoomSubVoice => {
                self.state.room_sub_tab = RoomSubTab::Voice;
                self.rebuild();
                UiAction::None
            }
            // Chrome speaker icon: shortcut to Room → Voice (volume / personal space live there).
            WidgetId::Volume => {
                if !self.state.room_tab_allowed() {
                    self.state.worlds_status = "Join a room to open Voice".into();
                    self.state.home_status = "Join a room to open Voice".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                self.clear_settings_room_focus();
                self.state.shell = OnboardingShell::Dash;
                self.state.tab = DashTab::Room;
                self.state.room_sub_tab = RoomSubTab::Voice;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                UiAction::None
            }
            // Microphone: chrome icon (either state) and the Voice panel button.
            WidgetId::Mic | WidgetId::MicOff | WidgetId::VoiceMicToggle => {
                if !self.state.room_tab_allowed() {
                    // The mic only exists inside a room (a new voice bus starts muted anyway).
                    self.state.worlds_status = "Join a room to use the microphone".into();
                    self.state.home_status = "Join a room to use the microphone".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                UiAction::Voice(VoiceUiOp::ToggleMic)
            }
            WidgetId::VoiceShieldToggle => UiAction::Voice(VoiceUiOp::ToggleShield),
            WidgetId::VoiceVolumeDec => {
                UiAction::Voice(VoiceUiOp::VolumeStep(-voice_ui::VOLUME_STEP_PCT))
            }
            WidgetId::VoiceVolumeInc => {
                UiAction::Voice(VoiceUiOp::VolumeStep(voice_ui::VOLUME_STEP_PCT))
            }
            WidgetId::VoiceMuteSelected if self.state.voice_selected.is_some() => {
                UiAction::Voice(VoiceUiOp::ToggleMuteSelected)
            }
            WidgetId::VoiceBlockSelected if self.state.voice_selected.is_some() => {
                UiAction::Voice(VoiceUiOp::ToggleBlockSelected)
            }
            WidgetId::VoiceMuteSelected | WidgetId::VoiceBlockSelected => UiAction::None,
            WidgetId::VoicePeerRow0
            | WidgetId::VoicePeerRow1
            | WidgetId::VoicePeerRow2
            | WidgetId::VoicePeerRow3
            | WidgetId::VoicePeerRow4
            | WidgetId::VoicePeerRow5 => {
                let picked = dash::voice_peer_row_index(hit)
                    .and_then(|i| self.state.voice.peers.get(i))
                    .map(|p| p.sub.clone());
                if let Some(sub) = picked {
                    // Clicking the selected row again clears the selection.
                    self.state.voice_selected =
                        if self.state.voice_selected.as_deref() == Some(sub.as_str()) {
                            None
                        } else {
                            Some(sub)
                        };
                    self.rebuild();
                }
                UiAction::None
            }
            // x0154 report dialog. The Send hit only exists on Confirm / a retryable failure
            // (see `dash::report`), and `ReportFlow` refuses it in any other step as well.
            WidgetId::VoiceReportOpen => UiAction::Report(ReportOp::OpenSelected),
            WidgetId::SettingsReportOpen => UiAction::Report(ReportOp::OpenPicker),
            WidgetId::ReportReason0
            | WidgetId::ReportReason1
            | WidgetId::ReportReason2
            | WidgetId::ReportReason3 => dash::report_reason_index(hit)
                .map_or(UiAction::None, |i| UiAction::Report(ReportOp::Reason(i))),
            WidgetId::ReportPick0
            | WidgetId::ReportPick1
            | WidgetId::ReportPick2
            | WidgetId::ReportPick3
            | WidgetId::ReportPick4
            | WidgetId::ReportPick5 => dash::report_pick_index(hit)
                .map_or(UiAction::None, |i| UiAction::Report(ReportOp::Pick(i))),
            WidgetId::ReportPagePrev => UiAction::Report(ReportOp::PagePrev),
            WidgetId::ReportPageNext => UiAction::Report(ReportOp::PageNext),
            WidgetId::ReportToggleTarget => UiAction::Report(ReportOp::ToggleTarget),
            WidgetId::ReportToggleOwn => UiAction::Report(ReportOp::ToggleOwn),
            WidgetId::ReportReview => UiAction::Report(ReportOp::Review),
            WidgetId::ReportBack => UiAction::Report(ReportOp::Back),
            WidgetId::ReportSend => UiAction::Report(ReportOp::Send),
            WidgetId::ReportClose => UiAction::Report(ReportOp::Close),
            WidgetId::ReportKeepLeave => UiAction::ReportKeepAndLeave,
            WidgetId::ReportDiscardDraft => UiAction::Report(ReportOp::DiscardDraft),
            WidgetId::WorldsRefresh => UiAction::WorldsRefresh,
            // x014a: explicit consent only; the flow sends the version currently displayed.
            WidgetId::TosReconsentAgree => UiAction::TosReconsentAccept,
            WidgetId::TosReconsentClose => {
                self.state.tos_reconsent = None;
                let status = "Terms of Service not accepted - rooms stay locked until you agree";
                self.state.home_status = status.into();
                self.state.worlds_status = status.into();
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            // Catalog UI removed; filter/row ids kept for WidgetId exhaustiveness only.
            WidgetId::WorldsFilterAll | WidgetId::WorldsFilterMine => UiAction::None,
            WidgetId::WorldsCreate | WidgetId::HomeNewWorld | WidgetId::MainHubCreateWorld => {
                if !self.state.server_operator {
                    self.state.home_status =
                        "Enable Server Operator in Settings to create or host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                // Mint a fresh room_id so Start creates DemoScene - do not reuse `local`
                // (existing rooms keep take-out/despawn history in world DB).
                self.state.home_room_id = dash::fresh_create_room_id();
                // x0148: each Create starts at the safest band; adults opt up explicitly.
                self.state.home_content_rating = ContentRating::AllAges;
                self.state.home_create_open = true;
                self.state.tab = DashTab::Home;
                self.state.shell = OnboardingShell::Dash;
                self.state
                    .focus_home_field(crate::system_ui::HomeField::SessionName);
                self.state.home_status = format!(
                    "New room_id={} - pick access, then Start (DemoScene)",
                    self.state.home_room_id
                );
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeOpenWorlds => {
                if self.block_nav_while_session("Leave session before opening Main hub") {
                    return UiAction::None;
                }
                self.clear_settings_room_focus();
                self.state.home_create_open = false;
                self.state.tab = DashTab::Home;
                self.state.shell = OnboardingShell::MainHub;
                self.state.main_hub_tab = MainHubTab::Participation;
                self.state.home_status = "Main hub - join a session or organize a world".into();
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::WorldsRefresh
            }
            WidgetId::WorldsJoinGuest => UiAction::WorldsJoinGuest,
            WidgetId::WorldsHostRoom => {
                if !self.state.server_operator {
                    self.state.home_status = "Enable Server Operator in Settings to host".into();
                    self.state.worlds_status = self.state.home_status.clone();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    UiAction::WorldsHostRoom
                }
            }
            WidgetId::WorldsHostRescue => {
                if !self.state.server_operator {
                    self.state.worlds_status =
                        "Enable Server Operator in Settings to host this room".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    UiAction::WorldsHostRescue
                }
            }
            WidgetId::WorldsTakeover => {
                if !self.state.server_operator {
                    self.state.worlds_status =
                        "Enable Server Operator in Settings to take over host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    UiAction::WorldsTakeover
                }
            }
            WidgetId::WorldsLeave | WidgetId::SessionEnterCancel => UiAction::WorldsLeave,
            WidgetId::SessionEnterBlocker => UiAction::None,
            WidgetId::WorldsRejoin => UiAction::WorldsRejoin,
            // Catalog UI removed; row ids kept for WidgetId exhaustiveness only.
            WidgetId::WorldsRow0
            | WidgetId::WorldsRow1
            | WidgetId::WorldsRow2
            | WidgetId::WorldsRow3
            | WidgetId::WorldsRow4
            | WidgetId::WorldsRow5
            | WidgetId::WorldsRow6
            | WidgetId::WorldsRow7 => UiAction::None,
            WidgetId::InventoryRefresh => UiAction::InventoryRefresh,
            WidgetId::InventoryTakeOut => UiAction::InventoryTakeOut,
            WidgetId::InventoryPutBack => UiAction::InventoryPutBack,
            WidgetId::InventoryDespawn => UiAction::InventoryDespawn,
            WidgetId::RoomSaveChanges => UiAction::RoomSaveChanges,
            WidgetId::RoomKickSubField => {
                if self.state.room_kick_ui_enabled() {
                    self.state.focus_home_field(HomeField::KickSub);
                    self.mark_dash_form_dirty();
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::RoomKickSubmit => {
                if !self.state.room_kick_ui_enabled() {
                    return UiAction::None;
                }
                if self.state.room_kick_sub.trim().is_empty() {
                    self.state.room_kick_status = "Enter a target sub to kick".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                UiAction::RoomKick
            }
            WidgetId::InventoryRow0
            | WidgetId::InventoryRow1
            | WidgetId::InventoryRow2
            | WidgetId::InventoryRow3
            | WidgetId::InventoryRow4
            | WidgetId::InventoryRow5
            | WidgetId::InventoryRow6
            | WidgetId::InventoryRow7 => {
                let idx = match hit {
                    WidgetId::InventoryRow0 => 0,
                    WidgetId::InventoryRow1 => 1,
                    WidgetId::InventoryRow2 => 2,
                    WidgetId::InventoryRow3 => 3,
                    WidgetId::InventoryRow4 => 4,
                    WidgetId::InventoryRow5 => 5,
                    WidgetId::InventoryRow6 => 6,
                    WidgetId::InventoryRow7 => 7,
                    _ => 0,
                };
                if idx < self.state.inventory_nodes.len() {
                    self.state.inventory_selected = Some(idx);
                    self.state.scene_selected.clear();
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::SceneMeshRow0
            | WidgetId::SceneMeshRow1
            | WidgetId::SceneMeshRow2
            | WidgetId::SceneMeshRow3 => {
                let idx = match hit {
                    WidgetId::SceneMeshRow0 => 0,
                    WidgetId::SceneMeshRow1 => 1,
                    WidgetId::SceneMeshRow2 => 2,
                    WidgetId::SceneMeshRow3 => 3,
                    _ => 0,
                };
                if idx < self.state.scene_meshes.len() {
                    // Toggle multi-select for put-back (x007f).
                    if let Some(pos) = self.state.scene_selected.iter().position(|&i| i == idx) {
                        self.state.scene_selected.remove(pos);
                    } else {
                        self.state.scene_selected.push(idx);
                        self.state.scene_selected.sort_unstable();
                    }
                    self.state.inventory_selected = None;
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::TabHome => {
                self.clear_settings_room_focus();
                // In-room: stay on Dash Home (hint to use Room tab); do not open MainHub.
                if self.state.session_shell_active() {
                    self.state.shell = OnboardingShell::Dash;
                    self.state.tab = DashTab::Home;
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                // XR: Desktop still in session - do not push MainHub into shared chrome.
                if self.block_nav_while_session("Leave session before opening Main hub") {
                    return UiAction::None;
                }
                if self.state.home_logged_in_as.is_some() && !self.state.home_create_open {
                    let already_hub = self.state.shell == OnboardingShell::MainHub;
                    self.state.shell = OnboardingShell::MainHub;
                    self.state.tab = DashTab::Home;
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    // Refresh catalog only when entering hub, not on every Home re-click.
                    if already_hub {
                        UiAction::None
                    } else {
                        UiAction::WorldsRefresh
                    }
                } else {
                    self.state.shell = OnboardingShell::Dash;
                    self.state.tab = DashTab::Home;
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    UiAction::None
                }
            }
            WidgetId::OperatorOfficial => {
                self.state.operator = OperatorKind::Official;
                self.advance_step1_operator()
            }
            WidgetId::OperatorFederation => {
                self.state.operator = OperatorKind::Federation;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.home_focus = None;
                self.state.field_select_all = false;
                self.state.shell = OnboardingShell::Step1FederationStub;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::Step1LocaleToggle => {
                // Mock only (x0138): flips EN/JA label; does not translate UI strings.
                self.state.step1_locale_ja = !self.state.step1_locale_ja;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.home_focus = None;
                self.state.field_select_all = false;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustom => {
                self.state.operator = OperatorKind::Custom;
                self.advance_step1_operator()
            }
            WidgetId::OperatorCustomHost => {
                // Edit host without leaving Step1; Enter advances (on_home_enter).
                self.state.operator = OperatorKind::Custom;
                self.state.focus_custom_host();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAdvanced => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = !self.state.custom_advanced_open;
                if self.state.custom_advanced_open && !self.state.custom_endpoints_manual {
                    self.state.refresh_custom_endpoints_from_host();
                }
                if !self.state.custom_advanced_open {
                    self.state.custom_endpoint_focus = None;
                }
                self.state.home_focus = None;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAuth => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Auth);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomWorld => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::World);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomAssets => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state
                    .focus_custom_endpoint(CustomEndpointField::Assets);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorCustomRelay => {
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Relay);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::OperatorRecentConnect0
            | WidgetId::OperatorRecentConnect1
            | WidgetId::OperatorRecentConnect2
            | WidgetId::OperatorRecentConnect3
            | WidgetId::OperatorRecentConnect4
            | WidgetId::OperatorRecentConnect5
            | WidgetId::OperatorRecentConnect6
            | WidgetId::OperatorRecentConnect7 => {
                let idx = match hit {
                    WidgetId::OperatorRecentConnect0 => 0,
                    WidgetId::OperatorRecentConnect1 => 1,
                    WidgetId::OperatorRecentConnect2 => 2,
                    WidgetId::OperatorRecentConnect3 => 3,
                    WidgetId::OperatorRecentConnect4 => 4,
                    WidgetId::OperatorRecentConnect5 => 5,
                    WidgetId::OperatorRecentConnect6 => 6,
                    WidgetId::OperatorRecentConnect7 => 7,
                    _ => unreachable!("recent connect arm"),
                };
                self.connect_recent_profile(idx)
            }
            WidgetId::OperatorRecentDelete0
            | WidgetId::OperatorRecentDelete1
            | WidgetId::OperatorRecentDelete2
            | WidgetId::OperatorRecentDelete3
            | WidgetId::OperatorRecentDelete4
            | WidgetId::OperatorRecentDelete5
            | WidgetId::OperatorRecentDelete6
            | WidgetId::OperatorRecentDelete7 => {
                let idx = match hit {
                    WidgetId::OperatorRecentDelete0 => 0,
                    WidgetId::OperatorRecentDelete1 => 1,
                    WidgetId::OperatorRecentDelete2 => 2,
                    WidgetId::OperatorRecentDelete3 => 3,
                    WidgetId::OperatorRecentDelete4 => 4,
                    WidgetId::OperatorRecentDelete5 => 5,
                    WidgetId::OperatorRecentDelete6 => 6,
                    WidgetId::OperatorRecentDelete7 => 7,
                    _ => unreachable!("recent delete arm"),
                };
                self.delete_recent_profile(idx)
            }
            // NEXT removed — Connect buttons advance. Id kept for exhaustiveness.
            WidgetId::Step1Next | WidgetId::Step1Back => UiAction::None,
            WidgetId::FederationStubBack => {
                self.state.shell = OnboardingShell::Step1Operator;
                self.state.operator = OperatorKind::Official;
                self.state.home_focus = None;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.custom_endpoints_manual = false;
                self.state.custom_advanced_open = false;
                self.state.refresh_custom_endpoints_from_host();
                self.state.field_select_all = false;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::Step2Back => {
                self.state.shell = OnboardingShell::Step1Operator;
                // Account fields are gone; only Custom URL may accept text (#362).
                self.state.home_focus = None;
                self.state.custom_endpoint_focus = None;
                self.state.custom_host_focus = self.state.operator == OperatorKind::Custom;
                self.state.field_select_all = self.state.custom_host_focus;
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::MainTabParticipation => {
                let switched = self.state.main_hub_tab != MainHubTab::Participation;
                if switched {
                    self.state.organizing_scroll = 0.0;
                }
                self.state.main_hub_tab = MainHubTab::Participation;
                self.state.home_status = "Participation - join a public session".into();
                self.mark_dash_form_dirty();
                self.rebuild();
                // Catalog refresh only when entering Participation (Refresh button otherwise).
                if switched {
                    UiAction::WorldsRefresh
                } else {
                    UiAction::None
                }
            }
            WidgetId::MainTabOrganizing => {
                if !self.state.server_operator {
                    self.state.home_status =
                        "Enable Server Operator in Settings to organize worlds".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                let switched = self.state.main_hub_tab != MainHubTab::Organizing;
                if switched {
                    self.state.organizing_scroll = 0.0;
                }
                self.state.main_hub_tab = MainHubTab::Organizing;
                self.state.home_status = "Organizing - create or host a world".into();
                self.mark_dash_form_dirty();
                self.rebuild();
                // x0080: mine=1 catalog on enter (symmetric with Participation refresh).
                if switched {
                    UiAction::WorldsRefresh
                } else {
                    UiAction::None
                }
            }
            WidgetId::MainHubRefresh => UiAction::WorldsRefresh,
            WidgetId::MainHubJoin => UiAction::WorldsJoinGuest,
            WidgetId::MainHubHostWorld => UiAction::WorldsHostRoom,
            WidgetId::MainPublicRow0
            | WidgetId::MainPublicRow1
            | WidgetId::MainPublicRow2
            | WidgetId::MainPublicRow3
            | WidgetId::MainPublicRow4
            | WidgetId::MainPublicRow5
            | WidgetId::MainPublicRow6
            | WidgetId::MainPublicRow7 => {
                let vis = match hit {
                    WidgetId::MainPublicRow0 => 0,
                    WidgetId::MainPublicRow1 => 1,
                    WidgetId::MainPublicRow2 => 2,
                    WidgetId::MainPublicRow3 => 3,
                    WidgetId::MainPublicRow4 => 4,
                    WidgetId::MainPublicRow5 => 5,
                    WidgetId::MainPublicRow6 => 6,
                    WidgetId::MainPublicRow7 => 7,
                    _ => 0,
                };
                let list_h = self.state.worlds_catalog_list_h();
                let visible = DashState::worlds_catalog_visible_rows(list_h);
                let max_scroll = self.state.worlds_rooms.len().saturating_sub(visible);
                let start = self.state.worlds_catalog_scroll.min(max_scroll);
                let idx = start + vis;
                if let Some((room_id, ..)) = self.state.worlds_rooms.get(idx) {
                    self.state.worlds_selected = Some(room_id.clone());
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::MainMyWorldRow0
            | WidgetId::MainMyWorldRow1
            | WidgetId::MainMyWorldRow2
            | WidgetId::MainMyWorldRow3
            | WidgetId::MainMyWorldRow4
            | WidgetId::MainMyWorldRow5
            | WidgetId::MainMyWorldRow6
            | WidgetId::MainMyWorldRow7 => {
                let vis = match hit {
                    WidgetId::MainMyWorldRow0 => 0,
                    WidgetId::MainMyWorldRow1 => 1,
                    WidgetId::MainMyWorldRow2 => 2,
                    WidgetId::MainMyWorldRow3 => 3,
                    WidgetId::MainMyWorldRow4 => 4,
                    WidgetId::MainMyWorldRow5 => 5,
                    WidgetId::MainMyWorldRow6 => 6,
                    WidgetId::MainMyWorldRow7 => 7,
                    _ => 0,
                };
                let visible = DashState::WORLDS_ORGANIZING_VISIBLE_ROWS;
                let max_scroll = self.state.worlds_rooms.len().saturating_sub(visible);
                let start = self.state.worlds_catalog_scroll.min(max_scroll);
                let idx = start + vis;
                if let Some((room_id, ..)) = self.state.worlds_rooms.get(idx) {
                    self.state.worlds_selected = Some(room_id.clone());
                    self.rebuild();
                }
                UiAction::None
            }
            WidgetId::ExitClientOnly => UiAction::ExitClientOnly,
            WidgetId::ExitClientAndHost => UiAction::ExitClientAndHost,
            WidgetId::TurnModeToggle => {
                self.clear_settings_connection_focus();
                self.state.toggle_turn_mode();
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!("turn mode -> {}", self.state.turn.mode.label());
                UiAction::None
            }
            WidgetId::LaserShowInDesktopToggle => {
                self.clear_settings_connection_focus();
                self.state.laser.show_lasers_in_desktop_mode =
                    !self.state.laser.show_lasers_in_desktop_mode;
                self.mark_dash_chrome_dirty();
                self.rebuild();
                log::info!(
                    "laser show_in_desktop -> {}",
                    self.state.laser.show_lasers_in_desktop_mode
                );
                UiAction::LaserConfigChanged
            }
            WidgetId::LaserResetDefaults => {
                self.clear_settings_connection_focus();
                if self.state.laser.reset_to_defaults() {
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    log::info!("laser reset -> defaults");
                    UiAction::LaserConfigChanged
                } else {
                    UiAction::None
                }
            }
            WidgetId::LaserSmoothDec
            | WidgetId::LaserSmoothInc
            | WidgetId::LaserModStartDec
            | WidgetId::LaserModStartInc
            | WidgetId::LaserModEndDec
            | WidgetId::LaserModEndInc
            | WidgetId::LaserModExpDec
            | WidgetId::LaserModExpInc
            | WidgetId::LaserModMulDec
            | WidgetId::LaserModMulInc
            | WidgetId::LaserStickDec
            | WidgetId::LaserStickInc
            | WidgetId::LaserPrimaryMinDec
            | WidgetId::LaserPrimaryMinInc => {
                self.clear_settings_connection_focus();
                let (param, dir) = dash::laser_float_nudge(hit).expect("laser float widget");
                if self.state.laser.nudge_float(param, dir) {
                    self.mark_dash_chrome_dirty();
                    self.rebuild();
                    log::info!(
                        "laser {} -> {:.3}",
                        param.label(),
                        self.state.laser.get_float(param)
                    );
                    UiAction::LaserConfigChanged
                } else {
                    UiAction::None
                }
            }
            WidgetId::HotswitchAutoToggle => {
                self.clear_settings_connection_focus();
                // PresentationGate is SoT; surface writes Gate from UiAction.
                self.state.toggle_hotswitch_auto();
                self.rebuild();
                log::info!(
                    "hotswitch auto -> {}",
                    if self.state.hotswitch_auto {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::HotswitchAutoChanged
            }
            WidgetId::SettingsScrollUp => {
                self.state.scroll_settings_by(-48.0);
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsScrollDown => {
                self.state.scroll_settings_by(48.0);
                self.rebuild();
                UiAction::None
            }
            WidgetId::OrganizingScrollUp => {
                // Same path as wheel: body scroll, then My worlds row page at the end.
                let _ = self.scroll_organizing_with_row_fallback(-48.0);
                self.rebuild();
                UiAction::None
            }
            WidgetId::OrganizingScrollDown => {
                let _ = self.scroll_organizing_with_row_fallback(48.0);
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnSwitchFrick => self.settings_switch_frick_public(),
            WidgetId::SettingsConnRecent0
            | WidgetId::SettingsConnRecent1
            | WidgetId::SettingsConnRecent2
            | WidgetId::SettingsConnRecent3 => {
                let idx = match hit {
                    WidgetId::SettingsConnRecent0 => 0,
                    WidgetId::SettingsConnRecent1 => 1,
                    WidgetId::SettingsConnRecent2 => 2,
                    WidgetId::SettingsConnRecent3 => 3,
                    _ => unreachable!("settings recent arm"),
                };
                self.settings_switch_recent_profile(idx)
            }
            WidgetId::SettingsConnApply => {
                // Gate before mutating operator (same Leave-first / Desktop-only as Switch).
                if !self.settings_connection_change_allowed() {
                    return UiAction::None;
                }
                self.state.operator = OperatorKind::Custom;
                self.apply_settings_connection_profile()
            }
            WidgetId::SettingsConnHost => {
                if !self.settings_connection_change_allowed() {
                    return UiAction::None;
                }
                self.state.operator = OperatorKind::Custom;
                self.state.focus_custom_host();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAdvanced => {
                if !self.settings_connection_change_allowed() {
                    return UiAction::None;
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = !self.state.custom_advanced_open;
                if self.state.custom_advanced_open && !self.state.custom_endpoints_manual {
                    self.state.refresh_custom_endpoints_from_host();
                }
                if !self.state.custom_advanced_open {
                    self.state.custom_endpoint_focus = None;
                }
                self.state.home_focus = None;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAuth => {
                if !self.settings_connection_change_allowed() {
                    return UiAction::None;
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Auth);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnWorld => {
                if !self.settings_connection_change_allowed() {
                    return UiAction::None;
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::World);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnAssets => {
                if !self.settings_connection_change_allowed() {
                    return UiAction::None;
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state
                    .focus_custom_endpoint(CustomEndpointField::Assets);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::SettingsConnRelay => {
                if !self.settings_connection_change_allowed() {
                    return UiAction::None;
                }
                self.state.operator = OperatorKind::Custom;
                self.state.custom_advanced_open = true;
                self.state.focus_custom_endpoint(CustomEndpointField::Relay);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::ServerOperatorToggle => {
                self.clear_settings_connection_focus();
                self.state.server_operator = !self.state.server_operator;
                if !self.state.server_operator && self.state.main_hub_tab == MainHubTab::Organizing
                {
                    self.state.main_hub_tab = MainHubTab::Participation;
                    self.state.organizing_scroll = 0.0;
                }
                let msg = if self.state.server_operator {
                    if self.state.session_shell_active() {
                        "Server Operator ON - you can Host this room now"
                    } else {
                        "Server Operator ON - Organizing unlocked (loads this PC)"
                    }
                } else {
                    "Server Operator OFF - join-only"
                };
                self.state.home_status = msg.into();
                self.state.worlds_status = msg.into();
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                log::info!(
                    "server operator -> {}",
                    if self.state.server_operator {
                        "ON"
                    } else {
                        "OFF"
                    }
                );
                UiAction::ServerOperatorChanged
            }
            WidgetId::HomeFieldIdentifier => {
                self.state.focus_home_field(HomeField::Identifier);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldPassword => {
                let prev_focus = self.state.home_focus;
                self.state.focus_home_field(HomeField::Password);
                // Only on transition — re-click must not re-queue CancelComposition.
                self.maybe_enter_secret_focus(prev_focus);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldPasswordConfirm => {
                let prev_focus = self.state.home_focus;
                self.state.focus_home_field(HomeField::PasswordConfirm);
                self.maybe_enter_secret_focus(prev_focus);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldUsername => {
                self.state.focus_home_field(HomeField::Username);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldEmail => {
                self.state.focus_home_field(HomeField::Email);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeFieldBirthday => {
                self.state.focus_home_field(HomeField::Birthday);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeRememberMe => {
                self.state.home_remember_me = !self.state.home_remember_me;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeTosAgreed => {
                self.state.home_tos_agreed = !self.state.home_tos_agreed;
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeModeLogin => {
                self.state.home_mode = HomeMode::Login;
                self.state.focus_home_field(HomeField::Identifier);
                // Do not carry Register checkbox / confirm password across mode switches.
                self.state.home_tos_agreed = false;
                self.state.home_password_confirm.clear();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeModeRegister => {
                self.state.home_mode = HomeMode::Register;
                self.state.focus_home_field(HomeField::Username);
                self.state.home_tos_agreed = false;
                self.state.home_password_confirm.clear();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeSubmit => self.home_submit_action(),
            WidgetId::ChromeLoginRegister => {
                self.clear_settings_room_focus();
                self.state.home_create_open = false;
                self.state.home_mode = HomeMode::Login;
                self.state.home_password_confirm.clear();
                self.state.tab = DashTab::Home;
                self.state.focus_home_field(HomeField::Identifier);
                if self.state.shell == OnboardingShell::Step1Operator
                    || self.state.shell == OnboardingShell::Step1FederationStub
                {
                    // Reach auth after connection pick; apply Official/Custom endpoints on Desktop.
                    if self.state.operator == OperatorKind::Federation {
                        self.state.home_status =
                            "Federation is not available yet - use FRICK public or Direct connect"
                                .into();
                        self.mark_dash_form_dirty();
                        self.rebuild();
                        return UiAction::None;
                    }
                    // Same Official/Custom cleanup + Apply as Connect buttons (x0127).
                    return self.advance_step1_operator();
                }
                self.state.shell = OnboardingShell::Step2Auth;
                self.state.home_status = "Sign in or create an account".into();
                self.mark_dash_logic_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeLogout | WidgetId::ChromeLogout => {
                self.state.home_create_open = false;
                self.state.shell = OnboardingShell::Step1Operator;
                self.state.home_focus = None;
                self.state.custom_host_focus = false;
                self.state.custom_endpoint_focus = None;
                self.state.field_select_all = false;
                self.mark_dash_logic_dirty();
                UiAction::AuthLogout
            }
            WidgetId::HomeCreateBack => {
                self.state.home_create_open = false;
                self.state.home_focus = None;
                self.state.field_select_all = false;
                self.state.tab = DashTab::Home;
                self.state.shell = OnboardingShell::MainHub;
                self.state.main_hub_tab = if self.state.server_operator {
                    MainHubTab::Organizing
                } else {
                    MainHubTab::Participation
                };
                self.state.home_status = if self.state.server_operator {
                    "Create cancelled - organize a world or go back to Participation".into()
                } else {
                    "Create cancelled - enable Server Operator in Settings to organize".into()
                };
                self.mark_dash_chrome_dirty();
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeCreateName => {
                self.state.focus_home_field(HomeField::SessionName);
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HomeTemplateGrid => UiAction::None,
            WidgetId::HomeStartSession | WidgetId::SettingsStartSession => {
                self.clear_settings_connection_focus();
                if self.state.session_shell_active() {
                    self.state.home_status =
                        "Leave room from the Room tab before Advanced Start / Join".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else if !self.state.server_operator {
                    self.state.home_status =
                        "Enable Server Operator in Settings to start a host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    // Desktop runs HTTP; XR (home_session_actions_enabled=false) delegates (x0123).
                    UiAction::StartSession
                }
            }
            WidgetId::HomeJoinRoom | WidgetId::SettingsJoinRoom => {
                self.clear_settings_connection_focus();
                if self.state.session_shell_active() {
                    self.state.home_status =
                        "Leave room from the Room tab before Advanced Start / Join".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                } else {
                    // Desktop runs HTTP; XR (home_session_actions_enabled=false) delegates (x0124).
                    UiAction::JoinRoom
                }
            }
            WidgetId::SettingsRoomId => {
                if self.state.home_logged_in_as.is_some() {
                    self.state.focus_home_field(HomeField::RoomId);
                } else {
                    self.clear_settings_room_focus();
                }
                self.mark_dash_form_dirty();
                self.rebuild();
                UiAction::None
            }
            WidgetId::HierarchyScrollUp => {
                self.clear_settings_connection_focus();
                self.state.hierarchy_scroll = self.state.hierarchy_scroll.saturating_sub(1);
                // Surface: pull_hierarchy + pull_epoch_xray -> rebuild.
                UiAction::HierarchyRelayout
            }
            WidgetId::HierarchyScrollDown => {
                self.clear_settings_connection_focus();
                self.state.hierarchy_scroll = self.state.hierarchy_scroll.saturating_add(1);
                UiAction::HierarchyRelayout
            }
            WidgetId::HierarchyCollapse => {
                self.clear_settings_connection_focus();
                let Some(row) = self.state.hierarchy_selected else {
                    return UiAction::None;
                };
                let has_children = self
                    .state
                    .hierarchy_rows
                    .iter()
                    .find(|r| r.row_id == row)
                    .is_some_and(|r| r.has_children);
                if !has_children {
                    return UiAction::None;
                }
                UiAction::HierarchyCollapseToggle(row)
            }
            WidgetId::HierarchyRow0
            | WidgetId::HierarchyRow1
            | WidgetId::HierarchyRow2
            | WidgetId::HierarchyRow3
            | WidgetId::HierarchyRow4
            | WidgetId::HierarchyRow5
            | WidgetId::HierarchyRow6
            | WidgetId::HierarchyRow7 => {
                self.clear_settings_connection_focus();
                let idx = match hit {
                    WidgetId::HierarchyRow0 => 0,
                    WidgetId::HierarchyRow1 => 1,
                    WidgetId::HierarchyRow2 => 2,
                    WidgetId::HierarchyRow3 => 3,
                    WidgetId::HierarchyRow4 => 4,
                    WidgetId::HierarchyRow5 => 5,
                    WidgetId::HierarchyRow6 => 6,
                    WidgetId::HierarchyRow7 => 7,
                    _ => 0,
                };
                if let Some(row) = self.state.hierarchy_rows.get(idx) {
                    self.state.hierarchy_selected = Some(row.row_id);
                    UiAction::HierarchyRelayout
                } else {
                    UiAction::None
                }
            }
            // Access-level widgets handled above via `access_level_from_widget`.
            WidgetId::HomeAccessPrivate
            | WidgetId::HomeAccessLan
            | WidgetId::HomeAccessFriends
            | WidgetId::HomeAccessFriendsPlus
            | WidgetId::HomeAccessFollowers
            | WidgetId::HomeAccessFollowersPlus
            | WidgetId::HomeAccessPublic
            // x0148: content-rating widgets handled above via `rating_from_widget`.
            | WidgetId::HomeRatingAllAges
            | WidgetId::HomeRatingAdultSocial
            | WidgetId::HomeRatingNsfw => UiAction::None,
            WidgetId::Hearing
            | WidgetId::SyncBadge // retired from top chrome (x0140)
            | WidgetId::SettingsPlaceholder => {
                log::info!("system_ui stub click");
                UiAction::None
            }
        }
    }

    fn clear_settings_connection_focus(&mut self) {
        if self.state.custom_host_focus || self.state.custom_endpoint_focus.is_some() {
            self.state.custom_host_focus = false;
            self.state.custom_endpoint_focus = None;
            self.state.field_select_all = false;
            self.mark_dash_form_dirty();
        }
    }

    fn clear_settings_room_focus(&mut self) {
        let mut dirty = false;
        if self.state.home_focus == Some(HomeField::RoomId) {
            self.state.home_focus = None;
            dirty = true;
        }
        // Leaving Settings must not leave connection-edit focus accepting text (x0129).
        if self.state.custom_host_focus || self.state.custom_endpoint_focus.is_some() {
            self.state.custom_host_focus = false;
            self.state.custom_endpoint_focus = None;
            dirty = true;
        }
        if dirty {
            self.state.field_select_all = false;
            self.mark_dash_form_dirty();
        }
    }

    /// Settings Advanced room_id field is editable only while that tab is active.
    fn allows_settings_room_edit(&self) -> bool {
        self.state.shell == OnboardingShell::Dash
            && self.state.tab == DashTab::Settings
            && self.state.home_focus == Some(HomeField::RoomId)
    }

    /// True when a focused field can accept typed / IME text (SSoT · x00fa).
    ///
    /// [`wants_ime`] and [`on_text_input`] both use this so IME allow and accept stay aligned.
    pub fn accepts_text_input(&self) -> bool {
        focus::accepts_text_input(&self.state)
    }

    /// True when Desktop should `set_ime_allowed(true)` (any focus path · x00fa / P0-1).
    ///
    /// Secret fields stay IME-off so credentials never enter OS composition / SendInput.
    pub fn wants_ime(&self) -> bool {
        focus::wants_ime(&self.state)
    }

    /// Current IME preedit string (empty when idle). Underline paint is non-guarantee.
    pub fn ime_preedit(&self) -> &str {
        &self.ime_preedit
    }

    /// winit `Ime::Preedit` — keep composition text; `_cursor` reserved for caret.
    ///
    /// Secret focus rejects composition entirely (late Preedit after Cancel · P0-1).
    pub fn on_ime_preedit(&mut self, text: &str, _cursor: Option<(usize, usize)>) {
        if !self.accepts_text_input() || self.focus_is_secret() {
            let had_paint = !self.ime_preedit.is_empty()
                || !self.state.ime_preedit_paint.is_empty()
                || self.candidates.visible;
            self.clear_ime_paint();
            if had_paint {
                self.rebuild();
            }
            return;
        }
        if self.ime_preedit != text {
            self.ime_preedit = text.to_string();
            self.rebuild();
        }
    }

    /// winit `Ime::Commit` — clear preedit and append to the focused field.
    ///
    /// Secret focus drops Commit without writing (race after Cancel / Tab · P0-1).
    pub fn on_ime_commit(&mut self, text: &str) {
        self.ime_preedit.clear();
        self.candidates.clear();
        self.candidates_view.clear();
        if text.is_empty() || !self.accepts_text_input() || self.focus_is_secret() {
            self.rebuild();
            return;
        }
        self.on_text_input(text);
    }

    /// winit `Ime::Disabled` / focus lost — drop composition without committing.
    pub fn on_ime_disabled(&mut self) {
        let had_paint = !self.ime_preedit.is_empty()
            || !self.state.ime_preedit_paint.is_empty()
            || self.candidates.visible;
        self.ime_preedit.clear();
        self.state.ime_preedit_paint.clear();
        self.candidates.clear();
        self.candidates_view.clear();
        if had_paint {
            self.rebuild();
        }
    }

    /// Desktop text into focused Home / onboarding field (ignored when not editable).
    pub fn on_text_input(&mut self, text: &str) {
        if !self.accepts_text_input() {
            return;
        }
        self.state.append_home_text(text);
        self.mark_dash_form_dirty();
        self.rebuild();
    }

    /// Ctrl/Cmd+A — select the active editable field for replace-on-type (#362).
    pub fn on_select_all(&mut self) {
        if !self.accepts_text_input() {
            return;
        }
        if self.state.select_all_focused_field() {
            self.mark_dash_form_dirty();
            self.rebuild();
        }
    }

    pub fn on_home_backspace(&mut self) {
        if !self.accepts_text_input() {
            return;
        }
        // RoomId must not be edited from Home (invisible) even if focus leaked.
        if self.state.home_focus == Some(HomeField::RoomId) && !self.allows_settings_room_edit() {
            return;
        }
        if self.state.home_focus == Some(HomeField::KickSub)
            && !(self.state.shell == OnboardingShell::Dash
                && self.state.tab == DashTab::Room
                && self.state.room_sub_tab == RoomSubTab::Users)
        {
            return;
        }
        self.state.home_backspace();
        self.mark_dash_form_dirty();
        self.rebuild();
    }

    pub fn on_home_tab_key(&mut self) {
        if !self.state.open || self.state.report.modal.is_some() {
            return;
        }
        if !matches!(
            self.state.shell,
            OnboardingShell::Step2Auth | OnboardingShell::Dash
        ) || (self.state.shell == OnboardingShell::Dash && self.state.tab != DashTab::Home)
        {
            return;
        }
        // Hub: cycle is a no-op (see DashState::cycle_home_focus).
        let prev_focus = self.state.home_focus;
        self.state.cycle_home_focus();
        // Tab → Password must cancel composition just like Password click (P0-1).
        self.maybe_enter_secret_focus(prev_focus);
        self.mark_dash_form_dirty();
        self.rebuild();
    }

    /// Enter on Home/Step2: login/register when signed out; Start session on create panel.
    pub fn on_home_enter(&mut self) -> UiAction {
        // Enter must not fire a page action hidden under the report dialog (x0154).
        if !self.state.open || self.state.report.modal.is_some() {
            return UiAction::None;
        }
        if self.state.shell == OnboardingShell::Step1Operator
            && self.state.operator != OperatorKind::Federation
        {
            // Same Official/Custom cleanup + Apply as Connect buttons (x0127).
            return self.advance_step1_operator();
        }
        if !matches!(
            self.state.shell,
            OnboardingShell::Step2Auth | OnboardingShell::Dash
        ) || (self.state.shell == OnboardingShell::Dash && self.state.tab != DashTab::Home)
        {
            return UiAction::None;
        }
        if self.state.home_logged_in_as.is_some() {
            if self.state.home_create_open {
                if !self.state.server_operator {
                    self.state.home_status =
                        "Enable Server Operator in Settings to start a host".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return UiAction::None;
                }
                // Desktop runs HTTP; XR delegates via PresentationGate (x0123).
                return UiAction::StartSession;
            }
            return UiAction::None;
        }
        self.home_submit_action()
    }

    /// Signed-out Submit / Enter: Login, or Register once both password fields agree (#503).
    ///
    /// Checked here, not in Desktop `auth_register`: `home_password_confirm` is per-surface,
    /// so on an XR hand-off Desktop's confirm is empty and would reject every valid register.
    /// Both-empty counts as equal; an empty password is rejected by the auth server.
    /// On mismatch both fields are cleared (masked, so the user cannot tell which is wrong)
    /// and focus returns to Password.
    fn home_submit_action(&mut self) -> UiAction {
        match self.state.home_mode {
            HomeMode::Login => UiAction::AuthLogin,
            HomeMode::Register => {
                if self.state.home_password == self.state.home_password_confirm {
                    UiAction::AuthRegister
                } else {
                    self.state.home_password.clear();
                    self.state.home_password_confirm.clear();
                    let prev_focus = self.state.home_focus;
                    self.state.focus_home_field(HomeField::Password);
                    self.maybe_enter_secret_focus(prev_focus);
                    self.state.home_status =
                        "Passwords do not match - enter both password fields again".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    UiAction::None
                }
            }
        }
    }

    /// Tick clock / FPS labels while Dash is open (paint is SpatialLensGpu).
    ///
    /// If `open` but chrome was never rebuilt (e.g. surface set `open = true` only),
    /// seed the clock into state and rebuild **once** so pack/hit share a layout (x00ff).
    /// Avoids `set_time_now` immediately re-rebuilding chrome on the recovery frame.
    pub fn prepare_dash_frame(&mut self) {
        if self.state.open && self.chrome_view.paint.prims.is_empty() {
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
    /// Home tab: POST login (session only; no auto-join - x0037).
    AuthLogin,
    /// Home tab: POST register (session only; no auto-join - x0037).
    AuthRegister,
    /// Home tab: logout + leave room locally (x0018).
    AuthLogout,
    /// Create panel / Settings Advanced: ensure visibility + local host when Applied (x0037 / x007c).
    StartSession,
    /// Settings Advanced: guest join fixed `home_room_id` (Waiting shell - x007c Phase 4).
    JoinRoom,
    /// Settings: VR hotswitch auto toggled (surface writes PresentationGate).
    HotswitchAutoChanged,
    /// Settings: Server Operator toggled (persist to onboarding prefs).
    ServerOperatorChanged,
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
    /// Inventory: despawn selected scene mesh via host control plane (x007b).
    InventoryDespawn,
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
    /// Hierarchy scroll / row select: surface pull_hierarchy + pull_epoch_xray -> rebuild.
    HierarchyRelayout,
    /// Toggle collapse for `row_id` on EpochViewState, then same as HierarchyRelayout.
    HierarchyCollapseToggle(u32),
    /// Voice panel / chrome mic button (x0152). Applied against `SharedState::voice` by whichever
    /// surface received the click (Desktop and XR both can; no peer round-trip).
    Voice(VoiceUiOp),
    /// Voice report dialog button (x0154); applied against `SharedState::voice.reports` by
    /// whichever surface received the click. Only its Send step reaches the network.
    Report(ReportOp),
    /// "Keep audio for report and leave room" (x0154): keep the target's audio as the explicit
    /// draft, then Leave exactly like [`Self::WorldsLeave`].
    ReportKeepAndLeave,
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
mod tests {
    use super::*;
    use crate::content_rating::AgeTier;
    use crate::spatial_lens::InteractionLaserConfig;
    use crate::system_ui::layout::Rect;

    fn page_hit_rect(ui: &SystemUi, id: WidgetId) -> Option<Rect> {
        ui.page_overlay()?
            .hits
            .iter()
            .find(|hit| hit.widget == id)
            .map(|hit| {
                let [x, y, w, h] = hit.rect;
                Rect::new(x, y, w, h)
            })
    }

    fn page_has_hit(ui: &SystemUi, id: WidgetId) -> bool {
        page_hit_rect(ui, id).is_some()
    }

    /// Scroll Settings from the top in wheel-sized steps until `id` has a hit (the Safety block
    /// of x0154 lengthens the page, so "scrolled to the very bottom" no longer shows every row).
    fn scroll_settings_until_hit(ui: &mut SystemUi, id: WidgetId) {
        ui.state.scroll_settings_by(-ui.state.settings_max_scroll());
        ui.rebuild();
        while ui.state.settings_scroll < ui.state.settings_max_scroll() {
            let visible = ui
                .settings_overlay()
                .is_some_and(|v| v.hits.iter().any(|hit| hit.widget == id));
            if visible {
                return;
            }
            ui.state.scroll_settings_by(48.0);
            ui.rebuild();
        }
    }

    fn ui_with_report_modal() -> SystemUi {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        // A text field of the page underneath holds focus when the dialog opens.
        ui.state.home_focus = Some(HomeField::RoomId);
        let ring = std::sync::Arc::new(Mutex::new(alchemy_voice_clip::VoiceClipRingBuffer::new(
            alchemy_voice_clip::VoiceClipConfig::default(),
        )));
        let flow = crate::voice_report::ReportFlow::new(ring);
        let now = std::time::Instant::now();
        flow.open(None, now);
        ui.state.report = flow.snapshot("http://w", now);
        ui.rebuild();
        ui
    }

    #[test]
    fn report_dialog_blocks_typing_scrolling_and_enter_behind_it() {
        let mut ui = ui_with_report_modal();
        assert!(ui.state.report.modal.is_some());
        assert!(!ui.accepts_text_input(), "no text reaches a hidden field");
        assert!(!ui.wants_ime());
        let before = ui.state.settings_scroll;
        ui.on_scroll(480.0, 270.0, 200.0);
        assert_eq!(ui.state.settings_scroll, before);
        assert_eq!(ui.on_home_enter(), UiAction::None);
    }

    #[test]
    fn a_bottom_tab_press_dismisses_the_report_dialog_instead_of_navigating() {
        let mut ui = ui_with_report_modal();
        // A tab other than the current one: navigating would change `state.tab`.
        let rect = chrome_hit_rect(&ui, WidgetId::TabHome).expect("home tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::Report(ReportOp::Close));
        assert_eq!(
            ui.state.tab,
            DashTab::Settings,
            "the hidden tab is untouched"
        );
    }

    fn chrome_has_hit(ui: &SystemUi, id: WidgetId) -> bool {
        ui.chrome_overlay()
            .map(|c| c.hits.iter().any(|hit| hit.widget == id))
            .unwrap_or(false)
    }

    fn chrome_hit_rect(ui: &SystemUi, id: WidgetId) -> Option<Rect> {
        ui.chrome_overlay()?
            .hits
            .iter()
            .find(|hit| hit.widget == id)
            .map(|hit| {
                let [x, y, w, h] = hit.rect;
                Rect::new(x, y, w, h)
            })
    }

    fn chrome_label_contains(ui: &SystemUi, needle: &str) -> bool {
        ui.chrome_overlay()
            .map(|c| {
                c.meta.iter().any(|m| {
                    m.label
                        .as_ref()
                        .is_some_and(|l| l.text.as_str().contains(needle))
                })
            })
            .unwrap_or(false)
    }

    #[test]
    fn on_pointer_sets_hover_on_open_dash() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Exit;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let hit = ui
            .page_overlay()
            .expect("exit overlay")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::ExitClientAndHost)
            .cloned()
            .expect("exit hit");
        let id = hit.widget;
        let [x, y, _, _] = hit.rect;
        ui.on_pointer(x + 1.0, y + 1.0, false);
        assert_eq!(ui.state.hover, Some(id));
        ui.on_pointer(x + 1.0, y + 1.0, true);
        assert_eq!(ui.state.pressed, Some(id));
        ui.clear_pointer();
        assert_eq!(ui.state.hover, None);
        assert_eq!(ui.state.pressed, None);
    }

    #[test]
    fn ime_preedit_and_commit_into_home_field() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_focus = Some(HomeField::Identifier);
        ui.state.home_logged_in_as = None;
        assert!(ui.accepts_text_input());
        assert_eq!(ui.wants_ime(), ui.accepts_text_input());
        ui.on_ime_preedit("あ", Some((0, 1)));
        assert_eq!(ui.ime_preedit(), "あ");
        ui.on_ime_commit("亜");
        assert!(ui.ime_preedit().is_empty());
        assert!(ui.state.home_identifier.contains('亜'));
        ui.on_ime_disabled();
        assert!(ui.ime_preedit().is_empty());
    }

    #[test]
    fn step1_enter_grants_ime_via_accepts_text_input() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.home_session_actions_enabled = true;
        ui.state.home_focus = Some(HomeField::Identifier);
        let _ = ui.on_home_enter();
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
        assert_eq!(ui.state.home_focus, Some(HomeField::Identifier));
        assert!(
            ui.wants_ime(),
            "Enter→Step2 must enable IME without a click"
        );
    }

    #[test]
    fn home_tab_has_submit_and_bottom_tab() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(chrome_has_hit(&ui, WidgetId::TabHome));
        assert!(ui
            .page_overlay()
            .expect("home overlay")
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeSubmit));
        ui.state.focus_home_field(HomeField::Identifier);
        // Transition selects all on an empty field; typing still appends after clear.
        ui.state.append_home_text("alice");
        assert_eq!(ui.state.home_identifier, "alice");
    }

    #[test]
    fn step1_stepper_label_gaps() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let overlay = ui.page_overlay().expect("step1");
        let mut steps = Vec::new();
        for want in ["1 Server", "2 Sign in", "3 Home"] {
            let rect = overlay
                .meta
                .iter()
                .zip(overlay.paint.prims.iter())
                .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == want))
                .map(|(_, p)| p.rect)
                .unwrap_or_else(|| panic!("missing stepper label {want}"));
            steps.push((want, rect));
        }
        // Fixed min_w columns with row gap(3)=12dp (no · separators).
        let min_gap = alchemy_ui_core::Theme::DEFAULT.space.get(3);
        for i in 0..2 {
            let gap = steps[i + 1].1[0] - (steps[i].1[0] + steps[i].1[2]);
            assert!(
                gap + 1e-3 >= min_gap,
                "step {}→{} gap {gap} too small (want >= {min_gap}); steps={steps:?}",
                i + 1,
                i + 2
            );
        }
        for (_, r) in &steps {
            assert!(
                r[2] >= 80.0,
                "step column should use min_w≈84, got width {}",
                r[2]
            );
        }
        assert!(
            !overlay
                .meta
                .iter()
                .any(|m| { m.label.as_ref().is_some_and(|l| l.text.as_str() == "·") }),
            "stepper must not show · separators"
        );
    }

    #[test]
    fn step1_shows_connection_list_without_next() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(page_has_hit(&ui, WidgetId::OperatorOfficial));
        assert!(page_has_hit(&ui, WidgetId::OperatorCustom));
        assert!(page_has_hit(&ui, WidgetId::OperatorCustomHost));
        assert!(page_has_hit(&ui, WidgetId::OperatorFederation));
        assert!(!page_has_hit(&ui, WidgetId::Step1Next));
        assert!(!page_has_hit(&ui, WidgetId::Step1Back));
        // x0139: bottom bar visible; Home〜Settings locked (no hit); Exit interactive.
        assert!(!chrome_has_hit(&ui, WidgetId::TabHome));
        assert!(!chrome_has_hit(&ui, WidgetId::TabInventory));
        assert!(!chrome_has_hit(&ui, WidgetId::TabRoom));
        assert!(!chrome_has_hit(&ui, WidgetId::TabSettings));
        assert!(chrome_has_hit(&ui, WidgetId::TabExit));
        let overlay = ui.page_overlay().expect("step1 overlay");
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().contains("FRICK public"))
        }));
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().contains("frick-eldy.com"))
        }));
        assert!(overlay.meta.iter().any(|m| {
            m.label.as_ref().is_some_and(|l| {
                l.text
                    .as_str()
                    .contains("You can change this later in Settings.")
            })
        }));
        assert!(!overlay.meta.iter().any(|m| {
            m.label.as_ref().is_some_and(|l| {
                let t = l.text.as_str();
                t.contains("OFFICIAL SERVER")
                    || t.contains("SELECT SERVER OPERATOR")
                    || t.contains("Create a new connection")
            })
        }));
        // Closed Direct no longer shows a ·-joined endpoint preview; Advanced holds
        // the endpoint fields. Host field still shows the default address alone.
        assert!(
            !overlay.meta.iter().any(|m| {
                m.label.as_ref().is_some_and(|l| {
                    let t = l.text.as_str();
                    t.matches(" · ").count() >= 3 && t.contains("127.0.0.1")
                })
            }),
            "closed Direct must not show ·-joined endpoint preview"
        );
        assert!(
            !overlay.meta.iter().any(|m| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str().starts_with("auth http"))
            }),
            "legacy auth http:// preview must not remain"
        );
        // x0130: default Step1 (Official selected, Advanced closed, no Recent).
        // x0135: outer floating shell_payload wraps the content.
        let card = crate::spatial_lens::glass::card_payload();
        let control = crate::spatial_lens::glass::control_payload();
        let card_selected = crate::spatial_lens::glass::card_selected_payload();
        let shell = crate::spatial_lens::glass::shell_payload(false);
        let select_border = crate::spatial_lens::glass::select_ring_border_packed();
        let shell_border = crate::spatial_lens::glass::SHELL_BORDER.packed();
        let shell_n = overlay
            .meta
            .iter()
            .filter(|m| m.rounded_payload == Some(shell) && m.border_rgba == Some(shell_border))
            .count();
        let card_idle_n = overlay
            .meta
            .iter()
            .filter(|m| m.rounded_payload == Some(card))
            .count();
        let card_sel_n = overlay
            .meta
            .iter()
            .filter(|m| {
                m.rounded_payload == Some(card_selected) && m.border_rgba == Some(select_border)
            })
            .count();
        let control_n = overlay
            .meta
            .iter()
            .filter(|m| m.rounded_payload == Some(control))
            .count();
        assert_eq!(shell_n, 1, "Step1 outer floating shell (x0135)");
        assert_eq!(card_idle_n, 1, "Direct panel uses idle card_payload");
        assert_eq!(
            card_sel_n, 1,
            "FRICK public row uses thicker cyan-border card"
        );
        assert_eq!(
            control_n, 5,
            "locale mock + host field + Connect×2 + Browse federation = 5 controls"
        );
        assert!(overlay
            .meta
            .iter()
            .any(|m| m.rounded_payload == Some(card) && m.border_rgba == Some(shell_border)));
        // x0136: Direct link + Connections server MSDF icons (not PNG placeholders).
        assert!(
            overlay.meta.iter().any(|m| m.icon == Some("link")),
            "Direct host field should show link icon"
        );
        assert!(
            overlay.meta.iter().any(|m| m.icon == Some("server")),
            "FRICK public row should show server icon"
        );
        // x0137: brand mark + stepper labels.
        assert!(
            overlay.meta.iter().any(|m| m.brand_mark),
            "Step1 header should show Alchemy brand mark"
        );
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "Alchemy")
        }));
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "1 Server")
        }));
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "2 Sign in")
        }));
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "3 Home")
        }));
        // x0138: gray locale mock + wider shell + larger mark.
        assert!(page_has_hit(&ui, WidgetId::Step1LocaleToggle));
        assert!(overlay
            .meta
            .iter()
            .any(|m| { m.label.as_ref().is_some_and(|l| l.text.as_str() == "EN") }));
        let mark_ok = overlay
            .meta
            .iter()
            .zip(overlay.paint.prims.iter())
            .any(|(m, p)| m.brand_mark && p.rect[2] >= 36.0 && p.rect[3] >= 36.0);
        assert!(mark_ok, "brand mark should be larger than x0137 (28dp)");
        let shell_w = overlay
            .meta
            .iter()
            .zip(overlay.paint.prims.iter())
            .find(|(m, _)| m.rounded_payload == Some(shell) && m.border_rgba == Some(shell_border))
            .map(|(_, p)| p.rect[2])
            .expect("shell rect");
        assert!(
            shell_w >= 700.0,
            "Step1 shell should be wider (x0138), got {shell_w}"
        );
        // Locale is far-right; stepper is centered (not locale-then-steps).
        let locale_hit = page_hit_rect(&ui, WidgetId::Step1LocaleToggle).expect("locale");
        let step3_x = overlay
            .meta
            .iter()
            .zip(overlay.paint.prims.iter())
            .find(|(m, _)| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str() == "3 Home")
            })
            .map(|(_, p)| p.rect[0])
            .expect("3 Home label");
        assert!(
            locale_hit.x > step3_x + 40.0,
            "locale mock must sit to the right of the stepper (mock: far-right)"
        );
        let shell_xy = overlay
            .meta
            .iter()
            .zip(overlay.paint.prims.iter())
            .find(|(m, _)| m.rounded_payload == Some(shell) && m.border_rgba == Some(shell_border))
            .map(|(_, p)| (p.rect[0], p.rect[2]))
            .expect("shell xy");
        let shell_right = shell_xy.0 + shell_xy.1;
        assert!(
            locale_hit.x + locale_hit.w >= shell_right - 40.0,
            "locale mock should hug the shell's right edge"
        );
        // x0135: chrome wash is translucent dim (α≈0.42), not opaque SHELL_FILL.
        let chrome = ui.chrome_overlay().expect("chrome");
        let shell_fill_a = crate::spatial_lens::glass::SHELL_FILL.rgba[3];
        let dim = chrome.paint.prims.iter().find(|p| {
            let [_, _, rw, rh] = p.rect;
            (rw - ui.state.canvas_w).abs() < 0.5 && (rh - ui.state.canvas_h).abs() < 0.5
        });
        let dim = dim.expect("Step1 chrome full-canvas wash");
        assert!(
            (dim.color.rgba[3] - 0.42).abs() < 1e-3,
            "Step1 chrome wash α must be ~0.42, got {}",
            dim.color.rgba[3]
        );
        assert!(
            dim.color.rgba[3] + 1e-3 < shell_fill_a,
            "Step1 chrome wash must be more translucent than SHELL_FILL"
        );
    }

    #[test]
    fn step1_frick_public_connect_goes_to_step2() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorOfficial).expect("frick public connect");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::ApplyOperatorEndpoints);
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
        assert_eq!(
            ui.state.operator,
            crate::operator_prefs::OperatorKind::Official
        );
        assert!(ui
            .page_overlay()
            .expect("step2 home overlay")
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::HomeSubmit));
    }

    #[test]
    fn step1_direct_connect_goes_to_step2_as_custom() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.custom_host = "192.168.1.10".into();
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::ApplyOperatorEndpoints);
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
        assert_eq!(ui.state.operator, OperatorKind::Custom);
        assert!(!ui.state.custom_endpoints_manual);
        let ep = crate::operator_prefs::endpoints_for(
            ui.state.operator,
            &ui.state.custom_host,
            ui.state.custom_endpoints_manual,
            &ui.state.custom_endpoints(),
        );
        assert_eq!(
            ep,
            crate::operator_prefs::expand_custom("192.168.1.10"),
            "Direct connect must keep expand_custom host expansion"
        );
    }

    fn step1_direct_connect_ui(host: &str) -> (SystemUi, f32, f32) {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.custom_host = host.into();
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
        (ui, rect.x + 1.0, rect.y + 1.0)
    }

    #[test]
    fn step1_direct_connect_bare_remote_host_is_https_without_confirmation() {
        let (mut ui, x, y) = step1_direct_connect_ui("example.com");
        let action = ui.on_click(x, y);
        assert_eq!(action, UiAction::ApplyOperatorEndpoints);
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
        let ep = ui.state.current_connection_endpoints();
        assert_eq!(ep.auth_url, "https://example.com");
        assert!(ui.state.cleartext_remote_pending.is_none());
    }

    #[test]
    fn step1_direct_connect_explicit_remote_http_needs_second_press() {
        let (mut ui, x, y) = step1_direct_connect_ui("http://example.com");
        let first = ui.on_click(x, y);
        assert_eq!(
            first,
            UiAction::None,
            "remote http must not connect at once"
        );
        assert_eq!(ui.state.shell, OnboardingShell::Step1Operator);
        assert!(ui.state.cleartext_remote_pending.is_some());
        assert!(ui.state.cleartext_remote_warning().is_some());
        ui.rebuild();
        // Step1 does not draw `home_status`: the warning must be painted on the page itself.
        assert!(
            page_label_contains(&ui, "Press again to confirm"),
            "blocked Connect must show a visible warning on Step1"
        );
        let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
        let second = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(second, UiAction::ApplyOperatorEndpoints);
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
        assert!(ui.state.cleartext_remote_pending.is_none());
    }

    fn page_label_contains(ui: &SystemUi, needle: &str) -> bool {
        ui.page_overlay().is_some_and(|p| {
            p.meta.iter().any(|m| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str().contains(needle))
            })
        })
    }

    #[test]
    fn step1_enter_key_on_remote_http_needs_second_press() {
        let (mut ui, _, _) = step1_direct_connect_ui("http://example.com");
        ui.state.operator = OperatorKind::Custom;
        assert_eq!(ui.on_home_enter(), UiAction::None);
        assert_eq!(ui.state.shell, OnboardingShell::Step1Operator);
        assert_eq!(ui.on_home_enter(), UiAction::ApplyOperatorEndpoints);
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
    }

    #[test]
    fn step1_recent_profile_with_remote_http_needs_second_press() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.connection_profiles = vec![crate::operator_prefs::ConnectionProfile {
            id: "auth:http://plain.example:4002".into(),
            display_name: "Plain".into(),
            auth_url: "http://plain.example:4002".into(),
            world_url: "http://plain.example:4003".into(),
            assets_url: "http://plain.example:4004".into(),
            zenoh_connect: "tcp/plain.example:7447".into(),
            last_used: 1,
        }];
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0).expect("recent connect");
        assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
        assert_eq!(ui.state.shell, OnboardingShell::Step1Operator);
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0).expect("recent connect");
        assert_eq!(
            ui.on_click(rect.x + 1.0, rect.y + 1.0),
            UiAction::ApplyOperatorEndpoints
        );
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
    }

    #[test]
    fn settings_apply_with_remote_http_needs_second_press_and_shows_warning() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_session_actions_enabled = true;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host = "http://lab.example".into();
        ui.state.refresh_custom_endpoints_from_host();
        // Recent rows push Apply well below the section header.
        ui.state.connection_profiles = (0..3)
            .map(|i| crate::operator_prefs::ConnectionProfile {
                id: format!("auth:https://r{i}.example"),
                display_name: format!("R{i}"),
                auth_url: format!("https://r{i}.example"),
                world_url: format!("https://r{i}.example"),
                assets_url: format!("https://r{i}.example"),
                zenoh_connect: format!("tls/r{i}.example:7447"),
                last_used: i as u64,
            })
            .collect();
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.scroll_settings_by(720.0);
        ui.rebuild();
        let apply = |ui: &SystemUi| {
            ui.settings_overlay()
                .expect("settings")
                .hits
                .iter()
                .find(|h| h.widget == WidgetId::SettingsConnApply)
                .map(|h| h.rect)
                .expect("apply")
        };
        let r = apply(&ui);
        assert_eq!(ui.on_click(r[0] + 1.0, r[1] + 1.0), UiAction::None);
        assert_eq!(ui.state.shell, OnboardingShell::Dash);
        ui.rebuild();
        // The warning must sit right above the Apply row (Recent rows can push Apply far
        // below the section header), not just exist somewhere in the page.
        let settings = ui.settings_overlay().expect("settings");
        let apply_rect = apply(&ui);
        let near_apply = settings
            .paint
            .prims
            .iter()
            .zip(settings.meta.iter())
            .filter(|(_, m)| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str().contains("Press again to confirm"))
            })
            .any(|(p, _)| {
                let gap = apply_rect[1] - p.rect[1];
                (0.0..=40.0).contains(&gap)
            });
        assert!(
            near_apply,
            "blocked Apply must show its warning within 40px above the Apply row"
        );
        let r = apply(&ui);
        assert_eq!(
            ui.on_click(r[0] + 1.0, r[1] + 1.0),
            UiAction::ApplyOperatorEndpoints
        );
    }

    #[test]
    fn settings_recent_use_blocked_keeps_current_and_marks_the_row() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_session_actions_enabled = true;
        ui.state.operator = OperatorKind::Official;
        ui.state.connection_profiles = vec![crate::operator_prefs::ConnectionProfile {
            id: "auth:http://plain.example:4002".into(),
            display_name: "Plain".into(),
            auth_url: "http://plain.example:4002".into(),
            world_url: "http://plain.example:4003".into(),
            assets_url: "http://plain.example:4004".into(),
            zenoh_connect: "tcp/plain.example:7447".into(),
            last_used: 1,
        }];
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.scroll_settings_by(720.0);
        ui.rebuild();
        let use_rect = |ui: &SystemUi| {
            ui.settings_overlay()
                .expect("settings")
                .hits
                .iter()
                .find(|h| h.widget == WidgetId::SettingsConnRecent0)
                .map(|h| h.rect)
                .expect("recent use")
        };
        let before = ui.state.current_connection_endpoints();
        let r = use_rect(&ui);
        assert_eq!(ui.on_click(r[0] + 1.0, r[1] + 1.0), UiAction::None);
        assert_eq!(
            ui.state.current_connection_endpoints(),
            before,
            "a blocked Use must not change what Current shows"
        );
        assert_eq!(ui.state.operator, OperatorKind::Official);
        assert!(ui.state.cleartext_remote_pending.is_some());
        ui.rebuild();
        let row_has_warning = ui
            .settings_overlay()
            .expect("settings")
            .meta
            .iter()
            .any(|m| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str().contains("Press again to confirm"))
            });
        assert!(row_has_warning, "blocked Recent row must show the warning");
        let r = use_rect(&ui);
        assert_eq!(
            ui.on_click(r[0] + 1.0, r[1] + 1.0),
            UiAction::ApplyOperatorEndpoints,
            "second Use on the same row confirms"
        );
        assert_eq!(ui.state.operator, OperatorKind::Custom);
    }

    #[test]
    fn cleartext_confirmation_does_not_survive_leaving_and_returning() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_session_actions_enabled = true;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host = "http://lab.example".into();
        ui.state.refresh_custom_endpoints_from_host();
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(ui.state.block_unconfirmed_cleartext_remote());
        ui.state.tab = DashTab::Home;
        ui.rebuild();
        assert!(ui.state.cleartext_remote_pending.is_none());
        ui.state.tab = DashTab::Settings;
        ui.rebuild();
        assert!(
            ui.state.cleartext_remote_warning().is_none(),
            "returning must not revive an old confirmation"
        );
        assert!(ui.state.block_unconfirmed_cleartext_remote());
    }

    #[test]
    fn cleartext_confirmation_is_discarded_by_edit_and_other_screen_starts_over() {
        let mut state = DashState {
            operator: OperatorKind::Custom,
            custom_host: "http://example.com".into(),
            ..DashState::default()
        };
        state.refresh_custom_endpoints_from_host();
        assert!(state.block_unconfirmed_cleartext_remote());
        assert!(state.cleartext_remote_warning().is_some());
        // Edit then revert: the earlier warning must not count as a confirmation.
        state.custom_host_focus = true;
        state.field_select_all = false;
        state.shell = OnboardingShell::Step1Operator;
        state.append_home_text("x");
        state.home_backspace();
        assert!(state.cleartext_remote_pending.is_none());
        assert!(
            state.block_unconfirmed_cleartext_remote(),
            "re-warns after edit"
        );
        // Different screen: not shown there and a press there starts over.
        state.shell = OnboardingShell::Dash;
        state.tab = DashTab::Settings;
        assert!(state.cleartext_remote_warning().is_none());
        assert!(state.block_unconfirmed_cleartext_remote());
        assert!(!state.block_unconfirmed_cleartext_remote());
    }

    #[test]
    fn step1_direct_connect_editing_host_invalidates_cleartext_confirmation() {
        let (mut ui, x, y) = step1_direct_connect_ui("http://example.com");
        assert_eq!(ui.on_click(x, y), UiAction::None);
        // Different remote host: the earlier confirmation must not carry over.
        ui.state.custom_host = "http://other.example".into();
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorCustom).expect("direct connect");
        assert_eq!(
            ui.on_click(rect.x + 1.0, rect.y + 1.0),
            UiAction::None,
            "changed endpoints need their own confirmation"
        );
        assert_eq!(ui.state.shell, OnboardingShell::Step1Operator);
    }

    #[test]
    fn step1_direct_connect_lan_http_needs_no_confirmation() {
        let (mut ui, x, y) = step1_direct_connect_ui("http://192.168.1.10");
        assert_eq!(ui.on_click(x, y), UiAction::ApplyOperatorEndpoints);
        assert!(ui.state.cleartext_remote_pending.is_none());
    }

    #[test]
    fn step1_advanced_toggle_shows_endpoint_fields() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorCustomAdvanced).expect("advanced toggle");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::None);
        assert!(ui.state.custom_advanced_open);
        assert_eq!(ui.state.operator, OperatorKind::Custom);
        ui.rebuild();
        assert!(page_hit_rect(&ui, WidgetId::OperatorCustomAuth).is_some());
        assert!(page_hit_rect(&ui, WidgetId::OperatorCustomWorld).is_some());
        assert!(page_hit_rect(&ui, WidgetId::OperatorCustomAssets).is_some());
        assert!(page_hit_rect(&ui, WidgetId::OperatorCustomRelay).is_some());
    }

    #[test]
    fn step1_advanced_relay_override_enters_manual_mode() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.custom_host = "https://example.com".into();
        ui.state.refresh_custom_endpoints_from_host();
        ui.state.custom_advanced_open = true;
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorCustomRelay).expect("relay field");
        assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
        assert_eq!(
            ui.state.custom_endpoint_focus,
            Some(CustomEndpointField::Relay)
        );
        ui.on_text_input("tls/relay.other.example:7447");
        assert!(ui.state.custom_endpoints_manual);
        assert_eq!(
            ui.state.custom_zenoh_connect,
            "tls/relay.other.example:7447"
        );
        assert_eq!(ui.state.custom_auth_url, "https://example.com");
        let ep = crate::operator_prefs::endpoints_for(
            OperatorKind::Custom,
            &ui.state.custom_host,
            ui.state.custom_endpoints_manual,
            &ui.state.custom_endpoints(),
        );
        assert_eq!(ep.zenoh_connect, "tls/relay.other.example:7447");
        assert_eq!(ep.auth_url, "https://example.com");
        assert_eq!(ep.world_url, "https://example.com");
        assert_eq!(ep.assets_url, "https://example.com");
    }

    #[test]
    fn step1_easy_host_edit_exits_manual_mode() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host = "https://example.com".into();
        ui.state.refresh_custom_endpoints_from_host();
        ui.state.custom_endpoints_manual = true;
        ui.state.custom_zenoh_connect = "tls/relay.other.example:7447".into();
        ui.state.focus_custom_host();
        ui.on_text_input("https://other.example");
        assert!(!ui.state.custom_endpoints_manual);
        assert_eq!(
            ui.state.custom_endpoints(),
            crate::operator_prefs::expand_custom("https://other.example")
        );
    }

    #[test]
    fn step1_frick_public_connect_clears_manual_flag() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.custom_host = "https://example.com".into();
        ui.state.refresh_custom_endpoints_from_host();
        ui.state.custom_endpoints_manual = true;
        ui.state.custom_advanced_open = true;
        ui.state.custom_zenoh_connect = "tls/relay.other.example:7447".into();
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorOfficial).expect("frick public connect");
        assert_eq!(
            ui.on_click(rect.x + 1.0, rect.y + 1.0),
            UiAction::ApplyOperatorEndpoints
        );
        assert!(!ui.state.custom_endpoints_manual);
        assert!(!ui.state.custom_advanced_open);
        assert_eq!(ui.state.operator, OperatorKind::Official);
        assert_eq!(
            ui.state.custom_endpoints(),
            crate::operator_prefs::expand_custom("https://example.com"),
            "Step2Back-visible Advanced draft must match expand_custom after Official"
        );
    }

    #[test]
    fn step1_recent_connect_restores_endpoints() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        let mut ep = crate::operator_prefs::expand_custom("https://hub.example");
        ep.zenoh_connect = "tls/relay.hub.example:7447".into();
        ui.state.connection_profiles = vec![crate::operator_prefs::ConnectionProfile {
            id: crate::operator_prefs::profile_id_for_auth_url(&ep.auth_url),
            display_name: "hub".into(),
            auth_url: ep.auth_url.clone(),
            world_url: ep.world_url.clone(),
            assets_url: ep.assets_url.clone(),
            zenoh_connect: ep.zenoh_connect.clone(),
            last_used: 1,
        }];
        ui.rebuild();
        assert!(page_has_hit(&ui, WidgetId::OperatorRecentConnect0));
        assert!(page_has_hit(&ui, WidgetId::OperatorRecentDelete0));
        let rect = page_hit_rect(&ui, WidgetId::OperatorRecentConnect0).expect("recent connect");
        assert_eq!(
            ui.on_click(rect.x + 1.0, rect.y + 1.0),
            UiAction::ApplyOperatorEndpoints
        );
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
        assert_eq!(ui.state.operator, OperatorKind::Custom);
        assert!(ui.state.custom_endpoints_manual);
        assert_eq!(ui.state.custom_endpoints(), ep);
        assert_eq!(ui.state.custom_host, ep.auth_url);
    }

    #[test]
    fn step1_recent_delete_removes_row() {
        let _g = crate::operator_prefs::prefs_env_lock_for_tests();
        let dir = std::env::temp_dir().join(format!("alchemy-x0128-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev_appdata = std::env::var_os("APPDATA");
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("APPDATA", &dir);
        std::env::set_var("HOME", &dir);

        let ep = crate::operator_prefs::expand_custom("https://drop.example");
        crate::operator_prefs::update_prefs(|prefs| {
            prefs.upsert_recent_profile("drop".into(), &ep);
        });

        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.reload_connection_profiles();
        ui.rebuild();
        assert!(page_has_hit(&ui, WidgetId::OperatorRecentConnect0));
        let rect = page_hit_rect(&ui, WidgetId::OperatorRecentDelete0).expect("recent delete");
        assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
        assert!(ui.state.connection_profiles.is_empty());
        assert!(!page_has_hit(&ui, WidgetId::OperatorRecentConnect0));
        // FRICK public preset remains.
        assert!(page_has_hit(&ui, WidgetId::OperatorOfficial));

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn step1_empty_commit_does_not_exit_manual_mode() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host = "https://example.com".into();
        ui.state.refresh_custom_endpoints_from_host();
        ui.state.custom_endpoints_manual = true;
        ui.state.custom_zenoh_connect = "tls/relay.other.example:7447".into();
        ui.state.focus_custom_host();
        ui.on_text_input("");
        assert!(ui.state.custom_endpoints_manual);
        assert_eq!(
            ui.state.custom_zenoh_connect,
            "tls/relay.other.example:7447"
        );
    }

    #[test]
    fn step1_browse_federation_opens_stub() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::OperatorFederation).expect("browse federation");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.state.shell, OnboardingShell::Step1FederationStub);
        assert_eq!(ui.state.operator, OperatorKind::Federation);
        let overlay = ui.page_overlay().expect("federation stub overlay");
        assert!(
            overlay.meta.iter().any(|m| m.brand_mark),
            "Federation stub should reuse Step1 brand header"
        );
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "1 Server")
        }));
        assert!(page_has_hit(&ui, WidgetId::Step1LocaleToggle));
    }

    #[test]
    fn step1_locale_toggle_mock_flips_label_only() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(!ui.state.step1_locale_ja);
        let rect = page_hit_rect(&ui, WidgetId::Step1LocaleToggle).expect("locale toggle");
        assert_eq!(ui.on_click(rect.x + 1.0, rect.y + 1.0), UiAction::None);
        assert!(ui.state.step1_locale_ja);
        let overlay = ui.page_overlay().expect("step1 overlay");
        assert!(overlay
            .meta
            .iter()
            .any(|m| { m.label.as_ref().is_some_and(|l| l.text.as_str() == "JA") }));
        // Mock does not translate Step1 copy.
        assert!(overlay.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str() == "Choose where to connect")
        }));
    }

    #[test]
    fn chrome_shows_login_when_signed_out_and_logout_when_signed_in() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
        assert!(!chrome_has_hit(&ui, WidgetId::ChromeLogout));
        // x0131: Login hit rect paints as G0 control (not merely any control on chrome).
        let chrome = ui.chrome_overlay().expect("chrome");
        let control = crate::spatial_lens::glass::control_payload();
        let login_hit = chrome
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::ChromeLoginRegister)
            .expect("login hit");
        let login_meta = chrome
            .paint
            .prims
            .iter()
            .zip(chrome.meta.iter())
            .find(|(p, _)| p.rect == login_hit.rect)
            .map(|(_, m)| m)
            .expect("login paint");
        assert_eq!(login_meta.rounded_payload, Some(control));

        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.shell = OnboardingShell::MainHub;
        ui.rebuild();
        assert!(chrome_has_hit(&ui, WidgetId::ChromeLogout));
        assert!(!chrome_has_hit(&ui, WidgetId::ChromeLoginRegister));
        let chrome = ui.chrome_overlay().expect("chrome");
        let logout_hit = chrome
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::ChromeLogout)
            .expect("logout hit");
        let logout_meta = chrome
            .paint
            .prims
            .iter()
            .zip(chrome.meta.iter())
            .find(|(p, _)| p.rect == logout_hit.rect)
            .map(|(_, m)| m)
            .expect("logout paint");
        assert_eq!(logout_meta.rounded_payload, Some(control));
    }

    #[test]
    fn chrome_logout_returns_auth_logout_action() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = chrome_hit_rect(&ui, WidgetId::ChromeLogout).expect("chrome logout");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::AuthLogout);
        assert_eq!(ui.state.shell, OnboardingShell::Step1Operator);
    }

    #[test]
    fn bottom_bar_omits_worlds_tab() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(!chrome_has_hit(&ui, WidgetId::TabWorlds));
        assert!(chrome_has_hit(&ui, WidgetId::TabHome));
        assert!(chrome_has_hit(&ui, WidgetId::TabInventory));
        assert!(chrome_has_hit(&ui, WidgetId::TabRoom));
        assert!(chrome_has_hit(&ui, WidgetId::TabSettings));
        assert!(chrome_has_hit(&ui, WidgetId::TabExit));
    }

    #[test]
    fn top_chrome_omits_synced_close_session_and_x() {
        for shell in [
            OnboardingShell::Step1Operator,
            OnboardingShell::Step2Auth,
            OnboardingShell::MainHub,
            OnboardingShell::Dash,
        ] {
            let mut ui = SystemUi::new();
            ui.state.open = true;
            ui.state.shell = shell;
            ui.state.canvas_w = 960.0;
            ui.state.canvas_h = 540.0;
            ui.rebuild();
            assert!(
                !chrome_has_hit(&ui, WidgetId::SyncBadge),
                "{shell:?}: SyncBadge hit must be gone"
            );
            assert!(
                !chrome_has_hit(&ui, WidgetId::CloseSession),
                "{shell:?}: CloseSession hit must be gone"
            );
            let chrome = ui.chrome_overlay().expect("chrome");
            assert!(
                !chrome.meta.iter().any(|m| {
                    m.label.as_ref().is_some_and(|l| {
                        let t = l.text.as_str();
                        t == "Synced" || t == "Close session"
                    })
                }),
                "{shell:?}: Synced / Close session labels must be gone"
            );
            assert!(
                !chrome.meta.iter().any(|m| m.icon == Some("close")),
                "{shell:?}: close (×) icon must not remain on top chrome"
            );
            let fps = chrome
                .meta
                .iter()
                .zip(chrome.paint.prims.iter())
                .find(|(m, _)| {
                    m.label
                        .as_ref()
                        .is_some_and(|l| l.text.as_str() == ui.state.fps_label)
                })
                .map(|(_, p)| p.rect)
                .expect("fps label");
            let edge = if shell.float_chrome_bars() {
                super::dash::CHROME_EDGE
            } else {
                0.0
            };
            assert!(
                fps[0] + fps[2] >= ui.state.canvas_w - edge - 20.0,
                "{shell:?}: FPS should hug the chrome bar right edge"
            );
        }
    }

    #[test]
    fn chrome_bars_match_height_clock_centered_tabs_icon_name_row() {
        use super::dash::{BOTTOM_H, CHROME_EDGE, TOP_H};

        assert_eq!(BOTTOM_H, TOP_H);

        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.time_label = "14:45".into();
        ui.state.fps_label = "FPS 90".into();
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();

        let chrome = ui.chrome_overlay().expect("chrome");
        let time = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == "14:45"))
            .map(|(_, p)| p.rect)
            .expect("time label");
        let time_cx = time[0] + time[2] * 0.5;
        assert!(
            (time_cx - ui.state.canvas_w * 0.5).abs() < 1.0,
            "clock should be canvas-centered on Step1, got cx={time_cx}"
        );

        let exit = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit");
        assert!(
            (exit.h - (BOTTOM_H - 8.0)).abs() < 0.5,
            "tab hit height should fit TOP_H strip, got {}",
            exit.h
        );
        assert!(
            (exit.y - (ui.state.canvas_h - CHROME_EDGE - BOTTOM_H + 4.0)).abs() < 0.5,
            "tab strip should sit on floating BOTTOM_H={BOTTOM_H}"
        );
        assert!(
            exit.x >= CHROME_EDGE - 0.5,
            "Exit tab must clear left chrome edge inset"
        );

        // Icon left of name within the same Exit cell (horizontal row).
        let exit_icon = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, p)| {
                m.icon == Some("power")
                    && p.rect[0] >= exit.x - 0.5
                    && p.rect[0] + p.rect[2] <= exit.x + exit.w + 0.5
            })
            .map(|(_, p)| p.rect)
            .expect("exit icon");
        let exit_label = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, p)| {
                m.label.as_ref().is_some_and(|l| l.text.as_str() == "Exit")
                    && p.rect[0] >= exit.x - 0.5
                    && p.rect[0] + p.rect[2] <= exit.x + exit.w + 0.5
            })
            .map(|(_, p)| p.rect)
            .expect("exit label");
        assert!(
            exit_icon[0] + exit_icon[2] <= exit_label[0] + 0.5,
            "icon must sit left of name in the tab row"
        );
        assert!(
            (exit_icon[1] - exit_label[1]).abs() < 4.0,
            "icon and name should share one horizontal row"
        );

        // Logged-in left chrome must not cover the clock (clamp · x0141).
        ui.state.shell = OnboardingShell::Dash;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.rebuild();
        let chrome = ui.chrome_overlay().expect("chrome");
        let time = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == "14:45"))
            .map(|(_, p)| p.rect)
            .expect("time label");
        let logout = chrome_hit_rect(&ui, WidgetId::ChromeLogout).expect("logout");
        assert!(
            time[0] >= logout.x + logout.w - 0.5,
            "clock must clear Logout when logged in"
        );
    }

    #[test]
    fn float_chrome_bars_inset_rounded_and_clear_center() {
        use super::dash::{BOTTOM_H, CHROME_EDGE, CHROME_STACK_GAP, TOP_H};

        let shell_payload = crate::spatial_lens::glass::shell_payload(false);
        let shell_border = crate::spatial_lens::glass::SHELL_BORDER.packed();
        let card = crate::spatial_lens::glass::card_payload();
        let bar_w = |w: f32| w - 2.0 * CHROME_EDGE;

        for shell in [
            OnboardingShell::Step1Operator,
            OnboardingShell::Step2Auth,
            OnboardingShell::MainHub,
            OnboardingShell::Dash,
        ] {
            let mut ui = SystemUi::new();
            ui.state.open = true;
            ui.state.shell = shell;
            ui.state.home_logged_in_as = Some("alice".into());
            ui.state.canvas_w = 960.0;
            ui.state.canvas_h = 540.0;
            if shell == OnboardingShell::Dash {
                ui.state.tab = DashTab::Home;
            }
            ui.rebuild();

            assert!(
                shell.float_chrome_bars(),
                "{shell:?} must use floating chrome"
            );
            let chrome = ui.chrome_overlay().expect("chrome");
            let card_n = chrome
                .meta
                .iter()
                .filter(|m| m.rounded_payload == Some(card))
                .count();
            assert!(
                card_n >= 2,
                "{shell:?}: floating top+bottom chrome bars should use card_payload, got {card_n}"
            );

            let bottom_y = ui.state.canvas_h - CHROME_EDGE - BOTTOM_H;
            if shell.locks_nav_tabs() {
                let exit = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit");
                assert!(
                    exit.x >= CHROME_EDGE - 0.5,
                    "{shell:?}: Exit must clear left inset"
                );
                assert!(
                    (exit.y - (bottom_y + 4.0)).abs() < 0.5,
                    "{shell:?}: floating bottom bar y"
                );
            } else {
                let exit = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit");
                assert!(
                    exit.x >= CHROME_EDGE - 0.5,
                    "{shell:?}: Exit must clear left inset"
                );
                assert!(
                    (exit.y - (bottom_y + 4.0)).abs() < 0.5,
                    "{shell:?}: floating bottom bar y"
                );
            }

            let overlay = ui.page_overlay().expect("page");
            let center = overlay
                .meta
                .iter()
                .zip(overlay.paint.prims.iter())
                .find(|(m, _)| {
                    m.rounded_payload == Some(shell_payload) && m.border_rgba == Some(shell_border)
                })
                .map(|(_, p)| p.rect)
                .unwrap_or_else(|| panic!("{shell:?}: center shell board missing"));
            let top_bottom = CHROME_EDGE + TOP_H;
            let bot_top = ui.state.canvas_h - CHROME_EDGE - BOTTOM_H;
            assert!(
                center[1] >= top_bottom + CHROME_STACK_GAP - 0.5,
                "{shell:?}: center must clear top bar + stack gap"
            );
            assert!(
                center[1] + center[3] <= bot_top - CHROME_STACK_GAP + 0.5,
                "{shell:?}: center must clear bottom bar + stack gap"
            );
            assert!(
                (center[2] - bar_w(ui.state.canvas_w)).abs() < 0.5,
                "{shell:?}: center width must match chrome bars"
            );
            assert!((center[0] - CHROME_EDGE).abs() < 0.5);
        }
    }

    #[test]
    fn step1_and_step2_bottom_bar_locks_nav_tabs_keeps_exit() {
        for shell in [
            OnboardingShell::Step1Operator,
            OnboardingShell::Step1FederationStub,
            OnboardingShell::Step2Auth,
        ] {
            let mut ui = SystemUi::new();
            ui.state.open = true;
            ui.state.shell = shell;
            ui.state.canvas_w = 960.0;
            ui.state.canvas_h = 540.0;
            ui.rebuild();
            assert!(
                ui.state.shell.shows_bottom_tabs(),
                "{shell:?} must show bottom tabs"
            );
            assert!(
                ui.state.shell.locks_nav_tabs(),
                "{shell:?} must lock nav tabs (only Exit stays interactive)"
            );
            assert!(!chrome_has_hit(&ui, WidgetId::TabHome));
            assert!(!chrome_has_hit(&ui, WidgetId::TabInventory));
            assert!(!chrome_has_hit(&ui, WidgetId::TabRoom));
            assert!(!chrome_has_hit(&ui, WidgetId::TabSettings));
            assert!(chrome_has_hit(&ui, WidgetId::TabExit));
            // Locked common strip keeps the shared labels, but only Exit is live.
            let chrome = ui.chrome_overlay().expect("chrome");
            for label in ["Home", "Inventory", "Room", "Settings", "Exit"] {
                assert!(
                    chrome
                        .meta
                        .iter()
                        .any(|m| m.label.as_ref().is_some_and(|l| l.text.as_str() == label)),
                    "{shell:?}: missing locked tab label {label}"
                );
            }
            for icon in ["home", "inventory_2", "public", "settings", "power"] {
                assert!(
                    chrome.meta.iter().any(|m| m.icon == Some(icon)),
                    "{shell:?}: missing locked tab icon {icon}"
                );
            }
            for absent in ["Worlds", "Streaming", "My Shop", "Market"] {
                assert!(
                    !chrome
                        .meta
                        .iter()
                        .any(|m| m.label.as_ref().is_some_and(|l| l.text.as_str() == absent)),
                    "{shell:?}: unexpected locked tab label {absent}"
                );
            }
            let home = chrome
                .meta
                .iter()
                .zip(chrome.paint.prims.iter())
                .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == "Home"))
                .map(|(_, p)| {
                    let [x, y, w, h] = p.rect;
                    Rect::new(x, y, w, h)
                })
                .expect("home label");
            let inventory = chrome
                .meta
                .iter()
                .zip(chrome.paint.prims.iter())
                .find(|(m, _)| {
                    m.label
                        .as_ref()
                        .is_some_and(|l| l.text.as_str() == "Inventory")
                })
                .map(|(_, p)| {
                    let [x, y, w, h] = p.rect;
                    Rect::new(x, y, w, h)
                })
                .expect("inventory label");
            let expected_y = ui.state.canvas_h - super::dash::CHROME_EDGE - super::dash::BOTTOM_H
                + (super::dash::BOTTOM_H - 18.0) * 0.5;
            assert!(
                (home.y - expected_y).abs() < 0.5,
                "{shell:?}: Home label should stay vertically centered"
            );
            assert!(
                (inventory.y - expected_y).abs() < 0.5,
                "{shell:?}: Inventory label should stay vertically centered"
            );
            let exit_before = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit");
            let expected_exit_x = super::dash::CHROME_EDGE
                + ((ui.state.canvas_w - 2.0 * super::dash::CHROME_EDGE)
                    - (100.0 * 5.0 + 10.0 * 4.0))
                    * 0.5
                + (100.0 + 10.0) * 4.0;
            assert!(
                (exit_before.x - expected_exit_x).abs() < 0.5,
                "{shell:?}: Exit must stay aligned to the shared 5-tab strip"
            );
            assert_eq!(
                ui.on_click(exit_before.x + 1.0, exit_before.y + 1.0),
                UiAction::None
            );
            assert_eq!(ui.state.shell, OnboardingShell::Dash);
            assert_eq!(ui.state.tab, DashTab::Exit);
        }
    }

    #[test]
    fn session_shell_shows_leave_while_waiting() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Room;
        ui.state.room_sub_tab = RoomSubTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.worlds_in_room = true;
        ui.state.worlds_waiting_host = true;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(page_has_hit(&ui, WidgetId::WorldsLeave));
        assert!(!chrome_has_hit(&ui, WidgetId::TabWorlds));
    }

    #[test]
    fn room_tab_blocked_when_not_in_room() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = chrome_hit_rect(&ui, WidgetId::TabRoom).expect("room tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.state.tab, DashTab::Home);
        assert!(ui.state.home_status.contains("Join a room to open Room"));
    }

    #[test]
    fn rebuild_heals_stale_room_tab_to_home() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Room;
        ui.state.room_sub_tab = RoomSubTab::Users;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert_eq!(ui.state.tab, DashTab::Home);
        assert_eq!(ui.state.room_sub_tab, RoomSubTab::Settings);
        assert!(ui.dash_chrome_dirty);
    }

    #[test]
    fn room_tab_opens_when_in_room_and_subtabs_switch() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.worlds_in_room = true;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let room = chrome_hit_rect(&ui, WidgetId::TabRoom).expect("room tab");
        assert_eq!(ui.on_click(room.x + 1.0, room.y + 1.0), UiAction::None);
        assert_eq!(ui.state.tab, DashTab::Room);
        assert!(page_has_hit(&ui, WidgetId::WorldsLeave));
        let users = page_hit_rect(&ui, WidgetId::RoomSubUsers).expect("users sub");
        assert_eq!(ui.on_click(users.x + 1.0, users.y + 1.0), UiAction::None);
        assert_eq!(ui.state.room_sub_tab, RoomSubTab::Users);
        assert!(!page_has_hit(&ui, WidgetId::WorldsLeave));
        let perms = page_hit_rect(&ui, WidgetId::RoomSubPermissions).expect("permissions sub");
        assert_eq!(ui.on_click(perms.x + 1.0, perms.y + 1.0), UiAction::None);
        assert_eq!(ui.state.room_sub_tab, RoomSubTab::Permissions);
    }

    fn voice_room_ui() -> SystemUi {
        use voice_ui::{VoicePeerRow, VoiceView};
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Room;
        ui.state.room_sub_tab = RoomSubTab::Voice;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.worlds_in_room = true;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.voice = VoiceView {
            peers: vec![
                VoicePeerRow {
                    sub: "aaaaaaaa-1".into(),
                    ..Default::default()
                },
                VoicePeerRow {
                    sub: "bbbbbbbb-2".into(),
                    friend: true,
                    ..Default::default()
                },
            ],
            ..VoiceView::default()
        };
        ui.rebuild();
        ui
    }

    #[test]
    fn voice_sub_tab_lists_peers_and_arms_selection_actions_only_after_a_pick() {
        let mut ui = voice_room_ui();
        assert!(page_has_hit(&ui, WidgetId::VoiceMicToggle));
        assert!(page_has_hit(&ui, WidgetId::VoicePeerRow1));
        assert!(
            !page_has_hit(&ui, WidgetId::VoicePeerRow2),
            "only two peers"
        );
        assert!(
            !page_has_hit(&ui, WidgetId::VoiceMuteSelected),
            "no selection → inert"
        );
        assert!(
            !page_has_hit(&ui, WidgetId::VoiceShieldToggle),
            "minor default: shield locked, button inert"
        );

        let row = page_hit_rect(&ui, WidgetId::VoicePeerRow1).expect("row 1");
        assert_eq!(ui.on_click(row.x + 1.0, row.y + 1.0), UiAction::None);
        assert_eq!(ui.state.voice_selected.as_deref(), Some("bbbbbbbb-2"));
        let mute = page_hit_rect(&ui, WidgetId::VoiceMuteSelected).expect("mute armed");
        assert_eq!(
            ui.on_click(mute.x + 1.0, mute.y + 1.0),
            UiAction::Voice(VoiceUiOp::ToggleMuteSelected)
        );
        let block = page_hit_rect(&ui, WidgetId::VoiceBlockSelected).expect("block armed");
        assert_eq!(
            ui.on_click(block.x + 1.0, block.y + 1.0),
            UiAction::Voice(VoiceUiOp::ToggleBlockSelected)
        );

        // Clicking the picked row again clears the selection and disarms the buttons.
        let row = page_hit_rect(&ui, WidgetId::VoicePeerRow1).expect("row 1");
        ui.on_click(row.x + 1.0, row.y + 1.0);
        assert_eq!(ui.state.voice_selected, None);
        assert!(!page_has_hit(&ui, WidgetId::VoiceMuteSelected));
    }

    #[test]
    fn a_full_peer_list_never_paints_actions_under_the_bottom_bar() {
        use voice_ui::VoicePeerRow;
        let mut ui = voice_room_ui();
        ui.state.voice.peers = (0..voice_ui::MAX_PEER_ROWS)
            .map(|i| VoicePeerRow {
                sub: format!("peer-{i:02}"),
                ..Default::default()
            })
            .collect();
        ui.state.voice.peers_hidden = 3;
        ui.state.voice_selected = Some("peer-00".into());
        ui.rebuild();

        let bar_top = chrome_hit_rect(&ui, WidgetId::TabRoom)
            .expect("bottom tab")
            .y;
        let voice_ids = [
            WidgetId::VoiceMicToggle,
            WidgetId::VoiceVolumeDec,
            WidgetId::VoiceMuteSelected,
            WidgetId::VoiceBlockSelected,
            WidgetId::VoicePeerRow0,
        ];
        for id in voice_ids {
            let r = page_hit_rect(&ui, id).unwrap_or_else(|| panic!("{id:?} must be reachable"));
            assert!(r.y + r.h <= bar_top, "{id:?} overlaps the bottom bar");
        }
        // Every painted peer row stays above the bar; rows that do not fit are not painted.
        let rows = [
            WidgetId::VoicePeerRow0,
            WidgetId::VoicePeerRow1,
            WidgetId::VoicePeerRow2,
            WidgetId::VoicePeerRow3,
            WidgetId::VoicePeerRow4,
            WidgetId::VoicePeerRow5,
        ];
        let mut painted = 0;
        for id in rows {
            if let Some(r) = page_hit_rect(&ui, id) {
                assert!(r.y + r.h <= bar_top, "{id:?} overlaps the bottom bar");
                painted += 1;
            }
        }
        assert!(painted >= 4, "a usable list fits at 960x540: {painted}");
        assert!(painted <= voice_ui::MAX_PEER_ROWS);
    }

    #[test]
    fn voice_buttons_map_to_ops() {
        let mut ui = voice_room_ui();
        let mic = page_hit_rect(&ui, WidgetId::VoiceMicToggle).expect("mic");
        assert_eq!(
            ui.on_click(mic.x + 1.0, mic.y + 1.0),
            UiAction::Voice(VoiceUiOp::ToggleMic)
        );
        let dec = page_hit_rect(&ui, WidgetId::VoiceVolumeDec).expect("vol -");
        assert_eq!(
            ui.on_click(dec.x + 1.0, dec.y + 1.0),
            UiAction::Voice(VoiceUiOp::VolumeStep(-voice_ui::VOLUME_STEP_PCT))
        );
        // Full volume: `+` is inert (no boost), `-` is live.
        assert!(!page_has_hit(&ui, WidgetId::VoiceVolumeInc));
    }

    #[test]
    fn the_shield_button_is_live_only_for_adults() {
        let mut ui = voice_room_ui();
        ui.state.voice.shield_locked = false;
        ui.rebuild();
        let r = page_hit_rect(&ui, WidgetId::VoiceShieldToggle).expect("adult may opt out");
        assert_eq!(
            ui.on_click(r.x + 1.0, r.y + 1.0),
            UiAction::Voice(VoiceUiOp::ToggleShield)
        );
    }

    #[test]
    fn the_chrome_mic_follows_the_state_and_needs_a_room() {
        let mut ui = voice_room_ui();
        // Muted (default): the muted icon is the live target; either id toggles the mic.
        let r = chrome_hit_rect(&ui, WidgetId::MicOff).expect("muted icon");
        assert!(!chrome_has_hit(&ui, WidgetId::Mic));
        assert_eq!(
            ui.on_click(r.x + 1.0, r.y + 1.0),
            UiAction::Voice(VoiceUiOp::ToggleMic)
        );
        ui.state.voice.mic_muted = false;
        ui.rebuild();
        assert!(chrome_has_hit(&ui, WidgetId::Mic));
        assert!(!chrome_has_hit(&ui, WidgetId::MicOff));

        // Outside a room the mic does not exist: no action, with an explanation.
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let r = chrome_hit_rect(&ui, WidgetId::MicOff).expect("icon");
        assert_eq!(ui.on_click(r.x + 1.0, r.y + 1.0), UiAction::None);
        assert!(ui.state.home_status.contains("Join a room"));
    }

    #[test]
    fn the_chrome_speaker_opens_room_voice() {
        let mut ui = voice_room_ui();
        ui.state.tab = DashTab::Home;
        ui.state.room_sub_tab = RoomSubTab::Settings;
        ui.rebuild();
        let r = chrome_hit_rect(&ui, WidgetId::Volume).expect("speaker");
        assert_eq!(ui.on_click(r.x + 1.0, r.y + 1.0), UiAction::None);
        assert_eq!(ui.state.tab, DashTab::Room);
        assert_eq!(ui.state.room_sub_tab, RoomSubTab::Voice);
    }

    #[test]
    fn session_enter_overlay_shows_progress_cancel_and_logs() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.home_room_id = "demo".into();
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.begin_session_enter("Starting local host...");
        ui.state.set_session_enter_progress(0.40);
        ui.state
            .push_session_enter_log("Spawning host-server (cargo run can take a while)");
        ui.rebuild();
        assert!(ui.state.session_shell_active());
        assert!(chrome_has_hit(&ui, WidgetId::SessionEnterCancel));
        assert!(chrome_has_hit(&ui, WidgetId::SessionEnterBlocker));
        assert!(chrome_label_contains(&ui, "Starting local host"));
        assert!(chrome_label_contains(&ui, "Spawning host-server"));
        assert!(chrome_label_contains(&ui, "40%"));
        // x0131: Enter modal panel is card; Cancel is control.
        let chrome = ui.chrome_overlay().expect("chrome");
        let card = crate::spatial_lens::glass::card_payload();
        let control = crate::spatial_lens::glass::control_payload();
        let cancel_hit = chrome
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SessionEnterCancel)
            .expect("cancel hit");
        let cancel_meta = chrome
            .paint
            .prims
            .iter()
            .zip(chrome.meta.iter())
            .find(|(p, _)| p.rect == cancel_hit.rect)
            .map(|(_, m)| m)
            .expect("cancel paint");
        assert_eq!(cancel_meta.rounded_payload, Some(control));
        assert!(
            chrome
                .paint
                .prims
                .iter()
                .zip(chrome.meta.iter())
                .any(|(p, m)| {
                    m.rounded_payload == Some(card)
                        && p.rect[2] > cancel_hit.rect[2]
                        && p.rect[3] > cancel_hit.rect[3]
                        && p.rect[0] <= cancel_hit.rect[0]
                        && p.rect[1] <= cancel_hit.rect[1]
                }),
            "Enter modal panel should be a G0 card containing Cancel"
        );
        let cancel = chrome_hit_rect(&ui, WidgetId::SessionEnterCancel).expect("cancel");
        assert_eq!(
            ui.on_click(cancel.x + 1.0, cancel.y + 1.0),
            UiAction::WorldsLeave
        );
    }

    #[test]
    fn session_enter_from_settings_keeps_cancel_above_settings() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(ui.settings_overlay().is_some());

        ui.state.begin_session_enter("Joining from Settings...");
        ui.rebuild();
        assert!(
            ui.settings_overlay().is_none(),
            "enter modal must clear Settings overlay so Cancel/blocker win"
        );
        let cancel = chrome_hit_rect(&ui, WidgetId::SessionEnterCancel).expect("cancel");
        assert_eq!(
            ui.on_click(cancel.x + 1.0, cancel.y + 1.0),
            UiAction::WorldsLeave
        );
    }

    #[test]
    fn settings_overlay_hits_match_paint_rects() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let overlay = ui.page_overlay().expect("settings overlay");
        assert!(!overlay.hits.is_empty());
        for hit in &overlay.hits {
            assert!(
                overlay.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "hit {:?} {:?} has no matching paint prim",
                hit.widget,
                hit.rect
            );
        }
    }

    #[test]
    fn prepare_dash_frame_rebuilds_empty_chrome_when_open() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        // Simulate surface setting open without rebuild (x00ff XR regression).
        assert!(ui.chrome_overlay().is_none());
        ui.prepare_dash_frame();
        assert!(
            ui.chrome_overlay().is_some(),
            "prepare_dash_frame must fill chrome when open with empty paint"
        );
    }

    #[test]
    fn chrome_and_enter_hits_match_paint_rects() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let chrome = ui.chrome_overlay().expect("chrome");
        assert!(!chrome.hits.is_empty());
        for hit in &chrome.hits {
            assert!(
                chrome.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "chrome hit {:?} {:?}",
                hit.widget,
                hit.rect
            );
        }
        ui.state.begin_session_enter("Entering...");
        ui.state.set_session_enter_progress(0.25);
        ui.rebuild();
        let chrome = ui.chrome_overlay().expect("chrome with enter");
        assert!(chrome_has_hit(&ui, WidgetId::SessionEnterCancel));
        for hit in &chrome.hits {
            assert!(
                chrome.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "enter chrome hit {:?} {:?}",
                hit.widget,
                hit.rect
            );
        }
    }

    #[test]
    fn home_and_exit_overlay_hits_match_paint_rects() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.tab = DashTab::Home;
        ui.rebuild();
        let home = ui.page_overlay().expect("home overlay");
        for hit in &home.hits {
            assert!(
                home.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "home hit {:?} {:?}",
                hit.widget,
                hit.rect
            );
        }
        ui.state.tab = DashTab::Exit;
        ui.rebuild();
        let exit = ui.page_overlay().expect("exit overlay");
        for hit in &exit.hits {
            assert!(
                exit.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "exit hit {:?} {:?}",
                hit.widget,
                hit.rect
            );
        }
    }

    #[test]
    fn home_register_fits_panel_and_does_not_cover_bottom_tabs() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_mode = HomeMode::Register;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let tab = chrome_hit_rect(&ui, WidgetId::TabHome).expect("TabHome");
        let tab_top = tab.y;
        {
            let body = ui.state.settings_panel_rect();
            let panel_h = body.h.min(420.0);
            let panel_bottom = body.y + panel_h;
            let overlay = ui.page_overlay().expect("home overlay");
            let submit = overlay
                .hits
                .iter()
                .find(|hit| hit.widget == WidgetId::HomeSubmit)
                .expect("Create account must remain hittable on default 960x540");
            let submit_bottom = submit.rect[1] + submit.rect[3];
            assert!(
                submit_bottom <= panel_bottom + 0.5,
                "Submit must fit in panel: bottom={submit_bottom} panel_bottom={panel_bottom}"
            );
            assert!(
                overlay
                    .hits
                    .iter()
                    .any(|hit| hit.widget == WidgetId::HomeTosAgreed),
                "TOS must remain hittable on default 960x540"
            );
            for hit in &overlay.hits {
                let y1 = hit.rect[1] + hit.rect[3];
                assert!(
                    y1 <= tab_top + 0.5,
                    "page hit {:?} extends into tab strip: y1={y1} tab_top={tab_top}",
                    hit.widget
                );
                assert!(
                    y1 <= panel_bottom + 0.5,
                    "page hit {:?} extends past panel: y1={y1} panel_bottom={panel_bottom}",
                    hit.widget
                );
            }
        }
        assert_eq!(
            ui.on_click(tab.x + 1.0, tab.y + 1.0),
            UiAction::None,
            "tab click must reach tree, not a Home widget"
        );
        assert_eq!(ui.state.tab, DashTab::Home);
        assert!(ui.settings_overlay().is_none());
    }

    fn register_ui() -> SystemUi {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step2Auth;
        ui.state.home_mode = HomeMode::Register;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        ui
    }

    fn hit_rect(ui: &SystemUi, id: WidgetId) -> [f32; 4] {
        ui.page_overlay()
            .expect("page overlay")
            .hits
            .iter()
            .find(|h| h.widget == id)
            .unwrap_or_else(|| panic!("{id:?} hit"))
            .rect
    }

    #[test]
    fn register_confirm_field_and_checkbox_row_fit_default_panel() {
        let ui = register_ui();
        let body = ui.state.settings_panel_rect();
        let panel_bottom = body.y + body.h.min(420.0);
        let confirm = hit_rect(&ui, WidgetId::HomeFieldPasswordConfirm);
        let password = hit_rect(&ui, WidgetId::HomeFieldPassword);
        let remember = hit_rect(&ui, WidgetId::HomeRememberMe);
        let tos = hit_rect(&ui, WidgetId::HomeTosAgreed);
        let submit = hit_rect(&ui, WidgetId::HomeSubmit);
        // Confirm sits beside Password (same row), not overlapping it.
        assert!((confirm[1] - password[1]).abs() < 0.5);
        assert!(confirm[0] >= password[0] + password[2]);
        // Remember me and ToS share one row without overlap.
        assert!((remember[1] - tos[1]).abs() < 0.5);
        assert!(tos[0] >= remember[0] + remember[2]);
        // Hits are registered after clip: a clipped Submit would lose height.
        assert!((submit[3] - 44.0).abs() < 0.5, "Submit clipped: {submit:?}");
        for (name, r) in [("tos", tos), ("submit", submit), ("confirm", confirm)] {
            assert!(
                r[1] + r[3] <= panel_bottom + 0.5,
                "{name} past panel: {r:?} bottom={panel_bottom}"
            );
        }
        // Login keeps a single password field.
        let mut login = register_ui();
        login.state.home_mode = HomeMode::Login;
        login.rebuild();
        assert!(!login
            .page_overlay()
            .expect("login overlay")
            .hits
            .iter()
            .any(|h| h.widget == WidgetId::HomeFieldPasswordConfirm));
    }

    #[test]
    fn register_tab_cycle_visits_confirm_between_password_and_birthday() {
        let mut ui = register_ui();
        ui.state.focus_home_field(HomeField::Password);
        ui.state.cycle_home_focus();
        assert_eq!(ui.state.home_focus, Some(HomeField::PasswordConfirm));
        ui.state.cycle_home_focus();
        assert_eq!(ui.state.home_focus, Some(HomeField::Birthday));
    }

    #[test]
    fn register_submit_blocked_on_password_mismatch() {
        let mut ui = register_ui();
        // Mismatch from a non-secret field must run the secret-focus IME cancel (P0-1).
        ui.state.focus_home_field(HomeField::Birthday);
        let _ = ui.drain_ime_injects();
        ui.state.home_password = "abc12345".into();
        ui.state.home_password_confirm = "abc1234".into();
        assert_eq!(ui.on_home_enter(), UiAction::None);
        assert!(
            ui.state.home_status.contains("do not match"),
            "{}",
            ui.state.home_status
        );
        assert!(
            ui.drain_ime_injects()
                .iter()
                .any(|i| matches!(i, ImeKeyInject::CancelComposition)),
            "entering Password on mismatch must queue CancelComposition"
        );
        // Both fields are cleared and focus returns to Password.
        assert!(ui.state.home_password.is_empty());
        assert!(ui.state.home_password_confirm.is_empty());
        assert_eq!(ui.state.home_focus, Some(HomeField::Password));
        // Password set but confirm left empty is a mismatch too.
        ui.state.home_password = "abc12345".into();
        assert_eq!(ui.on_home_enter(), UiAction::None);
    }

    #[test]
    fn register_submit_click_blocked_on_password_mismatch() {
        let mut ui = register_ui();
        ui.state.home_password = "abc12345".into();
        ui.state.home_password_confirm = "different".into();
        let r = hit_rect(&ui, WidgetId::HomeSubmit);
        assert_eq!(
            ui.on_click(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5),
            UiAction::None
        );
        assert!(ui.state.home_status.contains("do not match"));
    }

    #[test]
    fn register_submit_allowed_when_passwords_match() {
        let mut ui = register_ui();
        ui.state.home_password = "abc12345".into();
        ui.state.home_password_confirm = "abc12345".into();
        assert_eq!(ui.on_home_enter(), UiAction::AuthRegister);
    }

    #[test]
    fn login_submit_ignores_confirm_field() {
        let mut ui = register_ui();
        ui.state.home_mode = HomeMode::Login;
        ui.state.home_password = "abc12345".into();
        ui.state.home_password_confirm.clear();
        assert_eq!(ui.on_home_enter(), UiAction::AuthLogin);
    }

    #[test]
    fn confirm_field_is_secret_and_cleared_on_mode_switch() {
        let mut ui = register_ui();
        ui.state.focus_home_field(HomeField::PasswordConfirm);
        assert!(ui.focus_is_secret());
        ui.on_text_input("typed");
        assert_eq!(ui.state.home_password_confirm, "typed");
        let r = ui
            .page_overlay()
            .expect("register overlay")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::HomeModeLogin)
            .expect("HomeModeLogin hit")
            .rect;
        let _ = ui.on_click(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        assert_eq!(ui.state.home_mode, HomeMode::Login);
        assert!(ui.state.home_password_confirm.is_empty());
    }

    #[test]
    fn step2_auth_overlay_hits_match_paint_and_not_settings() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step2Auth;
        ui.state.home_mode = HomeMode::Register;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let overlay = ui.page_overlay().expect("step2 overlay");
        assert!(!overlay.hits.is_empty());
        assert!(
            overlay
                .hits
                .iter()
                .any(|hit| hit.widget == WidgetId::HomeSubmit),
            "Step2 Register must keep Create & Start hittable"
        );
        for hit in &overlay.hits {
            assert!(
                overlay.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "step2 hit {:?} {:?}",
                hit.widget,
                hit.rect
            );
        }
        // x0131: push_field hit rects paint as control_payload.
        let control = crate::spatial_lens::glass::control_payload();
        for id in [
            WidgetId::HomeFieldUsername,
            WidgetId::HomeFieldEmail,
            WidgetId::HomeFieldPassword,
            WidgetId::HomeFieldPasswordConfirm,
            WidgetId::HomeFieldBirthday,
        ] {
            let hit = overlay
                .hits
                .iter()
                .find(|h| h.widget == id)
                .unwrap_or_else(|| panic!("{id:?} hit"));
            let meta = overlay
                .paint
                .prims
                .iter()
                .zip(overlay.meta.iter())
                .find(|(p, _)| p.rect == hit.rect)
                .map(|(_, m)| m)
                .unwrap_or_else(|| panic!("{id:?} paint"));
            assert_eq!(
                meta.rounded_payload,
                Some(control),
                "{id:?} must use G0 control"
            );
        }
        assert!(ui.settings_overlay().is_none());
    }

    #[test]
    fn format_hms_zero_pads_boundaries() {
        assert_eq!(format_hms(0, 0, 0), "00:00:00");
        assert_eq!(format_hms(23, 59, 59), "23:59:59");
        assert_eq!(format_hms(7, 5, 9), "07:05:09");
    }

    #[test]
    fn chrono_lite_now_matches_hh_mm_ss() {
        let label = chrono_lite_now();
        assert_eq!(label.len(), 8, "expected HH:MM:SS, got {label}");
        let bytes = label.as_bytes();
        assert_eq!(bytes[2], b':');
        assert_eq!(bytes[5], b':');
        assert!(bytes[0].is_ascii_digit() && bytes[1].is_ascii_digit());
        assert!(bytes[3].is_ascii_digit() && bytes[4].is_ascii_digit());
        assert!(bytes[6].is_ascii_digit() && bytes[7].is_ascii_digit());
        let h: u32 = label[0..2].parse().unwrap();
        let m: u32 = label[3..5].parse().unwrap();
        let s: u32 = label[6..8].parse().unwrap();
        // POSIX tm_sec may be 60 during a leap second.
        assert!(h <= 23 && m <= 59 && s <= 60, "out of range: {label}");
    }

    #[test]
    fn settings_overlay_skips_rebuild_on_clock_tick() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let epoch = ui.page_view_epoch;
        assert!(epoch > 0);
        ui.state.time_label = "not-now".into();
        ui.set_time_now();
        assert_eq!(
            ui.page_view_epoch, epoch,
            "clock must not rebuild Settings overlay"
        );
        assert!(ui.page_overlay().is_some());
    }

    #[test]
    fn home_overlay_skips_rebuild_on_clock_tick() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let epoch = ui.page_view_epoch;
        ui.state.time_label = "not-now".into();
        ui.set_time_now();
        assert_eq!(ui.page_view_epoch, epoch);
        assert!(ui.page_overlay().is_some());
    }

    fn assert_overlay_hits_match_paint(ui: &SystemUi, label: &str) {
        let overlay = ui
            .page_overlay()
            .unwrap_or_else(|| panic!("{label} overlay"));
        assert!(!overlay.hits.is_empty(), "{label} hits empty");
        for hit in &overlay.hits {
            assert!(
                overlay.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "{label} hit {:?} {:?}",
                hit.widget,
                hit.rect
            );
        }
    }

    #[test]
    fn mainhub_room_inventory_step1_overlay_hits_match_paint_rects() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;

        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.rebuild();
        assert_overlay_hits_match_paint(&ui, "main hub");

        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Room;
        ui.state.worlds_in_room = true;
        ui.rebuild();
        assert_overlay_hits_match_paint(&ui, "room");

        ui.state.tab = DashTab::Inventory;
        ui.state.worlds_waiting_host = false;
        ui.state.worlds_key_stale = false;
        ui.state.session_enter_active = false;
        ui.rebuild();
        assert_overlay_hits_match_paint(&ui, "inventory");

        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.home_logged_in_as = None;
        ui.state.worlds_in_room = false;
        ui.rebuild();
        assert_overlay_hits_match_paint(&ui, "step1");

        ui.state.shell = OnboardingShell::Step1FederationStub;
        ui.rebuild();
        assert_overlay_hits_match_paint(&ui, "federation");
    }

    #[test]
    fn step1_custom_host_focus_accepts_text_input() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host_focus = true;
        ui.state.home_focus = None;
        ui.state.custom_host.clear();
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(
            ui.accepts_text_input(),
            "custom_host_focus alone must enable text/IME"
        );
        assert_eq!(ui.wants_ime(), ui.accepts_text_input());
        ui.on_text_input("localhost:4000");
        assert_eq!(ui.state.custom_host, "localhost:4000");
        ui.on_ime_commit(":1");
        assert_eq!(ui.state.custom_host, "localhost:4000:1");
    }

    #[test]
    fn step1_stale_home_focus_does_not_accept_or_pollute_identifier() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host_focus = false;
        ui.state.home_focus = Some(HomeField::Identifier);
        ui.state.home_identifier.clear();
        assert!(
            !ui.accepts_text_input(),
            "Step1 must not accept text via stale home_focus (#362)"
        );
        ui.on_text_input("should-not-leak");
        assert!(
            ui.state.home_identifier.is_empty(),
            "CUSTOM URL typing must not land in Username/Identifier on Step1"
        );
    }

    #[test]
    fn select_all_then_type_replaces_field_contents() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step2Auth;
        ui.state.home_mode = HomeMode::Register;
        ui.state.focus_home_field(HomeField::Birthday);
        ui.state.home_birthday = "2000-01-01".into();
        // Focus transition arms select-all; clear it to exercise Ctrl/Cmd+A alone.
        ui.state.field_select_all = false;
        assert!(ui.accepts_text_input());
        ui.on_select_all();
        assert!(
            ui.state.field_select_all,
            "Ctrl/Cmd+A must arm select-all from a non-selected field"
        );
        ui.on_text_input("1999-12-31");
        assert_eq!(ui.state.home_birthday, "1999-12-31");
        assert!(!ui.state.field_select_all);
    }

    #[test]
    fn paste_into_password_replaces_when_select_all_armed() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step2Auth;
        ui.state.home_mode = HomeMode::Login;
        ui.state.focus_home_field(HomeField::Password);
        ui.state.home_password = "old-secret".into();
        assert!(ui.state.field_select_all);
        assert!(ui.accepts_text_input());
        // Desktop Ctrl+V path calls on_text_input with clipboard contents (#432).
        ui.on_text_input("pasted-password");
        assert_eq!(ui.state.home_password, "pasted-password");
        assert!(!ui.state.field_select_all);
    }

    #[test]
    fn paste_ignored_when_text_input_not_accepted() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host_focus = false;
        ui.state.home_focus = Some(HomeField::Password);
        ui.state.home_password.clear();
        assert!(
            !ui.accepts_text_input(),
            "Step1 must not accept paste via stale home_focus"
        );
        ui.on_text_input("should-not-land");
        assert!(
            ui.state.home_password.is_empty(),
            "paste must not write Password when accepts_text_input is false"
        );
    }

    #[test]
    fn reclick_same_field_does_not_rearm_select_all() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step2Auth;
        ui.state.home_mode = HomeMode::Login;
        ui.state.focus_home_field(HomeField::Identifier);
        assert!(ui.state.field_select_all);
        ui.state.home_identifier = "alice".into();
        // Transition left select-all armed; re-click must disarm it.
        ui.state.focus_home_field(HomeField::Identifier);
        assert!(
            !ui.state.field_select_all,
            "re-click must clear select-all so next key appends"
        );
        ui.on_text_input("2");
        assert_eq!(ui.state.home_identifier, "alice2");
    }

    #[test]
    fn empty_text_does_not_consume_select_all() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step2Auth;
        ui.state.focus_home_field(HomeField::Identifier);
        ui.state.home_identifier = "keep".into();
        assert!(ui.state.field_select_all);
        ui.on_text_input("");
        assert!(ui.state.field_select_all);
        assert_eq!(ui.state.home_identifier, "keep");
    }

    #[test]
    fn default_birthday_starts_empty_for_easy_overwrite() {
        let ui = SystemUi::new();
        assert!(
            ui.state.home_birthday.is_empty(),
            "Birthday must not prefill 2000-01-01 (#362)"
        );
        assert_eq!(
            ui.state.home_focus, None,
            "Step1 default must not arm Identifier"
        );
    }

    #[test]
    fn step1_and_mainhub_overlay_skips_rebuild_on_clock_tick() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let epoch = ui.page_view_epoch;
        ui.state.time_label = "not-now".into();
        ui.set_time_now();
        assert_eq!(ui.page_view_epoch, epoch);
        assert!(ui.page_overlay().is_some());

        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.rebuild();
        let epoch = ui.page_view_epoch;
        ui.state.time_label = "still-not-now".into();
        ui.set_time_now();
        assert_eq!(ui.page_view_epoch, epoch);
        assert!(ui.page_overlay().is_some());
    }

    #[test]
    fn session_enter_clears_mainhub_overlay_for_cancel() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(ui.page_overlay().is_some());
        ui.state.begin_session_enter("Joining...");
        ui.rebuild();
        assert!(ui.page_overlay().is_none());
        let cancel = chrome_hit_rect(&ui, WidgetId::SessionEnterCancel).expect("cancel");
        assert_eq!(
            ui.on_click(cancel.x + 1.0, cancel.y + 1.0),
            UiAction::WorldsLeave
        );
    }

    #[test]
    fn session_enter_bus_bound_marks_wait_and_logs_phases() {
        let mut ui = SystemUi::new();
        ui.state.begin_session_enter("Joining...");
        ui.state.mark_session_enter_bus_bound();
        assert!(ui.state.session_enter_wait_since.is_some());
        assert!(!ui.state.session_enter_seen_manifest);
        assert!(ui
            .state
            .session_enter_logs
            .iter()
            .any(|l| l.contains("listening for Manifest")));
        assert!(ui
            .state
            .session_enter_title
            .contains("Waiting for host publish"));
        ui.state.apply_session_enter_progress(
            0.96,
            "Manifest OK - waiting for Frame...",
            "Manifest accepted gen=1 rev=1 - waiting for first Frame",
        );
        assert!(ui
            .state
            .session_enter_logs
            .iter()
            .any(|l| l.contains("Manifest accepted")));
    }

    fn assert_chrome_punct_folded(s: &str) {
        assert!(
            !s.contains('…') && !s.contains('—') && !s.contains('–'),
            "typographic punct must be folded: {s:?}"
        );
    }

    /// #330: typographic punct in enter title/logs folds; CJK remains.
    #[test]
    fn session_enter_folds_unicode_punct_to_ascii() {
        assert_eq!(
            super::dash::fold_chrome_ascii_punct("Waiting for Manifest…"),
            "Waiting for Manifest..."
        );
        assert_eq!(
            super::dash::fold_chrome_ascii_punct("2s — subscribed – ok"),
            "2s - subscribed - ok"
        );
        // CJK preserved; only punct folds.
        assert_eq!(
            super::dash::fold_chrome_ascii_punct("待機中… — ホスト"),
            "待機中... - ホスト"
        );

        let mut ui = SystemUi::new();
        ui.state.begin_session_enter("Joining room…");
        assert_eq!(ui.state.session_enter_title, "Joining room...");
        assert_chrome_punct_folded(&ui.state.session_enter_title);

        ui.state.set_session_enter_title("Waiting for Manifest…");
        ui.state.set_session_enter_progress(0.92);
        ui.state
            .push_session_enter_log("4s — subscribed — waiting Manifest");
        ui.state.apply_session_enter_progress(
            0.96,
            "Manifest OK — waiting for Frame…",
            "Manifest accepted gen=1 rev=1 — waiting for first Frame",
        );
        assert_eq!(
            ui.state.session_enter_title,
            "Manifest OK - waiting for Frame..."
        );
        assert_chrome_punct_folded(&ui.state.session_enter_title);
        for line in &ui.state.session_enter_logs {
            assert_chrome_punct_folded(line);
        }
        assert!(ui
            .state
            .session_enter_logs
            .iter()
            .any(|l| l.contains("4s - subscribed - waiting Manifest")));
        assert!(ui
            .state
            .session_enter_logs
            .iter()
            .any(|l| l.contains("Manifest accepted gen=1 rev=1 - waiting for first Frame")));

        // CJK title path: punct folds, non-ASCII script kept (not a full-ASCII contract).
        ui.state.set_session_enter_title("待機中… — ホスト");
        ui.state.push_session_enter_log("ログ — 進行中…");
        assert_eq!(ui.state.session_enter_title, "待機中... - ホスト");
        assert_chrome_punct_folded(&ui.state.session_enter_title);
        let last = ui.state.session_enter_logs.last().expect("cjk log");
        assert_eq!(last, "ログ - 進行中...");
        assert_chrome_punct_folded(last);
    }

    /// #330: enter-time home/worlds status follows folded title (begin / progress mirror).
    #[test]
    fn session_enter_mirrors_folded_title_to_status() {
        let mut ui = SystemUi::new();
        ui.state.begin_session_enter("Joining room…");
        ui.state.mirror_session_enter_title_to_status();
        assert_eq!(ui.state.home_status, "Joining room...");
        assert_eq!(ui.state.worlds_status, "Joining room...");
        assert_chrome_punct_folded(&ui.state.home_status);

        ui.state
            .apply_session_enter_progress(0.86, "Binding room bus…", "Opening Zenoh");
        ui.state.mirror_session_enter_title_to_status();
        assert_eq!(ui.state.session_enter_title, "Binding room bus...");
        assert_eq!(ui.state.home_status, ui.state.session_enter_title);
        assert_eq!(ui.state.worlds_status, ui.state.session_enter_title);

        // Richer enter-time status (bus bind success) still folds; may differ from title.
        ui.state.set_enter_time_status(
            "Joined as guest (not owner) — waiting for host (wanted Public)",
        );
        assert_eq!(
            ui.state.home_status,
            "Joined as guest (not owner) - waiting for host (wanted Public)"
        );
        assert_eq!(ui.state.worlds_status, ui.state.home_status);
        assert_chrome_punct_folded(&ui.state.home_status);

        // Heartbeat updates modal title only — must not wipe distinct bind status.
        let kept = ui.state.home_status.clone();
        ui.state.set_session_enter_progress(0.92);
        ui.state.set_session_enter_title("Waiting for Manifest…");
        assert_eq!(ui.state.session_enter_title, "Waiting for Manifest...");
        assert_eq!(ui.state.home_status, kept);
        assert_eq!(ui.state.worlds_status, kept);
    }

    #[test]
    fn session_shell_home_tab_does_not_escape_to_main_hub() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Room;
        ui.state.room_sub_tab = RoomSubTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.worlds_in_room = true;
        ui.state.worlds_waiting_host = true;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = chrome_hit_rect(&ui, WidgetId::TabHome).expect("home tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.state.shell, OnboardingShell::Dash);
        assert_eq!(ui.state.tab, DashTab::Home);
        assert!(ui.state.session_shell_active());
        ui.rebuild();
        // Leave lives on Room tab now (x00b6); Home keeps Dash shell (no MainHub).
        assert!(!page_has_hit(&ui, WidgetId::WorldsLeave));
        assert!(!page_has_hit(&ui, WidgetId::MainHubRefresh));
        ui.state.tab = DashTab::Room;
        ui.rebuild();
        assert!(page_has_hit(&ui, WidgetId::WorldsLeave));
    }

    #[test]
    fn session_allows_settings_and_host_rescue_enable() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Room;
        ui.state.room_sub_tab = RoomSubTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.worlds_in_room = true;
        ui.state.worlds_waiting_host = true;
        ui.state.worlds_can_host_rescue = true;
        ui.state.server_operator = false;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(page_has_hit(&ui, WidgetId::ServerOperatorToggle));
        assert!(!page_has_hit(&ui, WidgetId::WorldsHostRescue));
        let settings = chrome_hit_rect(&ui, WidgetId::TabSettings).expect("settings tab");
        assert_eq!(
            ui.on_click(settings.x + 1.0, settings.y + 1.0),
            UiAction::None
        );
        assert_eq!(ui.state.tab, DashTab::Settings);
        let settings_view = ui.settings_overlay().expect("settings overlay");
        assert!(!settings_view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsJoinRoom));
        assert!(!settings_view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::SettingsStartSession));
        // Laser + Connection profile (x0129) push Server Operator below the first page.
        scroll_settings_until_hit(&mut ui, WidgetId::ServerOperatorToggle);
        let settings_view = ui
            .settings_overlay()
            .expect("settings overlay after scroll");
        assert!(settings_view
            .hits
            .iter()
            .any(|hit| hit.widget == WidgetId::ServerOperatorToggle));
        let enable = settings_view
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::ServerOperatorToggle)
            .map(|hit| hit.rect)
            .expect("server operator toggle");
        assert_eq!(
            ui.on_click(enable[0] + 1.0, enable[1] + 1.0),
            UiAction::ServerOperatorChanged
        );
        assert!(ui.state.server_operator);
        ui.state.tab = DashTab::Room;
        ui.state.room_sub_tab = RoomSubTab::Settings;
        ui.rebuild();
        let room = ui.page_overlay().expect("room overlay");
        assert!(room.meta.iter().any(|m| {
            m.label
                .as_ref()
                .is_some_and(|l| l.text.as_str().contains("Host this room now"))
        }));
        assert!(page_has_hit(&ui, WidgetId::WorldsHostRescue));
    }

    #[test]
    fn session_shell_inventory_tab_stays_on_session() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.worlds_in_room = true;
        ui.state.worlds_waiting_host = true;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = chrome_hit_rect(&ui, WidgetId::TabInventory).expect("inventory tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.state.tab, DashTab::Home);
        assert!(ui.state.session_shell_active());
        assert!(ui
            .state
            .worlds_status
            .contains("Inventory is available when Live"));
    }

    #[test]
    fn live_session_allows_inventory_tab() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.home_session_actions_enabled = true;
        ui.state.worlds_in_room = true;
        ui.state.worlds_waiting_host = false;
        ui.state.worlds_key_stale = false;
        ui.state.session_enter_active = false;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = chrome_hit_rect(&ui, WidgetId::TabInventory).expect("inventory tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::InventoryOpen);
        assert_eq!(ui.state.tab, DashTab::Inventory);
        ui.rebuild();
        assert!(
            page_has_hit(&ui, WidgetId::InventoryRefresh),
            "Live Inventory tab must show inventory controls, not session shell"
        );
    }

    #[test]
    fn main_hub_home_reclick_skips_worlds_refresh() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = chrome_hit_rect(&ui, WidgetId::TabHome).expect("home tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.state.shell, OnboardingShell::MainHub);
    }

    #[test]
    fn main_hub_defaults_to_participation_tabs() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert_eq!(ui.state.main_hub_tab, MainHubTab::Participation);
        assert!(page_has_hit(&ui, WidgetId::MainTabParticipation));
        assert!(page_has_hit(&ui, WidgetId::MainTabOrganizing));
        assert!(page_has_hit(&ui, WidgetId::MainHubRefresh));
        assert!(!page_has_hit(&ui, WidgetId::MainHubCreateWorld));
    }

    #[test]
    fn main_hub_organizing_requires_server_operator() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.server_operator = false;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::MainTabOrganizing).expect("organizing tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        assert_eq!(action, UiAction::None);
        assert_eq!(ui.state.main_hub_tab, MainHubTab::Participation);
        assert!(ui.state.home_status.contains("Enable Server Operator"));
    }

    #[test]
    fn main_hub_organizing_tab_keeps_shell_and_shows_create() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.server_operator = true;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let rect = page_hit_rect(&ui, WidgetId::MainTabOrganizing).expect("organizing tab");
        let action = ui.on_click(rect.x + 1.0, rect.y + 1.0);
        // x0080: entering Organizing refreshes mine catalog (dormant rooms).
        assert_eq!(action, UiAction::WorldsRefresh);
        assert_eq!(ui.state.shell, OnboardingShell::MainHub);
        assert_eq!(ui.state.main_hub_tab, MainHubTab::Organizing);
        assert!(page_has_hit(&ui, WidgetId::MainHubCreateWorld));
    }

    #[test]
    fn main_hub_organizing_scroll_reveals_create_when_list_full() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::MainHub;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.server_operator = true;
        ui.state.main_hub_tab = MainHubTab::Organizing;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        // Eight owned rows fill the My-worlds window and push Create below the body.
        ui.state.worlds_rooms = (0..8)
            .map(|i| {
                (
                    format!("room-{i}"),
                    "private".into(),
                    "owner".into(),
                    "alice".into(),
                )
            })
            .collect();
        ui.rebuild();
        assert!(
            ui.state.organizing_max_scroll() > 1.0,
            "full list must overflow Organizing body"
        );
        assert!(
            !page_has_hit(&ui, WidgetId::MainHubCreateWorld),
            "Create stays clipped until scrolled"
        );
        let body = ui.state.organizing_body_rect();
        ui.on_scroll(body.x + 8.0, body.y + 8.0, ui.state.organizing_max_scroll());
        assert!(page_has_hit(&ui, WidgetId::MainHubCreateWorld));
        let create = page_hit_rect(&ui, WidgetId::MainHubCreateWorld).expect("create");
        let _ = ui.on_click(create.x + 1.0, create.y + 1.0);
        assert!(ui.state.home_create_open);
        assert_eq!(ui.state.shell, OnboardingShell::Dash);
    }

    /// x0148: signed-in Home create panel at `w × h`.
    fn create_panel_ui(tier: AgeTier, w: f32, h: f32) -> SystemUi {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.home_create_open = true;
        ui.state.canvas_w = w;
        ui.state.canvas_h = h;
        ui.state.apply_viewer_age_tier(tier);
        ui.rebuild();
        ui
    }

    const RATING_WIDGETS: [WidgetId; 3] = [
        WidgetId::HomeRatingAllAges,
        WidgetId::HomeRatingAdultSocial,
        WidgetId::HomeRatingNsfw,
    ];

    #[test]
    fn x0148_minor_create_panel_has_no_rating_picker() {
        for (w, h) in [(960.0, 540.0), (1280.0, 720.0)] {
            let ui = create_panel_ui(AgeTier::Minor, w, h);
            for id in RATING_WIDGETS {
                assert!(
                    !page_has_hit(&ui, id),
                    "minor must not see {id:?} at {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn x0148_adult_create_panel_picks_rating_and_keeps_access_grid() {
        for (w, h) in [(960.0, 540.0), (1280.0, 720.0)] {
            let mut ui = create_panel_ui(AgeTier::Adult, w, h);
            for id in RATING_WIDGETS {
                assert!(page_has_hit(&ui, id), "adult must see {id:?} at {w}x{h}");
            }
            assert!(
                page_has_hit(&ui, WidgetId::HomeAccessPublic),
                "access grid must stay reachable at {w}x{h}"
            );
            assert_eq!(ui.state.home_content_rating, ContentRating::AllAges);
            let nsfw = page_hit_rect(&ui, WidgetId::HomeRatingNsfw).expect("nsfw");
            let _ = ui.on_click(nsfw.x + 1.0, nsfw.y + 1.0);
            assert_eq!(ui.state.home_content_rating, ContentRating::Nsfw);
            let all = page_hit_rect(&ui, WidgetId::HomeRatingAllAges).expect("all ages");
            let _ = ui.on_click(all.x + 1.0, all.y + 1.0);
            assert_eq!(ui.state.home_content_rating, ContentRating::AllAges);
        }
    }

    #[test]
    fn x0148_viewer_age_tier_downgrade_clamps_adult_selection() {
        let mut ui = create_panel_ui(AgeTier::Adult, 1280.0, 720.0);
        ui.state.home_content_rating = ContentRating::AdultSocial;
        // Account switch / re-login as a minor must not keep an adult band selected.
        ui.state.apply_viewer_age_tier(AgeTier::Minor);
        assert_eq!(ui.state.home_content_rating, ContentRating::AllAges);
        ui.rebuild();
        for id in RATING_WIDGETS {
            assert!(!page_has_hit(&ui, id));
        }
    }

    #[test]
    fn x0148_desktop_never_adopts_peer_tier_or_adult_rating() {
        // XR (no token) pushes a form claiming Adult + Nsfw.
        let mut xr = DashState {
            home_session_actions_enabled: false,
            ..DashState::default()
        };
        xr.viewer_age_tier = AgeTier::Adult;
        xr.home_content_rating = ContentRating::Nsfw;
        let forged = SharedDashLogic::from_state(&xr);

        // Desktop holds a minor token.
        let mut desktop = DashState::default();
        assert!(desktop.home_session_actions_enabled);
        desktop.home_logged_in_as = Some("alice".into());
        desktop.apply_viewer_age_tier(AgeTier::Minor);
        forged.apply_form_to(&mut desktop);
        assert_eq!(desktop.viewer_age_tier, AgeTier::Minor);
        assert_eq!(desktop.home_content_rating, ContentRating::AllAges);
        assert!(!desktop.content_rating_picker_visible());
    }

    #[test]
    fn x0148_xr_latches_desktop_tier_and_only_desktop_writes_it() {
        let mut desktop = DashState::default();
        desktop.apply_viewer_age_tier(AgeTier::Adult);
        let mut store = SharedDashLogic::from_state(&desktop);
        assert_eq!(store.viewer_age_tier, AgeTier::Adult);

        // XR latches Desktop's tier from the store.
        let mut xr = DashState {
            home_session_actions_enabled: false,
            ..DashState::default()
        };
        assert!(store.apply_form_to(&mut xr));
        assert_eq!(xr.viewer_age_tier, AgeTier::Adult);
        // XR's own push must not overwrite the store tier (nor count as a diff).
        xr.viewer_age_tier = AgeTier::Minor;
        assert!(store.form_eq(&xr));
        store.write_form_from(&xr);
        assert_eq!(store.viewer_age_tier, AgeTier::Adult);
    }

    #[test]
    fn x0148_create_panel_picker_fits_inside_panel() {
        for (w, h) in [(960.0, 540.0), (1280.0, 720.0)] {
            let ui = create_panel_ui(AgeTier::Adult, w, h);
            // Start button is anchored 8 px above the create body's bottom edge.
            let start = page_hit_rect(&ui, WidgetId::HomeStartSession).expect("start");
            let panel_bottom = start.y + start.h + 8.0;
            let all = page_hit_rect(&ui, WidgetId::HomeRatingAllAges).expect("all ages");
            let social = page_hit_rect(&ui, WidgetId::HomeRatingAdultSocial).expect("social");
            let nsfw = page_hit_rect(&ui, WidgetId::HomeRatingNsfw).expect("nsfw");
            for r in [all, social, nsfw] {
                assert!(
                    r.y + r.h <= panel_bottom + 0.5,
                    "rating row clipped at {w}x{h}: bottom {} > panel {}",
                    r.y + r.h,
                    panel_bottom
                );
                // "(*) Adult social" at 0.9 needs roughly 110 px.
                assert!(r.w >= 100.0, "rating button too narrow at {w}x{h}: {}", r.w);
            }
            assert!(all.x + all.w <= social.x && social.x + social.w <= nsfw.x);
        }
    }

    #[test]
    fn x0148_picker_requires_signed_in_adult() {
        let mut state = DashState::default();
        state.viewer_age_tier = AgeTier::Adult;
        state.home_logged_in_as = None;
        assert!(!state.content_rating_picker_visible());
        state.home_logged_in_as = Some("alice".into());
        assert!(state.content_rating_picker_visible());
        state.apply_viewer_age_tier(AgeTier::Minor);
        assert!(!state.content_rating_picker_visible());
    }

    #[test]
    fn settings_server_operator_toggle_persists_action() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.server_operator = false;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        // Laser + Connection profile (x0129) push Server Operator below the first page.
        scroll_settings_until_hit(&mut ui, WidgetId::ServerOperatorToggle);
        let rect = ui
            .settings_overlay()
            .expect("settings overlay")
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::ServerOperatorToggle)
            .map(|hit| hit.rect)
            .expect("server operator toggle");
        let action = ui.on_click(rect[0] + 1.0, rect[1] + 1.0);
        assert_eq!(action, UiAction::ServerOperatorChanged);
        assert!(ui.state.server_operator);
    }

    #[test]
    fn settings_connection_profile_switch_frick_applies_and_resigns() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.home_session_actions_enabled = true;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host = "https://lab.example".into();
        ui.state.custom_endpoints_manual = true;
        ui.state
            .set_custom_endpoints(&crate::operator_prefs::Endpoints {
                auth_url: "https://lab.example".into(),
                world_url: "https://lab.example".into(),
                assets_url: "https://lab.example".into(),
                zenoh_connect: "tls/lab.example:7447".into(),
            });
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        // Laser ends ~706px; Connection Switch rows need more than a half-panel scroll.
        ui.state.scroll_settings_by(720.0);
        ui.rebuild();
        let settings = ui.settings_overlay().expect("settings");
        assert!(
            settings
                .hits
                .iter()
                .any(|h| h.widget == WidgetId::SettingsConnSwitchFrick),
            "Connection profile FRICK Use must be hittable"
        );
        // x0131: FRICK Use + host + Apply paint as control; Switch row behind Use is card.
        let card = crate::spatial_lens::glass::card_payload();
        let control = crate::spatial_lens::glass::control_payload();
        let use_hit = settings
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnSwitchFrick)
            .expect("frick use hit");
        let use_meta = settings
            .paint
            .prims
            .iter()
            .zip(settings.meta.iter())
            .find(|(p, _)| p.rect == use_hit.rect)
            .map(|(_, m)| m)
            .expect("frick use paint");
        assert_eq!(use_meta.rounded_payload, Some(control));
        let host_hit = settings
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnHost)
            .expect("host hit");
        let host_meta = settings
            .paint
            .prims
            .iter()
            .zip(settings.meta.iter())
            .find(|(p, _)| p.rect == host_hit.rect)
            .map(|(_, m)| m)
            .expect("host paint");
        assert_eq!(host_meta.rounded_payload, Some(control));
        let apply_hit = settings
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnApply)
            .expect("apply hit");
        let apply_meta = settings
            .paint
            .prims
            .iter()
            .zip(settings.meta.iter())
            .find(|(p, _)| p.rect == apply_hit.rect)
            .map(|(_, m)| m)
            .expect("apply paint");
        assert_eq!(apply_meta.rounded_payload, Some(control));
        // Switch row card is the wider rect containing Use (same y band, larger w).
        assert!(
            settings
                .paint
                .prims
                .iter()
                .zip(settings.meta.iter())
                .any(|(p, m)| {
                    m.rounded_payload == Some(card)
                        && p.rect[1] <= use_hit.rect[1] + 1.0
                        && p.rect[1] + p.rect[3] >= use_hit.rect[1] + use_hit.rect[3] - 1.0
                        && p.rect[2] > use_hit.rect[2]
                }),
            "FRICK Switch row should be a wider G0 card behind Use"
        );
        let rect = use_hit.rect;
        assert_eq!(
            ui.on_click(rect[0] + 1.0, rect[1] + 1.0),
            UiAction::ApplyOperatorEndpoints
        );
        assert_eq!(ui.state.operator, OperatorKind::Official);
        assert!(ui.state.home_logged_in_as.is_none());
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);
        assert!(!ui.state.custom_endpoints_manual);
    }

    #[test]
    fn settings_connection_profile_recent_and_edit_share_prefs_with_step1() {
        let _g = crate::operator_prefs::prefs_env_lock_for_tests();
        let dir = std::env::temp_dir().join(format!("alchemy-x0129-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prev_appdata = std::env::var_os("APPDATA");
        let prev_home = std::env::var_os("HOME");
        std::env::set_var("APPDATA", &dir);
        std::env::set_var("HOME", &dir);

        let ep = crate::operator_prefs::Endpoints {
            auth_url: "https://edit.example".into(),
            world_url: "https://edit.example".into(),
            assets_url: "https://edit.example".into(),
            zenoh_connect: "tls/relay.other:7447".into(),
        };
        crate::operator_prefs::update_prefs(|prefs| {
            prefs.upsert_recent_profile("edit.example".into(), &ep);
        });

        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_session_actions_enabled = true;
        ui.state.home_logged_in_as = None;
        ui.state.reload_connection_profiles();
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.scroll_settings_by(720.0);
        ui.rebuild();

        assert!(
            !ui.state.connection_profiles.is_empty(),
            "Settings must see the same Recent prefs as Step1"
        );
        let recent = ui
            .settings_overlay()
            .expect("settings")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnRecent0)
            .map(|h| h.rect)
            .expect("recent use");
        assert_eq!(
            ui.on_click(recent[0] + 1.0, recent[1] + 1.0),
            UiAction::ApplyOperatorEndpoints
        );
        assert_eq!(ui.state.operator, OperatorKind::Custom);
        assert!(ui.state.custom_endpoints_manual);
        assert_eq!(ui.state.custom_auth_url, "https://edit.example");
        assert_eq!(ui.state.custom_zenoh_connect, "tls/relay.other:7447");
        assert_eq!(ui.state.shell, OnboardingShell::Step2Auth);

        // Simulate Desktop apply path writing prefs (same RMW as session_flow).
        let custom_host = ui.state.custom_host.clone();
        let custom_manual = ui.state.custom_endpoints_manual;
        let operator = ui.state.operator;
        let applied = ui.state.current_connection_endpoints();
        crate::operator_prefs::update_prefs(|prefs| {
            prefs.operator_chosen = true;
            prefs.operator = operator;
            prefs.custom_host = custom_host.clone();
            prefs.custom_endpoints_manual = custom_manual;
            prefs.apply_endpoints(&applied);
            prefs.upsert_recent_profile(
                crate::operator_prefs::display_name_for_connection(&custom_host, &applied),
                &applied,
            );
        });

        // Step1 Recent reload must see the same Auth-keyed profile.
        ui.state.shell = OnboardingShell::Step1Operator;
        ui.state.reload_connection_profiles();
        let step1 = ui
            .state
            .connection_profiles
            .iter()
            .find(|p| p.auth_url == "https://edit.example")
            .expect("Step1 Recent must include Settings-applied profile");
        assert_eq!(step1.zenoh_connect, "tls/relay.other:7447");

        let prefs = crate::operator_prefs::load();
        assert_eq!(prefs.operator, OperatorKind::Custom);
        assert!(prefs.custom_endpoints_manual);
        assert_eq!(prefs.zenoh_connect, "tls/relay.other:7447");

        match prev_appdata {
            Some(v) => std::env::set_var("APPDATA", v),
            None => std::env::remove_var("APPDATA"),
        }
        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_connection_profile_blocks_while_in_session() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.home_session_actions_enabled = true;
        ui.state.worlds_in_room = true;
        ui.state.worlds_waiting_host = true;
        ui.state.operator = OperatorKind::Custom;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.scroll_settings_by(720.0);
        ui.rebuild();
        let rect = ui
            .settings_overlay()
            .expect("settings")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnSwitchFrick)
            .map(|h| h.rect)
            .expect("frick use");
        assert_eq!(ui.on_click(rect[0] + 1.0, rect[1] + 1.0), UiAction::None);
        assert!(ui.state.home_status.contains("Leave"));
        assert_eq!(ui.state.operator, OperatorKind::Custom);
        assert!(ui.state.home_logged_in_as.is_some());
        // Apply must not mutate operator before the Leave-first gate.
        ui.state.operator = OperatorKind::Official;
        let apply = ui
            .settings_overlay()
            .expect("settings")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnApply)
            .map(|h| h.rect)
            .expect("apply");
        assert_eq!(ui.on_click(apply[0] + 1.0, apply[1] + 1.0), UiAction::None);
        assert_eq!(ui.state.operator, OperatorKind::Official);
    }

    #[test]
    fn settings_connection_advanced_edit_accepts_text() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_session_actions_enabled = true;
        ui.state.operator = OperatorKind::Custom;
        ui.state.custom_host = "https://lab.example".into();
        ui.state.refresh_custom_endpoints_from_host();
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.state.scroll_settings_by(720.0);
        ui.rebuild();
        let adv = ui
            .settings_overlay()
            .expect("settings")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnAdvanced)
            .map(|h| h.rect)
            .expect("advanced");
        assert_eq!(ui.on_click(adv[0] + 1.0, adv[1] + 1.0), UiAction::None);
        assert!(ui.state.custom_advanced_open);
        // Focus Relay via the same path as the Advanced field hit (x0127 model).
        ui.state.focus_custom_endpoint(CustomEndpointField::Relay);
        assert!(ui.accepts_text_input());
        ui.on_text_input("tls/relay.other:7447");
        assert!(ui.state.custom_endpoints_manual);
        assert_eq!(ui.state.custom_zenoh_connect, "tls/relay.other:7447");
        // Apply sits above the Advanced fields — keep that scroll for the hit.
        ui.rebuild();
        let apply = ui
            .settings_overlay()
            .expect("settings")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::SettingsConnApply)
            .map(|h| h.rect)
            .expect("apply");
        assert_eq!(
            ui.on_click(apply[0] + 1.0, apply[1] + 1.0),
            UiAction::ApplyOperatorEndpoints
        );
        assert_eq!(ui.state.custom_zenoh_connect, "tls/relay.other:7447");
        assert!(ui.state.custom_endpoints_manual);
    }

    #[test]
    fn settings_laser_show_in_desktop_and_nudge() {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Settings;
        ui.state.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        let show = ui
            .settings_overlay()
            .expect("settings overlay")
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::LaserShowInDesktopToggle)
            .map(|hit| hit.rect)
            .expect("laser show in desktop");
        assert_eq!(
            ui.on_click(show[0] + 1.0, show[1] + 1.0),
            UiAction::LaserConfigChanged
        );
        assert!(ui.state.laser.show_lasers_in_desktop_mode);
        let before = ui.state.laser.laser_smooth_speed;
        let inc = ui
            .settings_overlay()
            .expect("settings overlay")
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::LaserSmoothInc)
            .map(|hit| hit.rect)
            .expect("smooth speed +");
        assert_eq!(
            ui.on_click(inc[0] + 1.0, inc[1] + 1.0),
            UiAction::LaserConfigChanged
        );
        assert!(ui.state.laser.laser_smooth_speed > before);
        let reset = ui
            .settings_overlay()
            .expect("settings overlay")
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::LaserResetDefaults)
            .map(|hit| hit.rect)
            .expect("laser reset");
        assert_eq!(
            ui.on_click(reset[0] + 1.0, reset[1] + 1.0),
            UiAction::LaserConfigChanged
        );
        assert_eq!(ui.state.laser, InteractionLaserConfig::default());
    }

    #[test]
    fn chrome_only_push_does_not_clobber_peer_form() {
        let dash = Mutex::new(SharedDashStore::default());
        {
            let mut store = dash.lock().unwrap();
            store.logic.home_identifier = "peer-typed".into();
            store.revision = 3;
            store.chrome_revision = 1;
            store.logic.open = false;
        }

        let mut ui = SystemUi::new();
        ui.dash_logic_rev = 3;
        ui.dash_chrome_rev = 1;
        ui.state.open = false;
        ui.state.home_identifier.clear();
        ui.toggle(); // chrome-only dirty
        ui.push_dash_store(&dash);

        let store = dash.lock().unwrap();
        assert!(store.logic.open);
        assert_eq!(store.chrome_revision, 2);
        assert_eq!(store.revision, 3, "form revision must stay");
        assert_eq!(store.logic.home_identifier, "peer-typed");
    }

    #[test]
    fn form_dirty_still_pulls_peer_chrome() {
        let dash = Mutex::new(SharedDashStore::default());
        {
            let mut store = dash.lock().unwrap();
            store.logic.open = true;
            store.logic.tab = DashTab::Settings;
            store.logic.home_identifier = "seed".into();
            store.revision = 1;
            store.chrome_revision = 2;
        }

        let mut ui = SystemUi::new();
        ui.dash_logic_rev = 1;
        ui.dash_chrome_rev = 1;
        ui.state.open = false;
        ui.state.tab = DashTab::Home;
        ui.state.home_identifier = "typing...".into();
        ui.mark_dash_form_dirty();

        assert!(ui.pull_dash_store(&dash));
        assert!(ui.state.open);
        assert_eq!(ui.state.tab, DashTab::Settings);
        assert_eq!(ui.state.home_identifier, "typing...");
        assert!(ui.dash_form_dirty);
    }

    #[test]
    fn stale_chrome_push_does_not_clobber_newer_peer_chrome() {
        let dash = Mutex::new(SharedDashStore::default());
        {
            let mut store = dash.lock().unwrap();
            store.logic.open = false;
            store.chrome_revision = 1;
            store.revision = 1;
        }

        let mut a = SystemUi::new();
        a.dash_chrome_rev = 1;
        a.dash_logic_rev = 1;
        a.state.open = false;
        a.toggle(); // local open=true, chrome_dirty, still thinks rev=1

        // Peer B publishes open=false-> already false, but advances chrome via tab.
        {
            let mut store = dash.lock().unwrap();
            store.logic.open = false;
            store.logic.tab = DashTab::Exit;
            store.chrome_revision = 2;
        }

        a.push_dash_store(&dash);
        let store = dash.lock().unwrap();
        assert_eq!(store.chrome_revision, 2);
        assert!(!store.logic.open);
        assert_eq!(store.logic.tab, DashTab::Exit);
        assert!(!a.state.open);
        assert_eq!(a.state.tab, DashTab::Exit);
        assert!(!a.dash_chrome_dirty);
    }

    #[test]
    fn desktop_apply_chrome_does_not_latch_peer_in_session() {
        let logic = SharedDashLogic {
            in_session: true,
            tab: DashTab::Home,
            shell: OnboardingShell::Dash,
            open: true,
            ..Default::default()
        };
        let mut desktop = DashState {
            home_session_actions_enabled: true,
            in_session_peer: false,
            worlds_in_room: false,
            ..Default::default()
        };
        logic.apply_chrome_to(&mut desktop);
        assert!(
            !desktop.in_session_peer,
            "Desktop must not latch peer in_session into in_session_peer"
        );
        assert!(!desktop.inventory_blocked());
    }

    #[test]
    fn xr_apply_chrome_echoes_in_session_peer() {
        let logic = SharedDashLogic {
            in_session: true,
            inventory_live: false,
            tab: DashTab::Home,
            shell: OnboardingShell::Dash,
            open: true,
            ..Default::default()
        };
        let mut xr = DashState {
            home_session_actions_enabled: false,
            in_session_peer: false,
            inventory_live_peer: false,
            ..Default::default()
        };
        logic.apply_chrome_to(&mut xr);
        assert!(xr.in_session_peer);
        assert!(!xr.inventory_live_peer);
        assert!(xr.inventory_blocked());
    }

    #[test]
    fn inventory_unblocked_when_live() {
        let desktop = DashState {
            home_session_actions_enabled: true,
            worlds_in_room: true,
            worlds_waiting_host: false,
            worlds_key_stale: false,
            session_enter_active: false,
            ..Default::default()
        };
        assert!(desktop.inventory_live_allowed());
        assert!(!desktop.inventory_blocked());

        let waiting = DashState {
            home_session_actions_enabled: true,
            worlds_in_room: true,
            worlds_waiting_host: true,
            ..Default::default()
        };
        assert!(waiting.inventory_blocked());

        let xr_live = DashState {
            home_session_actions_enabled: false,
            in_session_peer: true,
            inventory_live_peer: true,
            ..Default::default()
        };
        assert!(!xr_live.inventory_blocked());
    }

    #[test]
    fn leave_cas_miss_keeps_main_hub_and_retries_in_session_false() {
        let dash = Mutex::new(SharedDashStore::default());
        {
            let mut store = dash.lock().unwrap();
            store.logic.open = true;
            store.logic.shell = OnboardingShell::Dash;
            store.logic.tab = DashTab::Home;
            store.logic.in_session = true; // XR still echoing pre-Leave
            store.chrome_revision = 2;
        }

        let mut desktop = SystemUi::new();
        desktop.state.home_session_actions_enabled = true;
        desktop.state.open = true;
        desktop.state.shell = OnboardingShell::MainHub;
        desktop.state.tab = DashTab::Home;
        desktop.state.worlds_in_room = false;
        desktop.state.worlds_waiting_host = false;
        desktop.state.worlds_key_stale = false;
        desktop.state.in_session_peer = false;
        desktop.dash_chrome_rev = 1; // stale vs store rev 2
        desktop.dash_chrome_dirty = true;

        desktop.push_dash_store(&dash);

        assert_eq!(desktop.state.shell, OnboardingShell::MainHub);
        assert!(!desktop.state.in_session_for_store());
        assert!(
            desktop.dash_chrome_dirty,
            "must retry push so store.in_session becomes false"
        );

        // Second push (rev now matches after adopt) writes false.
        desktop.dash_chrome_rev = dash.lock().unwrap().chrome_revision;
        desktop.push_dash_store(&dash);
        let store = dash.lock().unwrap();
        assert!(!store.logic.in_session);
        assert_eq!(store.logic.shell, OnboardingShell::MainHub);
        assert!(!desktop.dash_chrome_dirty);
    }

    #[test]
    fn join_cas_miss_retries_in_session_true() {
        let dash = Mutex::new(SharedDashStore::default());
        {
            let mut store = dash.lock().unwrap();
            store.logic.open = true;
            store.logic.shell = OnboardingShell::MainHub;
            store.logic.tab = DashTab::Home;
            store.logic.in_session = false; // peer lagging behind Join
            store.chrome_revision = 2;
        }

        let mut desktop = SystemUi::new();
        desktop.state.home_session_actions_enabled = true;
        desktop.state.open = true;
        desktop.state.shell = OnboardingShell::Dash;
        desktop.state.tab = DashTab::Home;
        desktop.state.worlds_in_room = true;
        desktop.state.worlds_waiting_host = true;
        desktop.dash_chrome_rev = 1;
        desktop.dash_chrome_dirty = true;

        desktop.push_dash_store(&dash);
        assert!(desktop.state.session_shell_active());
        assert_eq!(desktop.state.shell, OnboardingShell::Dash);
        assert!(desktop.dash_chrome_dirty);

        desktop.dash_chrome_rev = dash.lock().unwrap().chrome_revision;
        desktop.push_dash_store(&dash);
        let store = dash.lock().unwrap();
        assert!(store.logic.in_session);
        assert_eq!(store.logic.shell, OnboardingShell::Dash);
    }

    #[test]
    fn form_only_push_does_not_rewrite_chrome() {
        let dash = Mutex::new(SharedDashStore::default());
        {
            let mut store = dash.lock().unwrap();
            store.logic.open = true;
            store.logic.tab = DashTab::Settings;
            store.chrome_revision = 5;
            store.revision = 2;
        }

        let mut ui = SystemUi::new();
        ui.dash_chrome_rev = 5;
        ui.dash_logic_rev = 2;
        ui.state.open = false; // stale local chrome - must not be written
        ui.state.tab = DashTab::Home;
        ui.state.home_identifier = "alice".into();
        ui.mark_dash_form_dirty();
        ui.push_dash_store(&dash);

        let store = dash.lock().unwrap();
        assert!(store.logic.open);
        assert_eq!(store.logic.tab, DashTab::Settings);
        assert_eq!(store.chrome_revision, 5);
        assert_eq!(store.revision, 3);
        assert_eq!(store.logic.home_identifier, "alice");
    }

    #[test]
    fn noop_form_dirty_does_not_bump_revision() {
        let dash = Mutex::new(SharedDashStore::default());
        {
            let mut store = dash.lock().unwrap();
            store.logic.home_status = "same".into();
            store.revision = 4;
        }

        let mut ui = SystemUi::new();
        ui.dash_logic_rev = 4;
        ui.state.home_status = "same".into();
        ui.mark_dash_form_dirty();
        ui.push_dash_store(&dash);

        let store = dash.lock().unwrap();
        assert_eq!(store.revision, 4);
        assert!(!ui.dash_form_dirty);
    }

    #[test]
    fn official_keyboard_hidden_without_text_focus() {
        let mut ui = SystemUi::new();
        ui.set_canvas_size(960, 540);
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_focus = None;
        ui.rebuild();
        assert!(ui.keyboard_overlay().is_none());
        assert!(!ui.keyboard.visible);
    }

    fn focus_home_identifier() -> SystemUi {
        let mut ui = SystemUi::new();
        ui.set_canvas_size(960, 540);
        ui.state.open = true;
        ui.state.shell = OnboardingShell::Dash;
        ui.state.tab = DashTab::Home;
        ui.state.home_focus = Some(HomeField::Identifier);
        ui.state.home_logged_in_as = None;
        ui.rebuild();
        ui
    }

    fn focus_home_identifier_vr_kb() -> SystemUi {
        let mut ui = focus_home_identifier();
        ui.vr_keyboard_enabled = true;
        ui.rebuild();
        ui
    }

    fn click_key(ui: &mut SystemUi, id: crate::virtual_keyboard::KeyId) -> UiAction {
        use crate::virtual_keyboard::key_face_rects;
        let faces = key_face_rects(&mut ui.keyboard);
        let (rect, _) = faces.iter().find(|(_, k)| *k == id).expect("key");
        ui.on_keyboard_click(rect[0] + 1.0, rect[1] + 1.0)
    }

    #[test]
    fn official_keyboard_hidden_on_desktop_even_with_focus() {
        let ui = focus_home_identifier();
        assert!(!ui.vr_keyboard_enabled);
        assert!(ui.accepts_text_input());
        assert!(ui.keyboard_overlay().is_none());
        assert!(!ui.keyboard.visible);
    }

    #[test]
    fn official_keyboard_xr_queues_ime_inject_not_direct_write() {
        use crate::surface::ImeKeyInject;
        use crate::virtual_keyboard::KeyId;

        let mut ui = focus_home_identifier_vr_kb();
        assert!(ui.accepts_text_input());
        assert!(ui.wants_ime());
        assert!(!ui.focus_is_secret());
        assert!(ui.keyboard_overlay().is_some());
        assert_eq!(click_key(&mut ui, KeyId::Char('a')), UiAction::None);
        assert!(
            ui.state.home_identifier.is_empty(),
            "XR KB must not direct-write; got {:?}",
            ui.state.home_identifier
        );
        assert_eq!(ui.drain_ime_injects(), vec![ImeKeyInject::Char('a')]);
    }

    fn focus_home_password_vr_kb() -> SystemUi {
        let mut ui = focus_home_identifier_vr_kb();
        ui.state.home_focus = Some(HomeField::Password);
        ui.rebuild();
        ui
    }

    #[test]
    fn official_keyboard_xr_password_bypasses_ime_inject() {
        use crate::virtual_keyboard::KeyId;

        let mut ui = focus_home_password_vr_kb();
        assert!(ui.accepts_text_input());
        assert!(ui.focus_is_secret());
        assert!(
            !ui.wants_ime(),
            "secret focus must keep Desktop IME allowed=false"
        );
        assert_eq!(click_key(&mut ui, KeyId::Char('s')), UiAction::None);
        assert_eq!(click_key(&mut ui, KeyId::Char('e')), UiAction::None);
        assert_eq!(ui.state.home_password, "se");
        assert!(
            ui.drain_ime_injects().is_empty(),
            "password must never enter pending_ime_injects / SendInput"
        );
        assert_eq!(click_key(&mut ui, KeyId::Backspace), UiAction::None);
        assert_eq!(ui.state.home_password, "s");
        assert!(ui.drain_ime_injects().is_empty());
        // IME chrome keys are no-ops on secret fields (still no inject queue).
        assert_eq!(click_key(&mut ui, KeyId::ImeToggle), UiAction::None);
        assert_eq!(click_key(&mut ui, KeyId::ImeLang), UiAction::None);
        assert!(ui.drain_ime_injects().is_empty());
    }

    #[test]
    fn focusing_password_cancels_prior_ime_composition() {
        use crate::surface::ImeKeyInject;

        let mut ui = focus_home_identifier_vr_kb();
        ui.ime_preedit = "にほん".into();
        let hit = ui
            .page_overlay()
            .expect("home page")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::HomeFieldPassword)
            .cloned()
            .expect("password field hit");
        let [x, y, _, _] = hit.rect;
        let _ = ui.on_click(x + 1.0, y + 1.0);
        assert!(ui.ime_preedit.is_empty());
        assert!(ui.focus_is_secret());
        let injects = ui.drain_ime_injects();
        assert_eq!(
            injects,
            vec![ImeKeyInject::CancelComposition],
            "entering password must cancel leftover OS composition only"
        );
    }

    #[test]
    fn wants_ime_false_while_password_focused() {
        let mut ui = focus_home_identifier();
        assert!(ui.wants_ime());
        ui.state.home_focus = Some(HomeField::Password);
        assert!(ui.accepts_text_input());
        assert!(
            !ui.wants_ime(),
            "password must keep set_ime_allowed(false) on Desktop"
        );
        ui.on_text_input("secret");
        assert_eq!(ui.state.home_password, "secret");
    }

    #[test]
    fn ime_commit_and_preedit_rejected_on_secret_focus() {
        let mut ui = focus_home_identifier();
        ui.on_ime_preedit("に", Some((0, 1)));
        assert_eq!(ui.ime_preedit(), "に");
        assert_eq!(ui.state.ime_preedit_paint, "に");
        ui.state.home_focus = Some(HomeField::Password);
        // Late Preedit / Commit after focus move must not touch home_password.
        ui.on_ime_preedit("にほん", Some((0, 3)));
        assert!(ui.ime_preedit().is_empty());
        assert!(
            ui.state.ime_preedit_paint.is_empty(),
            "secret Preedit reject must clear field paint suffix"
        );
        ui.on_ime_commit("日本");
        assert!(
            ui.state.home_password.is_empty(),
            "OS IME Commit must not write secret fields; got {:?}",
            ui.state.home_password
        );
    }

    #[test]
    fn password_reclick_does_not_requeue_cancel() {
        let mut ui = focus_home_identifier();
        let hit = ui
            .page_overlay()
            .expect("home page")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::HomeFieldPassword)
            .cloned()
            .expect("password field hit");
        let [x, y, _, _] = hit.rect;
        let _ = ui.on_click(x + 1.0, y + 1.0);
        assert_eq!(ui.drain_ime_injects().len(), 1);
        let _ = ui.on_click(x + 1.0, y + 1.0);
        assert!(
            ui.drain_ime_injects().is_empty(),
            "already-secret re-click must not re-queue CancelComposition"
        );
    }

    #[test]
    fn tab_into_password_cancels_composition_like_click() {
        use crate::surface::ImeKeyInject;

        let mut ui = focus_home_identifier();
        ui.ime_preedit = "にほん".into();
        ui.state.home_mode = HomeMode::Login;
        ui.on_home_tab_key();
        assert_eq!(ui.state.home_focus, Some(HomeField::Password));
        assert!(ui.ime_preedit.is_empty());
        assert_eq!(
            ui.drain_ime_injects(),
            vec![ImeKeyInject::CancelComposition],
            "Tab → Password must cancel OS composition (not click-only)"
        );
    }

    #[test]
    fn desktop_password_click_cancels_without_vr_keyboard() {
        use crate::surface::ImeKeyInject;

        let mut ui = focus_home_identifier();
        assert!(!ui.vr_keyboard_enabled);
        ui.ime_preedit = "あ".into();
        let hit = ui
            .page_overlay()
            .expect("home page")
            .hits
            .iter()
            .find(|h| h.widget == WidgetId::HomeFieldPassword)
            .cloned()
            .expect("password field hit");
        let [x, y, _, _] = hit.rect;
        let _ = ui.on_click(x + 1.0, y + 1.0);
        assert!(ui.focus_is_secret());
        assert!(ui.ime_preedit.is_empty());
        assert_eq!(
            ui.drain_ime_injects(),
            vec![ImeKeyInject::CancelComposition],
            "Desktop Solo password click must cancel composition too"
        );
    }

    #[test]
    fn ime_snapshot_ignored_while_secret_focused() {
        use crate::surface::{ImeFace, ImeSnapshot};

        let mut ui = focus_home_password_vr_kb();
        ui.ime_preedit = "stale".into();
        ui.keyboard.set_ime_chrome(true, "あ");
        assert!(ui.apply_ime_snapshot(ImeSnapshot {
            generation: 1,
            preedit: "にほん".into(),
            candidates: vec!["日本".into()],
            selected: Some(0),
            ime_open: true,
            face: ImeFace::Japanese,
        }));
        assert!(
            ui.ime_preedit().is_empty(),
            "secret focus must not adopt OS preedit"
        );
        assert!(!ui.candidates.visible);
        assert!(!ui.keyboard.ime_on);
    }

    #[test]
    fn official_keyboard_shift_uppercase_and_hit_paint() {
        use crate::surface::ImeKeyInject;
        use crate::virtual_keyboard::{key_face_rects, KeyId};

        let mut ui = focus_home_identifier_vr_kb();
        let faces = key_face_rects(&mut ui.keyboard);
        let paint_rects: Vec<[f32; 4]> = ui
            .keyboard_overlay()
            .expect("keyboard")
            .paint
            .prims
            .iter()
            .map(|p| p.rect)
            .collect();
        assert!(!faces.is_empty());
        for (rect, _) in &faces {
            assert!(
                paint_rects.iter().any(|p| p == rect),
                "key face {:?} missing from keyboard paint",
                rect
            );
        }
        assert_eq!(click_key(&mut ui, KeyId::Shift), UiAction::None);
        assert_eq!(click_key(&mut ui, KeyId::Char('a')), UiAction::None);
        assert_eq!(ui.drain_ime_injects(), vec![ImeKeyInject::Char('A')]);
        assert!(ui.state.home_identifier.is_empty());
    }

    #[test]
    fn official_keyboard_backspace_enter_hide_sink() {
        use crate::surface::ImeKeyInject;
        use crate::virtual_keyboard::KeyId;

        let mut ui = focus_home_identifier_vr_kb();
        assert_eq!(click_key(&mut ui, KeyId::Char('a')), UiAction::None);
        assert_eq!(click_key(&mut ui, KeyId::Backspace), UiAction::None);
        assert_eq!(
            ui.drain_ime_injects(),
            vec![ImeKeyInject::Char('a'), ImeKeyInject::Backspace]
        );

        let mut via_key = focus_home_identifier_vr_kb();
        assert_eq!(click_key(&mut via_key, KeyId::Enter), UiAction::None);
        assert_eq!(via_key.drain_ime_injects(), vec![ImeKeyInject::Enter]);

        let mut ui = focus_home_identifier_vr_kb();
        assert_eq!(click_key(&mut ui, KeyId::Hide), UiAction::None);
        assert!(ui.state.home_focus.is_none());
        assert!(!ui.accepts_text_input());
        assert!(ui.keyboard_overlay().is_none());
        assert_eq!(
            ui.drain_ime_injects(),
            vec![ImeKeyInject::CancelComposition],
            "Hide must cancel IME only — never Escape/Dash-toggle inject"
        );
        assert!(ui.state.open, "Hide must not close Dash");
    }

    #[test]
    fn official_keyboard_ime_toggle_and_lang_queue_inject() {
        use crate::surface::ImeKeyInject;
        use crate::virtual_keyboard::KeyId;

        let mut ui = focus_home_identifier_vr_kb();
        assert_eq!(click_key(&mut ui, KeyId::ImeToggle), UiAction::None);
        assert_eq!(click_key(&mut ui, KeyId::ImeLang), UiAction::None);
        assert_eq!(
            ui.drain_ime_injects(),
            vec![ImeKeyInject::ImeToggle, ImeKeyInject::ImeCycleProfile]
        );
    }

    #[test]
    fn preedit_fallback_candidates_paint_strip() {
        use crate::surface::{ImeFace, ImeSnapshot};

        // Desktop publish path fills empty OS lists from preedit before XR pull.
        let mut snap = ImeSnapshot {
            preedit: "にほん".into(),
            ime_open: true,
            face: ImeFace::Japanese,
            ..Default::default()
        };
        snap.ensure_visible_composition_candidates();
        let mut ui = focus_home_identifier_vr_kb();
        ui.keyboard
            .set_ime_chrome(snap.ime_open, snap.face.on_label());
        ui.candidates
            .set_candidates(&snap.candidates, snap.selected);
        ui.sync_candidates_view();
        assert!(ui.keyboard.ime_on);
        assert_eq!(ui.keyboard.ime_on_label, "あ");
        assert!(ui.candidates.visible);
        assert!(ui.candidates_overlay().is_some());
        let faces = crate::ime_candidates::candidate_face_rects(&ui.candidates);
        assert_eq!(
            ui.on_candidates_click(faces[0].0[0] + 1.0, faces[0].0[1] + 1.0),
            Some(0)
        );
    }

    #[test]
    fn ime_preedit_paints_into_focused_field() {
        let mut ui = focus_home_identifier();
        ui.on_ime_preedit("あ", Some((0, 1)));
        assert_eq!(ui.ime_preedit(), "あ");
        assert!(
            ui.state.ime_preedit_paint == "あ"
                || ui
                    .page_overlay()
                    .map(|p| p.meta.iter().any(|m| {
                        m.label
                            .as_ref()
                            .map(|l| l.text.as_str().contains('あ'))
                            .unwrap_or(false)
                    }))
                    .unwrap_or(false),
            "preedit should be visible on focused field paint"
        );
    }

    #[test]
    fn on_ime_disabled_clears_preedit_paint() {
        let mut ui = focus_home_identifier();
        ui.on_ime_preedit("あ", Some((0, 1)));
        assert!(!ui.ime_preedit().is_empty());
        assert_eq!(ui.state.ime_preedit_paint, "あ");
        ui.on_ime_disabled();
        assert!(ui.ime_preedit().is_empty());
        assert!(
            ui.state.ime_preedit_paint.is_empty(),
            "Disabled must clear field paint suffix"
        );
    }

    #[test]
    fn candidate_click_forwards_os_index_to_bridge() {
        use crate::surface::ImeBridge;

        // Contract: XR click index is forwarded as-is for Desktop select+CPS_COMPLETE.
        let mut ui = focus_home_identifier_vr_kb();
        ui.candidates
            .set_candidates(&["亜".into(), "阿".into(), String::new()], Some(0));
        ui.sync_candidates_view();
        let faces = crate::ime_candidates::candidate_face_rects(&ui.candidates);
        let idx = ui
            .on_candidates_click(faces[1].0[0] + 1.0, faces[1].0[1] + 1.0)
            .expect("candidate 1");
        assert_eq!(idx, 1);
        let bridge = ImeBridge::default();
        bridge.request_candidate_select(idx);
        assert_eq!(bridge.take_candidate_select(), Some(1));
    }

    #[test]
    fn candidates_click_returns_index_and_hit_paint() {
        use crate::ime_candidates::candidate_face_rects;

        let mut ui = focus_home_identifier_vr_kb();
        ui.candidates
            .set_candidates(&["亜".into(), "阿".into()], Some(0));
        ui.sync_candidates_view();
        assert!(ui.candidates_overlay().is_some());
        let faces = candidate_face_rects(&ui.candidates);
        let paint: Vec<[f32; 4]> = ui
            .candidates_overlay()
            .unwrap()
            .paint
            .prims
            .iter()
            .map(|p| p.rect)
            .collect();
        for (rect, _) in &faces {
            assert!(paint.iter().any(|p| p == rect));
        }
        assert_eq!(
            ui.on_candidates_click(faces[1].0[0] + 1.0, faces[1].0[1] + 1.0),
            Some(1)
        );
    }
}
