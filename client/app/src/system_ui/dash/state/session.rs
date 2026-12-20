//! Session enter overlay progression, age-tier content-rating gates, and Room/Inventory/Save guards.

use super::model::DashState;
use super::shared_logic::{dash_in_session_for_store, fold_chrome_ascii_punct};
use crate::prefs::content_rating::AgeTier;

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
}
