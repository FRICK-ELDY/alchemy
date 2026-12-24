//! Home profile affiliation display helpers (s-964).
//!
//! Guarantees:
//! - Renders confirmed operator display name + trust badge (`ラボ` / `自己申告`) and handle
//!   (`@username@handle_domain`, domain-first truncation in the narrow left rail).
//! - Renders full, untruncated affiliation and handle in the Home main pane so narrow viewports
//!   (where the left rail collapses) still expose the complete address.
//! - Renders `"所属未確認"` separately from the endpoint when `/me` fails or is unconfigured.
//! - Never displays `email` or raw `/me` response text.
//!
//! Non-guarantees:
//! - Multi-line text wrapping beyond single-row clipped labels.

use super::super::*;
use crate::api::auth::AffiliationState;

/// Estimate character budget for the left profile rail at scale `0.95`.
fn left_rail_handle_budget(width: f32) -> usize {
    ((width / 8.5).floor() as usize).clamp(12, 28)
}

/// Push affiliation summary into the Home / MainHub left profile rail.
pub(super) fn push_left_pane_affiliation(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    x: f32,
    mut y: f32,
    iw: f32,
) -> f32 {
    let locale = state.locale;
    match &state.connection.home_affiliation {
        AffiliationState::Pending => y,
        AffiliationState::Confirmed(member) => {
            let org_line = format!(
                "{} ({})",
                member.operator.display_name,
                gateway_i18n::affiliation_badge_label(locale, member.badge)
            );
            view.push_label(Rect::new(x, y, iw, 16.0), org_line, TEXT, 0.95);
            y += 18.0;
            let handle = member.truncated_handle(left_rail_handle_budget(iw));
            view.push_label(Rect::new(x, y, iw, 16.0), handle, MUTED, 0.95);
            y + 20.0
        }
        AffiliationState::Unconfirmed { endpoint } => {
            view.push_label(
                Rect::new(x, y, iw, 16.0),
                gateway_i18n::affiliation_unconfirmed_label(locale),
                TEXT,
                0.95,
            );
            y += 18.0;
            view.push_label(Rect::new(x, y, iw, 16.0), endpoint.as_str(), MUTED, 0.9);
            y + 20.0
        }
        AffiliationState::OperatorMismatch {
            endpoint,
            expected_operator_id,
            observed_operator_id,
            ..
        } => {
            view.push_label(
                Rect::new(x, y, iw, 16.0),
                gateway_i18n::operator_mismatch_label(locale),
                BTN_DANGER,
                0.9,
            );
            y += 18.0;
            view.push_label(
                Rect::new(x, y, iw, 14.0),
                gateway_i18n::affiliation_endpoint_line(locale, endpoint),
                MUTED,
                0.85,
            );
            y += 16.0;
            view.push_label(
                Rect::new(x, y, iw, 14.0),
                gateway_i18n::affiliation_expected_line(locale, expected_operator_id),
                MUTED,
                0.8,
            );
            y += 15.0;
            view.push_label(
                Rect::new(x, y, iw, 14.0),
                gateway_i18n::affiliation_observed_line(locale, observed_operator_id),
                MUTED,
                0.8,
            );
            y += 18.0;
            let reset = Rect::new(x, y, iw, 28.0);
            view.push_rect(
                reset,
                state.interact(WidgetId::OperatorMismatchReset, BTN_DANGER),
            );
            view.push_label(
                Rect::new(
                    reset.x + 8.0,
                    reset.y + 6.0,
                    (reset.w - 16.0).max(0.0),
                    16.0,
                ),
                gateway_i18n::operator_mismatch_reset(locale),
                TEXT,
                0.95,
            );
            view.register_hit(WidgetId::OperatorMismatchReset, reset);
            y + 34.0
        }
    }
}

/// Exact vertical height consumed by [`push_main_pane_affiliation`] (SSoT for Auth scroll).
pub(super) fn main_pane_affiliation_height(state: &DashState) -> f32 {
    match &state.connection.home_affiliation {
        AffiliationState::Pending => 0.0,
        AffiliationState::Confirmed(_) => 20.0 + 24.0,
        AffiliationState::Unconfirmed { .. } => 20.0 + 24.0,
        AffiliationState::OperatorMismatch { .. } => 20.0 + 18.0 + 20.0 + 38.0,
    }
}

/// Push full (untruncated) affiliation details into the Home main pane.
///
/// Always reachable on both wide and narrow viewports (when the left rail is collapsed).
pub(super) fn push_main_pane_affiliation(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    x: f32,
    mut y: f32,
    fw: f32,
) -> f32 {
    let locale = state.locale;
    match &state.connection.home_affiliation {
        AffiliationState::Pending => y,
        AffiliationState::Confirmed(member) => {
            let org_line = gateway_i18n::affiliation_confirmed_line(
                locale,
                &member.operator.display_name,
                member.badge,
            );
            view.push_label(Rect::new(x, y, fw, 18.0), org_line, TEXT, 1.0);
            y += 20.0;
            view.push_label(Rect::new(x, y, fw, 18.0), member.full_handle(), MUTED, 1.0);
            y + 24.0
        }
        AffiliationState::Unconfirmed { endpoint } => {
            view.push_label(
                Rect::new(x, y, fw, 18.0),
                gateway_i18n::affiliation_unconfirmed_label(locale),
                TEXT,
                1.0,
            );
            y += 20.0;
            view.push_label(
                Rect::new(x, y, fw, 18.0),
                gateway_i18n::affiliation_endpoint_line(locale, endpoint),
                MUTED,
                1.0,
            );
            y + 24.0
        }
        AffiliationState::OperatorMismatch {
            endpoint,
            expected_operator_id,
            observed_operator_id,
            observed_display_name,
            observed_handle_domain,
        } => {
            view.push_label(
                Rect::new(x, y, fw, 18.0),
                gateway_i18n::operator_mismatch_label(locale),
                BTN_DANGER,
                1.0,
            );
            y += 20.0;
            let endpoint_line = gateway_i18n::affiliation_endpoint_with_observed(
                locale,
                endpoint,
                observed_display_name,
                observed_handle_domain,
            );
            view.push_label(Rect::new(x, y, fw, 16.0), endpoint_line, MUTED, 0.95);
            y += 18.0;
            view.push_label(
                Rect::new(x, y, fw, 16.0),
                gateway_i18n::affiliation_id_pair_line(
                    locale,
                    expected_operator_id,
                    observed_operator_id,
                ),
                MUTED,
                0.9,
            );
            y += 20.0;
            let reset = Rect::new(x, y, 220.0_f32.min(fw), 30.0);
            let reset_color = state.interact(WidgetId::OperatorMismatchReset, BTN_DANGER);
            if state.auth_control_focus == Some(WidgetId::OperatorMismatchReset) {
                view.push_rect_styled(
                    reset,
                    reset_color,
                    Some(crate::spatial_lens::glass::card_selected_payload()),
                    Some(crate::spatial_lens::glass::select_ring_border_packed()),
                );
            } else {
                view.push_rect(reset, reset_color);
            }
            view.push_label(
                Rect::new(
                    reset.x + 12.0,
                    reset.y + 7.0,
                    (reset.w - 24.0).max(0.0),
                    16.0,
                ),
                gateway_i18n::operator_mismatch_reset_sign_out(locale),
                TEXT,
                0.95,
            );
            view.register_hit(WidgetId::OperatorMismatchReset, reset);
            y + 38.0
        }
    }
}
