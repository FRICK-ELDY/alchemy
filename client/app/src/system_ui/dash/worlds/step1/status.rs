//! Separated connection-status and s-966 operator-verification card for Step1 (s-993).
//!
//! Guarantees:
//! - Displays transport/probe phase separately from s-966 operator verification results.
//! - Surfaces an explicit Retry control (`WidgetId::ConnectionStatusRetry`) whenever the
//!   selected target failed, is unreachable, unconfirmed, or mismatched.
//! - Only matches the actively selected `(auth_url, world_url, assets_url)` target; non-selected recent rows
//!   never receive chips or background probes.
//! - Never maps `Unknown` to Offline and never renders online/friend counts or `/health` claims.

use super::super::super::*;
use super::layout::{status_card_height, truncate_display_text};
use super::view::step1_widget_key;
use crate::system_ui::dash::connection_status_i18n;

/// Return the status chip `(label, kind)` only when `status` is active and bound to
/// `(auth_url, world_url, assets_url)`. Non-selected targets and `Unknown` return `None`.
pub(super) fn chip_for_endpoints(
    state: &DashState,
    auth_url: &str,
    world_url: &str,
    assets_url: &str,
) -> Option<(&'static str, alchemy_ui_core::StatusChipKind)> {
    let status = &state.connection.connection_status;
    if !status.has_visible_status() || !status.matches_endpoints(auth_url, world_url, assets_url) {
        return None;
    }
    Some((
        connection_status_i18n::chip_label(state.locale, status),
        status.status_chip_kind(),
    ))
}

/// True when the FRICK public preset row currently renders a status chip.
pub(super) fn preset_has_status_chip(state: &DashState) -> bool {
    if state.connection.operator != OperatorKind::Official {
        return false;
    }
    let ep = crate::prefs::operator::Endpoints::official();
    chip_for_endpoints(state, &ep.auth_url, &ep.world_url, &ep.assets_url).is_some()
}

/// True when a specific recent profile row currently renders a status chip.
pub(super) fn recent_row_has_status_chip(
    state: &DashState,
    profile: &crate::prefs::operator::ConnectionProfile,
    selected: bool,
) -> bool {
    selected
        && chip_for_endpoints(
            state,
            &profile.auth_url,
            &profile.world_url,
            &profile.assets_url,
        )
        .is_some()
}

/// True when the Step1 connection-status banner should be rendered for the currently selected target.
pub(super) fn banner_is_visible(state: &DashState) -> bool {
    let status = &state.connection.connection_status;
    if !status.has_visible_status() {
        return false;
    }
    let ep = state.current_connection_endpoints();
    status.matches_endpoints(&ep.auth_url, &ep.world_url, &ep.assets_url)
}

/// Paint the Step1 connection-status banner when an active check or result exists (s-993).
pub(super) fn paint_connection_status_banner(
    ui: &mut alchemy_ui_core::UiBuilder<'_>,
    map: &mut crate::system_ui::ui_bridge::NodeWidgetMap,
    state: &DashState,
    list_w: f32,
) {
    use alchemy_ui_core::{ButtonVariant, NodeKey, TextColor, TextSize};

    if !banner_is_visible(state) {
        return;
    }
    let status = &state.connection.connection_status;

    let locale = state.locale;
    let can_retry = status.can_retry();
    let max_chars = ((list_w - 32.0) / 7.0).max(24.0) as usize;
    let target_name = truncate_display_text(&state.current_connection_display_name(), max_chars);
    let phase_raw = connection_status_i18n::phase_line(locale, status.phase, status.retry_count);
    let phase_text = truncate_display_text(&phase_raw, max_chars);
    let verify_raw = connection_status_i18n::verification_line(locale, &status.verification);
    let verify_text = truncate_display_text(&verify_raw, max_chars);
    let chip_text = connection_status_i18n::chip_label(locale, status);
    let chip_kind = status.status_chip_kind();

    let verify_color = match status.verification {
        OperatorVerificationStatus::Mismatch { .. }
        | OperatorVerificationStatus::Failure { .. } => TextColor::Danger,
        OperatorVerificationStatus::Verified { .. } => TextColor::Accent,
        OperatorVerificationStatus::Unknown | OperatorVerificationStatus::Unconfirmed { .. } => {
            TextColor::Muted
        }
    };
    let phase_color = match status.phase {
        ConnectionPhase::Unreachable => TextColor::Danger,
        ConnectionPhase::Checking | ConnectionPhase::Retrying | ConnectionPhase::Unknown => {
            TextColor::Muted
        }
        ConnectionPhase::Checked => TextColor::Content,
    };

    ui.column(NodeKey::new(120))
        .px(0)
        .py(0)
        .w_full()
        .h(status_card_height(can_retry))
        .show(|ui| {
            ui.card_ex(NodeKey::new(121), false, |ui| {
                ui.row(NodeKey::new(122))
                    .gap(2)
                    .px(0)
                    .py(0)
                    .items_center()
                    .w_full()
                    .justify_between()
                    .show(|ui| {
                        ui.text(NodeKey::new(123), &target_name)
                            .size(TextSize::Sm)
                            .color(TextColor::Content)
                            .show();
                        ui.status_chip(NodeKey::new(124), chip_text, chip_kind);
                    });
                ui.text(NodeKey::new(125), &phase_text)
                    .size(TextSize::Xs)
                    .color(phase_color)
                    .show();
                ui.text(NodeKey::new(126), &verify_text)
                    .size(TextSize::Xs)
                    .color(verify_color)
                    .show();
                if can_retry {
                    let retry_k = step1_widget_key(WidgetId::ConnectionStatusRetry);
                    map.bind(retry_k, WidgetId::ConnectionStatusRetry);
                    ui.button_ex(
                        retry_k,
                        connection_status_i18n::retry_button(locale),
                        ButtonVariant::Neutral,
                    );
                }
            });
        });
}
