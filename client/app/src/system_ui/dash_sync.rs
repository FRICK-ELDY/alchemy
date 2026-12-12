//! `SharedDashStore` pull / push (field-split form vs chrome with chrome CAS).
//!
//! Guarantees: a stale local chrome never clobbers a newer peer chrome (CAS); form-only edits do
//! not rewrite chrome. Non-guarantees: no paint; callers rebuild after a pull reports `true`.

use super::*;

impl SystemUi {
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
            let prev_focus = self.state.connection.home_focus;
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
        let prev_focus = self.state.connection.home_focus;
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
                let saved_shell = self.state.connection.shell;
                let saved_tab = self.state.tab;
                let saved_open = self.state.open;
                rebuild_after = store.logic.apply_chrome_to(&mut self.state);
                self.dash_chrome_rev = store.chrome_revision;
                self.dash_chrome_dirty = false;
                if self.state.room.home_session_actions_enabled
                    && local_in_session != peer_in_session
                {
                    // Leave (local false / peer true) or Join (local true / peer false):
                    // keep Desktop shell landing and retry push so store.in_session matches.
                    self.state.connection.shell = saved_shell;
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
}
