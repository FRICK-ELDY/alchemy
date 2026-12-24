//! Desktop IME allow / XR inject poll / snapshot publish (x0102 / P0-1 / x011a).
//!
//! Guarantees: secret focus turns IME off and Imm-cancels; SendInput injects stay behind
//! the companion foreground gate (`ime_bridge_win::inject_key`); discard notifies without
//! clobbering auth/join progress status.
//! Non-guarantees: async `focus_window` latency (leading keys may fail-closed); macOS/Linux
//! parity beyond CancelComposition drain.

use winit::dpi::{PhysicalPosition, PhysicalSize};

use crate::surface::hotswitch::DesktopRole;

use super::App;

#[cfg(windows)]
use super::ime_bridge_win;

impl App {
    /// Sync winit IME allow and cursor area with focus and active viewport snapshot (x00fa / P0-1 / s-975).
    pub(super) fn sync_ime_allowed(&mut self) {
        let world_tf_wants_ime = !self.ui.state.open
            && self.world_ui_volatile.text_field().is_focused()
            && !self.world_ui_volatile.text_field().is_password();
        let want = !self.viewport.is_suspended()
            && (self.ui.wants_ime()
                || (!self.ui.state.open && self.lens.is_editing_text())
                || world_tf_wants_ime);
        if want != self.ime_allowed_latched {
            if let Some(window) = self.window.as_ref() {
                window.set_ime_allowed(want);
                // Companion: keep OS focus so XR-injected keys reach IME (x0102 · best-effort).
                if want && self.role == DesktopRole::Companion {
                    window.focus_window();
                }
            }
            // Update latch even if window is not ready yet so a later window matches `want`.
            self.ime_allowed_latched = want;
            if !want {
                self.ime_cursor_area_latched = None;
                self.ime_suppress_key_text = None;
                self.ime_suppress_enter_at = None;
                self.shared.ime_bridge.clear_snapshot();
                // Secret focus / blur: Imm-cancel immediately so Solo Desktop does not wait
                // for XR drain; late Commit is still dropped by SystemUi secret gate.
                #[cfg(windows)]
                if let Some(hwnd) = self
                    .window
                    .as_ref()
                    .and_then(|w| ime_bridge_win::hwnd_from_window(w))
                {
                    ime_bridge_win::cancel_composition(hwnd);
                }
                self.ui.on_ime_disabled();
            }
        }
        if want {
            self.sync_ime_cursor_area();
        }
    }

    /// Push focused text field physical rect to OS IME using the active viewport snapshot (s-975).
    pub(super) fn sync_ime_cursor_area(&mut self) {
        if !self.ime_allowed_latched
            || self.viewport.is_suspended()
            || self.viewport.has_pending_update()
        {
            if !self.ime_allowed_latched || self.viewport.is_suspended() {
                self.ime_cursor_area_latched = None;
            }
            return;
        }
        let Some(logical_rect) = self.ui.focused_ime_rect() else {
            self.ime_cursor_area_latched = None;
            return;
        };
        let Some(area) = self
            .viewport
            .active()
            .ime_cursor_area_physical(logical_rect)
        else {
            self.ime_cursor_area_latched = None;
            return;
        };
        if self.ime_cursor_area_latched == Some(area) {
            return;
        }
        if let Some(window) = self.window.as_ref() {
            window.set_ime_cursor_area(
                PhysicalPosition::new(area.0[0], area.0[1]),
                PhysicalSize::new(area.1[0], area.1[1]),
            );
            self.ime_cursor_area_latched = Some(area);
        }
    }

    /// Drain XR KB injects + candidate select; publish IMM/TSF snapshot (x0102 / P0-1).
    pub(super) fn poll_ime_bridge(&mut self) {
        #[cfg(windows)]
        {
            use crate::surface::ImeKeyInject;
            // Shared queue (XR) + local SystemUi queue (Desktop Tab/click → secret).
            let mut injects = self.shared.ime_bridge.drain_injects();
            injects.extend(self.ui.drain_ime_injects());
            let hwnd = self
                .window
                .as_ref()
                .and_then(|w| ime_bridge_win::hwnd_from_window(w));
            let needs_focus_for_inject = injects.iter().any(|k| {
                !matches!(
                    k,
                    ImeKeyInject::CancelComposition
                        | ImeKeyInject::ImeToggle
                        | ImeKeyInject::ImeCycleProfile
                )
            });
            let needs_focus_for_profile = injects
                .iter()
                .any(|k| matches!(k, ImeKeyInject::ImeToggle | ImeKeyInject::ImeCycleProfile));
            let select_idx = self.shared.ime_bridge.take_candidate_select();
            // Typing injects need HWND focus so winit gets Ime::*. Toggle / Lang cycle
            // also need focus so IMM / HKL stick to the composition window.
            // CancelComposition / select_candidate use ImmNotifyIME(hwnd) — HWND-bound,
            // intentionally **outside** the SendInput foreground gate (P0-1).
            // focus_window is async: leading keys after steal may fail-closed discard
            // until FG actually matches (accepted; credentials must not leak).
            if (needs_focus_for_inject || needs_focus_for_profile || select_idx.is_some())
                && self.window.is_some()
            {
                if let Some(window) = self.window.as_ref() {
                    window.focus_window();
                }
            }
            if needs_focus_for_inject {
                if let Some(hwnd) = hwnd {
                    // Reinforce native mode only when already open. Never force-open here —
                    // ImeToggle OFF must stick so XR Latin arrives via KeyEvent.
                    ime_bridge_win::reinforce_native_if_open(hwnd);
                }
            }
            let mut did_mutate = false;
            let mut discarded_no_hwnd = false;
            let mut discarded_not_foreground = false;
            if !injects.is_empty() {
                for key in &injects {
                    match key {
                        ImeKeyInject::CancelComposition => {
                            if let Some(hwnd) = hwnd {
                                ime_bridge_win::cancel_composition(hwnd);
                            }
                            self.ui.on_ime_disabled();
                            self.shared.ime_bridge.clear_snapshot();
                            did_mutate = true;
                        }
                        ImeKeyInject::ImeToggle => {
                            if let Some(hwnd) = hwnd {
                                let now_open = ime_bridge_win::toggle_ime_open(hwnd);
                                if !now_open {
                                    // Closing cancels OS composition; drop UI preedit /
                                    // candidates before publish so Latin KeyEvent is not
                                    // blocked by stale `ime_preedit`, and the strip cannot
                                    // resurrect via ensure_visible_composition_candidates.
                                    self.ui.on_ime_disabled();
                                }
                            }
                            did_mutate = true;
                        }
                        ImeKeyInject::ImeCycleProfile => {
                            if let Some(hwnd) = hwnd {
                                // cycle_input_profile cancels composition first.
                                ime_bridge_win::cycle_input_profile(hwnd);
                                self.ui.on_ime_disabled();
                            }
                            did_mutate = true;
                        }
                        other => {
                            if let Some(hwnd) = hwnd {
                                if ime_bridge_win::inject_key(hwnd, other) {
                                    did_mutate = true;
                                } else {
                                    discarded_not_foreground = true;
                                }
                            } else {
                                discarded_no_hwnd = true;
                            }
                        }
                    }
                }
            }
            if discarded_no_hwnd || discarded_not_foreground {
                self.notify_ime_inject_discarded(discarded_no_hwnd);
            }
            if let Some(idx) = select_idx {
                if let Some(hwnd) = hwnd {
                    // HWND-targeted ImmNotifyIME — not SendInput; FG gate does not apply.
                    // Resulting Ime::Commit is still dropped if focus is secret (P0-1).
                    ime_bridge_win::select_candidate(hwnd, idx);
                    did_mutate = true;
                }
            }
            // Refresh after injects; while IME open or composing, also poll so TSF/IMM
            // candidates appear without a Preedit string change. Idle + IME-off skips COM.
            let refresh_while_composing = self.role == DesktopRole::Companion
                && self.ui.wants_ime()
                && (self.shared.ime_bridge.ime_open() || !self.ui.ime_preedit().is_empty());
            if did_mutate || refresh_while_composing {
                self.publish_ime_snapshot_from_ui();
            }
        }
        #[cfg(not(windows))]
        {
            use crate::surface::ImeKeyInject;
            let mut injects = self.shared.ime_bridge.drain_injects();
            injects.extend(self.ui.drain_ime_injects());
            for key in injects {
                if matches!(key, ImeKeyInject::CancelComposition) {
                    self.ui.on_ime_disabled();
                    self.shared.ime_bridge.clear_snapshot();
                }
            }
            let _ = self.shared.ime_bridge.take_candidate_select();
        }
    }

    /// Surface SendInput discard without clobbering auth/join progress `home_status`.
    #[cfg(windows)]
    fn notify_ime_inject_discarded(&mut self, no_hwnd: bool) {
        let status = &self.ui.state.connection.home_status;
        // Progress strings in session_flow use `…` / `...` — leave them alone.
        if status.contains('…') || status.contains("...") {
            return;
        }
        let msg = if no_hwnd {
            "Desktop window unavailable for typing"
        } else {
            // Fail-closed after async focus_window: leading keys may drop until FG matches.
            "Bring the Desktop window to the foreground to type"
        };
        if self.ui.state.connection.home_status == msg {
            return;
        }
        self.ui.state.connection.home_status = msg.into();
        self.ui.mark_dash_form_dirty();
        self.ui.rebuild();
        self.ui.push_dash_logic(&self.shared);
    }

    pub(super) fn publish_ime_snapshot_from_ui(&mut self) {
        #[cfg(windows)]
        {
            if let Some(window) = self.window.as_ref() {
                if let Some(hwnd) = ime_bridge_win::hwnd_from_window(window) {
                    let snap = ime_bridge_win::read_ime_snapshot(hwnd, self.ui.ime_preedit());
                    self.shared.ime_bridge.publish_snapshot(snap);
                    return;
                }
            }
        }
        self.ui.publish_ime_preedit_to_bridge(&self.shared);
    }

    /// Blur any focused world-space UIX `TextField`, publishing a signed commit if changed (s-1119).
    pub(super) fn blur_world_ui_text_field_and_commit(&mut self) {
        if !self.world_ui_volatile.text_field().is_focused() {
            return;
        }
        let scene = self.shared.scene_store.load();
        if let Some(commit) = self.world_ui_volatile.blur_text_field(&scene) {
            if let Some(zenoh) = self.zenoh.as_ref() {
                if let Err(err) =
                    crate::world_ui::publish_world_ui_commit(&self.shared, zenoh, &commit)
                {
                    log::warn!("world_ui text_field commit edit failed: {err:#}");
                }
            }
        }
        self.sync_ime_allowed();
    }

    /// Handle a winit `WindowEvent::Ime` event for Dash, Spatial Lens, and World UI `TextField`.
    pub(super) fn handle_ime_event(&mut self, ime: winit::event::Ime) {
        use winit::event::Ime;
        if self.viewport.is_suspended() {
            return;
        }
        match ime {
            Ime::Enabled => {
                self.sync_ime_allowed();
            }
            Ime::Preedit(text, cursor) => {
                if self.owns_input()
                    && !self.ui.state.open
                    && !self.lens.is_editing_text()
                    && self.world_ui_volatile.text_field().is_focused()
                {
                    self.world_ui_volatile
                        .text_field_mut()
                        .set_ime_preedit(&text);
                    return;
                }
                if !text.is_empty() && self.ui.accepts_text_input() {
                    crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                        &mut self.ui,
                        &self.shared,
                    );
                }
                self.ui.on_ime_preedit(&text, cursor);
                self.publish_ime_snapshot_from_ui();
                self.ui.push_dash_logic(&self.shared);
            }
            Ime::Commit(text) => {
                self.note_ime_commit_echo(&text);
                if self.owns_input() && !self.ui.state.open && self.lens.is_editing_text() {
                    self.lens.on_text_input(&text);
                } else if self.owns_input()
                    && !self.ui.state.open
                    && self.world_ui_volatile.text_field().is_focused()
                {
                    self.world_ui_volatile.text_field_mut().commit_ime(&text);
                } else {
                    if !text.is_empty() && self.ui.accepts_text_input() {
                        crate::surface::desktop::session_flow::cancel_boot_restore_for_manual_action(
                            &mut self.ui,
                            &self.shared,
                        );
                    }
                    self.ui.on_ime_commit(&text);
                    self.shared.ime_bridge.clear_snapshot();
                    self.ui.push_dash_logic(&self.shared);
                }
            }
            Ime::Disabled => {
                self.ui.on_ime_disabled();
                if self.world_ui_volatile.text_field().is_focused() {
                    self.world_ui_volatile.text_field_mut().set_ime_preedit("");
                }
                self.ime_suppress_key_text = None;
                self.ime_suppress_enter_at = None;
                self.shared.ime_bridge.clear_snapshot();
                self.ui.push_dash_logic(&self.shared);
            }
        }
    }

    /// Handle a Desktop key event when a world-space UIX `TextField` holds focus (s-1119).
    /// Returns `true` when the key event was consumed.
    pub(super) fn try_handle_world_ui_text_field_key(
        &mut self,
        code: winit::keyboard::KeyCode,
        event: &winit::event::KeyEvent,
        is_synthetic: bool,
        shortcut_chord: bool,
    ) -> bool {
        use winit::event::ElementState;
        use winit::keyboard::KeyCode;
        let pressed = event.state == ElementState::Pressed;
        let text = event.text.as_deref();
        if !self.owns_input()
            || is_synthetic
            || self.ui.state.open
            || self.lens.is_editing_text()
            || !self.world_ui_volatile.text_field().is_focused()
        {
            return false;
        }
        if !pressed {
            return false;
        }
        if !self.world_ui_volatile.text_field().ime_preedit().is_empty() {
            return true;
        }
        match code {
            KeyCode::Backspace => {
                self.world_ui_volatile.text_field_mut().backspace();
            }
            KeyCode::Delete => {
                self.world_ui_volatile.text_field_mut().delete();
            }
            KeyCode::ArrowLeft => {
                let shift = self.modifiers.shift_key();
                self.world_ui_volatile
                    .text_field_mut()
                    .move_caret_left(shift);
            }
            KeyCode::ArrowRight => {
                let shift = self.modifiers.shift_key();
                self.world_ui_volatile
                    .text_field_mut()
                    .move_caret_right(shift);
            }
            KeyCode::KeyA if shortcut_chord => {
                self.world_ui_volatile.text_field_mut().select_all();
            }
            KeyCode::Enter | KeyCode::NumpadEnter => {
                if !self.take_ime_commit_enter_suppress() {
                    self.blur_world_ui_text_field_and_commit();
                }
            }
            KeyCode::Escape => {
                self.world_ui_volatile.text_field_mut().blur();
                self.sync_ime_allowed();
            }
            _ => {
                if let Some(raw) = text {
                    if !shortcut_chord
                        && raw != "\u{8}"
                        && raw != "\t"
                        && raw != "\r"
                        && raw != "\n"
                        && !self.take_ime_commit_echo(raw)
                    {
                        self.world_ui_volatile.text_field_mut().insert_text(raw);
                    }
                }
            }
        }
        true
    }
}
