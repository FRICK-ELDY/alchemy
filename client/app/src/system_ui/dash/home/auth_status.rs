//! Compact connection-status & retry strip for the signed-out Step2 auth header (s-993).
//!
//! Guarantees:
//! - Surfaces separated connection phase and s-966 operator verification summary inside the
//!   pinned auth header without altering `AUTH_HEADER_H` or blocking manual login/register.
//! - Preserves manual form validation and login/register error messages whenever active.
//! - Exposes an explicit Retry button (`WidgetId::ConnectionStatusRetry`) alongside the
//!   existing `Step2Back` ("Change server") control when the active probe can be retried.

use super::super::*;
use crate::system_ui::dash::connection_status_i18n;
use crate::system_ui::dash::state::is_replaceable_home_status;

/// Paint the Step2 auth header status line with optional separated connection status + Retry CTA.
pub(super) fn paint_auth_header_status_row(
    view: &mut DashLayerBuilder<'_>,
    state: &DashState,
    x: f32,
    y: f32,
    inner_w: f32,
) {
    let locale = state.locale;
    let ep = state.current_connection_endpoints();
    let conn_status = &state.connection.connection_status;
    let show_conn_status = conn_status.has_visible_status()
        && conn_status.matches_endpoints(&ep.auth_url, &ep.world_url, &ep.assets_url);
    let show_retry = show_conn_status && conn_status.can_retry();

    let retry_w = if show_retry {
        76.0_f32.min((inner_w * 0.24).max(60.0))
    } else {
        0.0
    };
    let text_w = if show_retry {
        (inner_w - retry_w - 8.0).max(40.0)
    } else {
        inner_w
    };

    let manual_override = state.connection.home_field_error.is_some()
        || !is_replaceable_home_status(&state.connection.home_status);

    let (status_text, status_color) = if show_conn_status && !manual_override {
        let color = if matches!(conn_status.phase, ConnectionPhase::Unreachable)
            || matches!(
                conn_status.verification,
                OperatorVerificationStatus::Mismatch { .. }
                    | OperatorVerificationStatus::Failure { .. }
            ) {
            BTN_DANGER
        } else {
            MUTED
        };
        (
            connection_status_i18n::step2_compact_summary(locale, conn_status),
            color,
        )
    } else {
        (
            gateway_i18n::localize_known_status(locale, &state.connection.home_status).to_string(),
            MUTED,
        )
    };

    view.push_label(
        Rect::new(x, y, text_w, 18.0),
        status_text,
        status_color,
        0.95,
    );

    if show_retry {
        let retry_rect = Rect::new(x + inner_w - retry_w, y - 3.0, retry_w, 24.0);
        let color = state.interact(WidgetId::ConnectionStatusRetry, BTN);
        if state.auth_control_focus == Some(WidgetId::ConnectionStatusRetry) {
            view.push_rect_styled(
                retry_rect,
                color,
                Some(crate::spatial_lens::glass::card_selected_payload()),
                Some(crate::spatial_lens::glass::select_ring_border_packed()),
            );
        } else {
            view.push_control(retry_rect, color);
        }
        view.push_label(
            Rect::new(
                retry_rect.x + 8.0,
                retry_rect.y + 4.0,
                (retry_rect.w - 16.0).max(0.0),
                16.0,
            ),
            connection_status_i18n::retry_button(locale),
            TEXT,
            0.95,
        );
        view.register_hit(WidgetId::ConnectionStatusRetry, retry_rect);
    }
}
