//! Onboarding Step1 primary Welcome view with responsive layout (s-976).
//!
//! Guarantees:
//! - Shows a single primary CTA ("はじめる") with the explicit connection target
//!   (`FRICK public · frick-eldy.com`) and a secondary path ("別のサーバーに接続") to the
//!   connection picker.
//! - Keeps the garden interactive region unobstructed (top on `<640dp`, right on `>=640dp`) via
//!   [`welcome_layout_rects`].
//! - Never hides active connection warnings (`OperatorMismatch`, cleartext confirmation, or
//!   non-default boot/restore status).
//! - Omits pre-auth locked tabs, stepper, `OFFICIAL` badge, and Coming soon strips.
//!
//! Non-guarantees:
//! - 3D garden rendering or crystal interaction (s-981 / s-982).
//! - Connection picker progressive disclosure or scrolling (s-977).

use super::super::*;
use super::step1::step1_widget_key;

/// Build the primary Welcome card for first-run Step1 (s-976).
pub(crate) fn build_step1_welcome_view(out: &mut AdaptedLayout, state: &DashState) {
    use crate::system_ui::paint::{append_adapted_layout, AdaptedViewBuilder};
    use crate::system_ui::ui_bridge::{
        adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
    };
    use alchemy_ui_core::{
        ButtonVariant, NodeKey, PanelSize, TextColor, TextSize, Theme, UiBuilder, UiFrame,
    };
    use alchemy_ui_text::DefaultShaper;

    let layout = welcome_layout_rects(state.canvas_w, state.canvas_h);
    let shell = layout.card;
    let body = step1_content_rect(shell);
    let theme = Theme::GATEWAY;
    let surface_bg = glass_color(theme.colors.surface);

    {
        let mut shell_layout = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut shell_layout);
            view.push_rect_styled(
                shell,
                surface_bg,
                Some(crate::spatial_lens::glass::shell_payload(false)),
                Some(theme.colors.outline.packed()),
            );
        }
        *out = shell_layout;
    }

    let locale = state.locale;
    let mut frame = UiFrame::new(theme);
    let mut shaper = DefaultShaper::default();
    let mut map = NodeWidgetMap::new();
    let panel = PanelSize::new(body.w, body.h);
    let target_line = gateway_i18n::welcome_target_line(
        locale,
        FRICK_PUBLIC_DISPLAY_NAME,
        FRICK_PUBLIC_DISPLAY_HOST,
    );
    let status_notice = welcome_status_notice(&state.connection.home_status)
        .map(|s| gateway_i18n::localize_known_status(locale, s));

    {
        let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
        ui.column(NodeKey::new(1))
            .gap(3)
            .px(0)
            .py(0)
            .w_full()
            .show(|ui| {
                // Brand header (no stepper, no OFFICIAL badge).
                ui.row(NodeKey::new(2))
                    .gap(3)
                    .px(0)
                    .py(0)
                    .items_center()
                    .w_full()
                    .h(36.0)
                    .show(|ui| {
                        ui.brand_mark(NodeKey::new(3), 36.0);
                        ui.text(NodeKey::new(4), "Alchemy")
                            .size(TextSize::Xl)
                            .min_h(36.0)
                            .color(TextColor::Content)
                            .show();
                    });

                ui.text(NodeKey::new(5), gateway_i18n::welcome_tagline(locale))
                    .size(TextSize::Base)
                    .color(TextColor::Muted)
                    .show();

                // Active warnings stay visible above the actions so narrow/short viewports
                // never push them off-screen.
                if let crate::api::auth::AffiliationState::OperatorMismatch {
                    endpoint,
                    expected_operator_id,
                    observed_operator_id,
                    ..
                } = &state.connection.home_affiliation
                {
                    let reset_k = step1_widget_key(WidgetId::OperatorMismatchReset);
                    map.bind(reset_k, WidgetId::OperatorMismatchReset);
                    let detail = format!(
                        "{} ({endpoint}: {expected_operator_id} != {observed_operator_id})",
                        gateway_i18n::operator_mismatch_label(locale)
                    );
                    ui.card_ex(NodeKey::new(15), false, |ui| {
                        ui.text(NodeKey::new(16), &detail)
                            .size(TextSize::Sm)
                            .color(TextColor::Danger)
                            .show();
                        ui.button_ex(
                            reset_k,
                            gateway_i18n::operator_mismatch_reset(locale),
                            ButtonVariant::Neutral,
                        );
                    });
                }

                if let Some(warning) = state.cleartext_remote_warning() {
                    ui.text(NodeKey::new(17), warning)
                        .size(TextSize::Sm)
                        .color(TextColor::Danger)
                        .show();
                } else if let Some(notice) = status_notice {
                    ui.text(NodeKey::new(18), notice)
                        .size(TextSize::Sm)
                        .color(TextColor::Muted)
                        .show();
                }

                // Primary CTA + explicit target server.
                let start_k = step1_widget_key(WidgetId::WelcomeStart);
                map.bind(start_k, WidgetId::WelcomeStart);
                ui.button_ex(
                    start_k,
                    gateway_i18n::welcome_start(locale),
                    ButtonVariant::Primary,
                );

                ui.text(NodeKey::new(20), &target_line)
                    .size(TextSize::Sm)
                    .color(TextColor::Muted)
                    .show();

                // Secondary navigation to the full connection picker.
                let other_k = step1_widget_key(WidgetId::WelcomeOtherServer);
                map.bind(other_k, WidgetId::WelcomeOtherServer);
                ui.button_ex(
                    other_k,
                    gateway_i18n::welcome_other_server(locale),
                    ButtonVariant::Neutral,
                );

                // Client-local garden interaction hint (two short lines so narrow cards never clip).
                ui.column(NodeKey::new(21))
                    .gap(1)
                    .px(0)
                    .py(0)
                    .w_full()
                    .show(|ui| {
                        ui.text(NodeKey::new(22), gateway_i18n::welcome_garden_hint(locale))
                            .size(TextSize::Xs)
                            .color(TextColor::Muted)
                            .show();
                        ui.text(NodeKey::new(23), gateway_i18n::welcome_garden_note(locale))
                            .size(TextSize::Xs)
                            .color(TextColor::Muted)
                            .show();
                    });
            });
    }

    apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
    let mut body_layout = AdaptedLayout::default();
    adapted_from_ui_frame(&frame, &map, &mut body_layout);
    let content_clip_r = Rect::new(0.0, 0.0, body.w, body.h);
    for m in &mut body_layout.meta {
        let clipped = match m.clip {
            Some(c) => Rect::new(c[0], c[1], c[2], c[3])
                .intersect(content_clip_r)
                .unwrap_or(content_clip_r),
            None => content_clip_r,
        };
        m.clip = Some([clipped.x, clipped.y, clipped.w, clipped.h]);
    }
    for h in &mut body_layout.hits {
        if h.rect[1] + h.rect[3] > body.h {
            h.rect[3] = (body.h - h.rect[1]).max(0.0);
        }
    }
    body_layout
        .hits
        .retain(|h| h.rect[1] < body.h - 0.5 && h.rect[3] > 1.0);
    offset_adapted_layout(&mut body_layout, body.x, body.y);
    append_adapted_layout(out, &body_layout);
}

/// Surface non-default status notices (e.g. async restore `Checking sign-in...` or pre-connect
/// errors) on Welcome while keeping the idle first-run view clean.
fn welcome_status_notice(status: &str) -> Option<&str> {
    let trimmed = status.trim();
    if trimmed.is_empty()
        || matches!(
            trimmed,
            "Choose where to connect" | "Sign in to continue" | "Sign in to create or join a world"
        )
    {
        None
    } else {
        Some(trimmed)
    }
}
