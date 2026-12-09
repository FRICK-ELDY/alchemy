//! Epoch / hierarchy / mirror / voice / report pulls from `SharedState` into `DashState`.
//!
//! Guarantees: each pull is idempotent against its own revision counter and only reports
//! layout-dirty when painted state changed. Non-guarantees: no paint, no network; callers
//! rebuild on `true`.

use super::*;

impl SystemUi {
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
        // Enumerate devices once when Settings opens (and after select — see apply_voice_op).
        // Re-arming every frame would list_devices ~every maintenance tick and stall the voice thread.
        let settings_voice = self.state.open && self.state.tab == DashTab::Settings;
        if settings_voice {
            if !self.voice_devices_refresh_armed {
                shared.voice.control.request_device_refresh();
                self.voice_devices_refresh_armed = true;
            }
        } else {
            self.voice_devices_refresh_armed = false;
        }
        let now = std::time::Instant::now();
        if self
            .voice_pulled_at
            .is_some_and(|t| now.saturating_duration_since(t) < VOICE_PULL_EVERY)
        {
            return false;
        }
        self.pull_voice_now(shared, now)
    }

    pub(super) fn pull_voice_now(&mut self, shared: &SharedState, now: std::time::Instant) -> bool {
        self.voice_pulled_at = Some(now);
        let include_devices = self.state.open && self.state.tab == DashTab::Settings;
        // Presence is read under its lock and the policy locks are taken inside it (lock order
        // Presence → voice policy → friend cache, same as avatar rendering).
        let view = match shared.presence_peer_entities.lock() {
            Ok(peers) => voice_ui::VoiceView::capture_with_devices(
                &shared.voice.control,
                peers.keys().map(String::as_str),
                now,
                include_devices,
            ),
            Err(_) => voice_ui::VoiceView::capture_with_devices(
                &shared.voice.control,
                std::iter::empty(),
                now,
                include_devices,
            ),
        };
        // Report dialog + Settings entry (x0154). Taken outside the Presence lock (it only needs
        // the flow's own lock and the ring).
        let report = shared
            .voice
            .reports
            .snapshot_with(|| shared.get_world_url(), now);
        let report_same = report == self.state.report;
        let policy_same = view.same_except_meter(&self.state.voice);
        let meter_same = view.input_level_pct == self.state.voice.input_level_pct
            && view.input_pitch_pct == self.state.voice.input_pitch_pct
            && view.gate_mark_pct == self.state.voice.gate_mark_pct;
        if policy_same && report_same {
            // Waveform ring tracks pitch; skip rebuild only when nothing moved.
            let wave_changed = self.state.push_meter_wave(view.input_pitch_pct);
            if meter_same && !wave_changed {
                return false;
            }
            // Meter-only: refresh chrome paint without rebuilding the page body (~10 Hz).
            self.state.voice.input_level_pct = view.input_level_pct;
            self.state.voice.input_pitch_pct = view.input_pitch_pct;
            self.state.voice.gate_mark_pct = view.gate_mark_pct;
            if self.state.open {
                self.rebuild_chrome_only();
            }
            return false;
        }
        // A selection that left the room must not keep Mute / Block armed on a stranger row.
        if let Some(sel) = self.state.voice_selected.as_deref() {
            if !view.peers.iter().any(|p| p.sub == sel) {
                self.state.voice_selected = None;
            }
        }
        self.state.push_meter_wave(view.input_pitch_pct);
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
        let device_op = matches!(op, VoiceUiOp::SelectInput(_) | VoiceUiOp::SelectOutput(_));
        let block_op = matches!(op, VoiceUiOp::ToggleBlockSelected);
        let selected = self.state.voice_selected.clone();
        voice_ui::apply_op(&shared.voice.control, op, selected.as_deref());
        if block_op {
            // Per-account local persistence (x0152 Phase 3); mute stays RAM-only.
            if let Some(peer) = selected.as_deref() {
                let blocked = shared.voice.control.peer_explicit(peer).blocked;
                if let Some(account) = shared
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.access_token.clone())
                    .and_then(|t| crate::jwt_sub::sub_unverified(&t).ok())
                {
                    crate::voice_block_prefs::set_blocked(&account, peer, blocked);
                }
            }
        }
        if device_op {
            // Select already queues VoiceIo work; re-list so Settings rows match the new device.
            shared.voice.control.request_device_refresh();
        }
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
}
