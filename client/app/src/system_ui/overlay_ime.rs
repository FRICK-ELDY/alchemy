//! Overlay accessors, official virtual keyboard events and XR IME bridge sync.
//!
//! Guarantees: secret fields (P0-1) bypass IME and SendInput; candidate strip hit == paint.
//! Non-guarantees: no OS IME ownership; Desktop TSF is handled by the surface.

use super::*;

impl SystemUi {
    /// Map keyboard producer events into Active Focus or OS IME inject queue (x0101 / x0102 / P0-1).
    ///
    /// Routing is [`keyboard_sink::plan_keyboard_event`]; this method only applies the plan.
    pub(super) fn apply_keyboard_event(&mut self, ev: KeyboardEvent) -> UiAction {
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
                self.state.connection.home_focus = None;
                self.state.connection.custom_host_focus = false;
                self.state.connection.custom_endpoint_focus = None;
                self.state.connection.field_select_all = false;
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
        focus::focus_is_secret(self.state.connection.home_focus)
    }

    /// Drop local composition paint (preedit / candidates / suffix).
    pub(super) fn clear_ime_paint(&mut self) {
        self.ime_preedit.clear();
        self.state.connection.ime_preedit_paint.clear();
        self.candidates.clear();
        self.candidates_view.clear();
    }

    /// Enter secret focus: queue OS cancel + clear local IME paint (P0-1).
    ///
    /// Shared by Password click, Tab cycle, and peer focus pull. Desktop poll merges
    /// [`Self::pending_ime_injects`] so Solo (no XR) still Imm-cancels. XR must
    /// [`Self::flush_ime_injects_to_bridge`] promptly (not only on KB hit).
    pub(super) fn enter_secret_focus(&mut self) {
        self.pending_ime_injects
            .push(ImeKeyInject::CancelComposition);
        self.clear_ime_paint();
    }

    /// If `home_focus` just became secret, run [`Self::enter_secret_focus`].
    pub(crate) fn maybe_enter_secret_focus(&mut self, prev_focus: Option<HomeField>) {
        if focus::secret_focus_entered(prev_focus, self.state.connection.home_focus) {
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
    pub(super) fn apply_ime_snapshot(&mut self, snap: ImeSnapshot) -> bool {
        use ime::ImeSnapshotApply;
        let plan = ime::plan_ime_snapshot_apply(
            &snap,
            self.ime_snap_gen,
            self.focus_is_secret(),
            &self.ime_preedit,
            self.state.connection.ime_preedit_paint.is_empty(),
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

    /// Dynamic top-bar HUD overlay (clock, FPS, voice input meter — #574).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn hud_overlay(&self) -> Option<&AdaptedLayout> {
        (!self.hud_view.paint.prims.is_empty()).then_some(&self.hud_view)
    }

    /// Chrome popup layer (mic-mode menu, …) packed after page.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn popup_overlay(&self) -> Option<&AdaptedLayout> {
        (!self.popup_view.paint.prims.is_empty()).then_some(&self.popup_view)
    }

    /// Settings body only (not other page overlays). Prefer [`Self::page_overlay`] for pack/hit.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn settings_overlay(&self) -> Option<&AdaptedLayout> {
        matches!(self.page_view_kind, Some(PageOverlayKind::Settings))
            .then(|| self.page_overlay())
            .flatten()
    }
}
