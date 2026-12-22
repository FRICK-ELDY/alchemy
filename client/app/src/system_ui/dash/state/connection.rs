//! Dash interaction colors, locomotion/hotswitch toggles, and connection profile/endpoint editing.

use super::super::super::layout::{Color, WidgetId};
use super::model::{CleartextRemotePending, ConnectionDraft, DashState};
use super::navigation::{DashTab, OnboardingShell, SettingsCategory};
use crate::prefs::operator::{expand_custom, Endpoints, OperatorKind};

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

    /// True when Step1 shows the primary Welcome screen instead of the secondary connection picker (s-976).
    ///
    /// Returning users with saved connection history (`!connection_profiles.is_empty()`) skip
    /// Welcome and go directly to the connection picker.
    #[inline]
    pub fn step1_shows_welcome(&self) -> bool {
        self.connection.shell == OnboardingShell::Step1Operator
            && !self.connection.step1_picker_open
            && self.connection.connection_profiles.is_empty()
    }

    /// True when the Step1 connection picker can return to the Welcome screen via Back (s-976).
    #[inline]
    pub fn step1_can_return_to_welcome(&self) -> bool {
        self.connection.shell == OnboardingShell::Step1Operator
            && self.connection.step1_picker_open
            && self.connection.connection_profiles.is_empty()
    }

    /// True when the Step1 secondary connection picker is visible (s-977).
    #[inline]
    pub fn step1_picker_active(&self) -> bool {
        self.connection.shell == OnboardingShell::Step1Operator && !self.step1_shows_welcome()
    }

    /// True when easy/Advanced connection fields accept text (Step1 picker or Settings Connection · x0129 / s-976 / s-977).
    pub fn connection_endpoint_edit_active(&self) -> bool {
        (self.step1_picker_active() && self.connection.custom_direct_open)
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
    /// page shows the localized warning from [`super::super::gateway_i18n::cleartext_remote_warning`]
    /// (see [`Self::cleartext_remote_warning`]).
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
        let locale = self.locale;
        self.connection
            .cleartext_remote_pending
            .as_ref()
            .filter(|p| p.shell == self.connection.shell && p.tab == self.tab)
            .map(|_| super::super::gateway_i18n::cleartext_remote_warning(locale))
    }

    /// Like [`Self::cleartext_remote_warning`], but only when the pending confirmation is
    /// for exactly `ep` (marks the one Recent row that was blocked).
    pub fn cleartext_remote_warning_for(&self, ep: &Endpoints) -> Option<&'static str> {
        let locale = self.locale;
        self.connection
            .cleartext_remote_pending
            .as_ref()
            .filter(|p| p.shell == self.connection.shell && p.tab == self.tab && p.endpoints == *ep)
            .map(|_| super::super::gateway_i18n::cleartext_remote_warning(locale))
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
            direct_open: self.connection.custom_direct_open,
            advanced_open: self.connection.custom_advanced_open,
            endpoints: self.custom_endpoints(),
        }
    }

    /// Restore a [`ConnectionDraft`] **without** touching a pending cleartext confirmation.
    pub fn restore_connection_draft(&mut self, draft: ConnectionDraft) {
        self.connection.operator = draft.operator;
        self.connection.custom_host = draft.custom_host;
        self.connection.custom_endpoints_manual = draft.manual;
        self.connection.custom_direct_open = draft.direct_open;
        self.connection.custom_advanced_open = draft.advanced_open;
        self.set_custom_endpoints(&draft.endpoints);
    }
}
