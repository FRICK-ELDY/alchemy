//! Onboarding Step1 connection list (FRICK public, Direct connect, Recent profiles).

use super::super::*;

fn recent_connect_id(index: usize) -> Option<WidgetId> {
    match index {
        0 => Some(WidgetId::OperatorRecentConnect0),
        1 => Some(WidgetId::OperatorRecentConnect1),
        2 => Some(WidgetId::OperatorRecentConnect2),
        3 => Some(WidgetId::OperatorRecentConnect3),
        4 => Some(WidgetId::OperatorRecentConnect4),
        5 => Some(WidgetId::OperatorRecentConnect5),
        6 => Some(WidgetId::OperatorRecentConnect6),
        7 => Some(WidgetId::OperatorRecentConnect7),
        _ => None,
    }
}

fn recent_delete_id(index: usize) -> Option<WidgetId> {
    match index {
        0 => Some(WidgetId::OperatorRecentDelete0),
        1 => Some(WidgetId::OperatorRecentDelete1),
        2 => Some(WidgetId::OperatorRecentDelete2),
        3 => Some(WidgetId::OperatorRecentDelete3),
        4 => Some(WidgetId::OperatorRecentDelete4),
        5 => Some(WidgetId::OperatorRecentDelete5),
        6 => Some(WidgetId::OperatorRecentDelete6),
        7 => Some(WidgetId::OperatorRecentDelete7),
        _ => None,
    }
}

pub(crate) fn build_step1_operator_view(out: &mut AdaptedLayout, state: &DashState) {
    if state.step1_shows_welcome() {
        super::welcome::build_step1_welcome_view(out, state);
        return;
    }

    use crate::system_ui::paint::{append_adapted_layout, AdaptedViewBuilder};
    use crate::system_ui::ui_bridge::{
        adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
    };
    use alchemy_ui_core::{
        ButtonVariant, FieldAction, FieldActionButton, FieldSize, NodeKey, PanelSize, TextColor,
        TextSize, Theme, UiBuilder, UiFrame,
    };
    use alchemy_ui_text::DefaultShaper;

    let shell = step1_float_shell_rect(state);
    let body = step1_content_rect(shell);

    // Outer floating glass board (x0135).
    {
        let mut shell_layout = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut shell_layout);
            view.push_shell(shell, BG);
        }
        *out = shell_layout;
    }

    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = DefaultShaper::default();
    let mut map = NodeWidgetMap::new();
    // Keep Browse federation strip out of the layout budget (Advanced must not cover it).
    const FEDERATION_H: f32 = 28.0;
    let content_h = (body.h - FEDERATION_H).max(80.0);
    let panel = PanelSize::new(body.w, content_h);

    let mut host_shown = state.connection.custom_host.clone();
    let focused = state.connection.custom_host_focus;
    let field_selected = focused && state.connection.field_select_all;
    if focused && !state.connection.ime_preedit_paint.is_empty() {
        host_shown.push_str(&state.connection.ime_preedit_paint);
    }
    if host_shown.is_empty() {
        host_shown = if focused {
            "_".into()
        } else {
            CUSTOM_DEFAULT_HOST.into()
        };
    } else if focused && !field_selected {
        host_shown.push('_');
    }

    {
        let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
        // gap(3): leave room for Official + one Recent above federation at 540p.
        ui.column(NodeKey::new(1))
            .gap(3)
            .px(0)
            .py(0)
            .w_full()
            .show(|ui| {
                // Header: brand + title + stepper + locale
                // py(0)+h=mark: pad must not shrink items_center inner below the brand.
                ui.row(NodeKey::new(2))
                    .gap(3)
                    .px(0)
                    .py(0)
                    .items_center()
                    .w_full()
                    .h(36.0)
                    .justify_between()
                    .show(|ui| {
                        ui.row(NodeKey::new(3))
                            .gap(3)
                            .px(0)
                            .py(0)
                            .items_center()
                            .show(|ui| {
                                ui.brand_mark(NodeKey::new(4), 36.0);
                                ui.text(NodeKey::new(5), "Alchemy")
                                    .size(TextSize::Lg)
                                    .min_h(36.0)
                                    .color(TextColor::Content)
                                    .show();
                            });
                        // Fixed columns so steps never read as one run-on string.
                        ui.row(NodeKey::new(6))
                            .gap(3)
                            .px(0)
                            .py(0)
                            .items_center()
                            .show(|ui| {
                                for (i, (label, active)) in
                                    [("1 Server", true), ("2 Sign in", false), ("3 Home", false)]
                                        .iter()
                                        .enumerate()
                                {
                                    ui.text(NodeKey::new(70 + i as u32), *label)
                                        .size(TextSize::Sm)
                                        .min_w(84.0)
                                        .color(if *active {
                                            TextColor::Accent
                                        } else {
                                            TextColor::Muted
                                        })
                                        .show();
                                }
                            });
                        let locale_k = step1_widget_key(WidgetId::Step1LocaleToggle);
                        map.bind(locale_k, WidgetId::Step1LocaleToggle);
                        ui.button_ex(
                            locale_k,
                            if state.connection.step1_locale_ja {
                                "JA"
                            } else {
                                "EN"
                            },
                            ButtonVariant::Neutral,
                        );
                    });

                // Title + subtitle hug; outer column gap was opening the subtitle too much.
                ui.column(NodeKey::new(9))
                    .gap(1)
                    .px(0)
                    .py(0)
                    .w_full()
                    .show(|ui| {
                        ui.row(NodeKey::new(12))
                            .gap(2)
                            .px(0)
                            .py(0)
                            .items_center()
                            .w_full()
                            .justify_between()
                            .show(|ui| {
                                ui.text(NodeKey::new(10), "Choose where to connect")
                                    .size(TextSize::Xl)
                                    .color(TextColor::Content)
                                    .show();
                                if state.step1_can_return_to_welcome() {
                                    let back_k = step1_widget_key(WidgetId::Step1Back);
                                    map.bind(back_k, WidgetId::Step1Back);
                                    ui.button_ex(back_k, "戻る", ButtonVariant::Neutral);
                                }
                            });
                        // A pending remote-cleartext confirmation replaces the hint so the
                        // first (blocked) Connect visibly says why nothing happened.
                        let (hint, hint_color) = match state.cleartext_remote_warning() {
                            Some(warning) => (warning, TextColor::Danger),
                            None => ("You can change this later in Settings.", TextColor::Muted),
                        };
                        ui.text(NodeKey::new(11), hint)
                            .size(TextSize::Sm)
                            .color(hint_color)
                            .show();
                    });

                // Post-hoc operator_id mismatch banner & explicit reset button (s-965).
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
                        crate::api::auth::AffiliationState::MISMATCH_LABEL
                    );
                    ui.card_ex(NodeKey::new(15), false, |ui| {
                        ui.text(NodeKey::new(16), &detail)
                            .size(TextSize::Sm)
                            .color(TextColor::Danger)
                            .show();
                        ui.button_ex(reset_k, "確認してリセット", ButtonVariant::Neutral);
                    });
                }

                // Direct connect card
                let direct_selected = state.connection.operator == OperatorKind::Custom;
                ui.card_ex(NodeKey::new(20), direct_selected, |ui| {
                    let host_k = step1_widget_key(WidgetId::OperatorCustomHost);
                    map.bind(host_k, WidgetId::OperatorCustomHost);
                    let connect_k = step1_widget_key(WidgetId::OperatorCustom);
                    map.bind(connect_k, WidgetId::OperatorCustom);
                    let adv_k = step1_widget_key(WidgetId::OperatorCustomAdvanced);
                    map.bind(adv_k, WidgetId::OperatorCustomAdvanced);
                    let adv_label = if state.connection.custom_advanced_open {
                        "Advanced (hide)"
                    } else {
                        "Advanced"
                    };
                    ui.field_with_action(FieldAction {
                        field_key: host_k,
                        shown: &host_shown,
                        focused,
                        select_all: field_selected,
                        leading_icon: Some("link"),
                        actions: &[
                            FieldActionButton {
                                key: adv_k,
                                label: adv_label,
                                variant: ButtonVariant::Ghost,
                            },
                            FieldActionButton {
                                key: connect_k,
                                label: "Connect",
                                variant: ButtonVariant::Primary,
                            },
                        ],
                    });
                    if state.connection.custom_advanced_open {
                        let fields = [
                            (
                                CustomEndpointField::Auth,
                                state.connection.custom_auth_url.as_str(),
                                "https://example.com",
                            ),
                            (
                                CustomEndpointField::World,
                                state.connection.custom_world_url.as_str(),
                                "https://example.com",
                            ),
                            (
                                CustomEndpointField::Assets,
                                state.connection.custom_assets_url.as_str(),
                                "https://example.com",
                            ),
                            (
                                CustomEndpointField::Relay,
                                state.connection.custom_zenoh_connect.as_str(),
                                "tls/relay.example.com:7447",
                            ),
                        ];
                        // Side-label 2×2 (no stacked captions / banner) fits Official above federation.
                        ui.column(NodeKey::new(199))
                            .gap(1)
                            .px(0)
                            .py(0)
                            .w_full()
                            .show(|ui| {
                                let pair_gap = ui.theme().space.get(2);
                                let card_pad = ui.theme().space.get(2);
                                let label_w = 44.0;
                                let label_gap = ui.theme().space.get(1);
                                let avail = (panel.w_dp - card_pad * 2.0).max(120.0);
                                let half = ((avail - pair_gap) * 0.5).max(80.0);
                                let field_w = (half - label_w - label_gap).max(56.0);
                                for (row_i, chunk) in fields.chunks(2).enumerate() {
                                    ui.row(NodeKey::new(200 + row_i as u32))
                                        .gap(2)
                                        .px(0)
                                        .py(0)
                                        .items_center()
                                        .w_full()
                                        .show(|ui| {
                                            for (j, (field, value, placeholder)) in
                                                chunk.iter().enumerate()
                                            {
                                                let i = row_i * 2 + j;
                                                let wid = field.widget_id();
                                                let nk = step1_widget_key(wid);
                                                map.bind(nk, wid);
                                                let f_focus =
                                                    state.connection.custom_endpoint_focus
                                                        == Some(*field);
                                                let selected =
                                                    f_focus && state.connection.field_select_all;
                                                let mut shown = value.to_string();
                                                if f_focus
                                                    && !state
                                                        .connection
                                                        .ime_preedit_paint
                                                        .is_empty()
                                                {
                                                    shown.push_str(
                                                        &state.connection.ime_preedit_paint,
                                                    );
                                                }
                                                if shown.is_empty() {
                                                    shown = if f_focus {
                                                        "_".into()
                                                    } else {
                                                        (*placeholder).into()
                                                    };
                                                } else if f_focus && !selected {
                                                    shown.push('_');
                                                }
                                                ui.row(NodeKey::new(210 + i as u32))
                                                    .gap(1)
                                                    .px(0)
                                                    .py(0)
                                                    .items_center()
                                                    .show(|ui| {
                                                        ui.text(
                                                            NodeKey::new(220 + i as u32),
                                                            field.label(),
                                                        )
                                                        .size(TextSize::Xs)
                                                        .min_w(label_w)
                                                        .color(TextColor::Muted)
                                                        .show();
                                                        ui.field_sized(
                                                            nk,
                                                            &shown,
                                                            f_focus,
                                                            selected,
                                                            None,
                                                            FieldSize::exact(field_w, 26.0),
                                                        );
                                                    });
                                            }
                                        });
                                }
                            });
                    }
                });

                // Connections heading hugs the list (outer gap alone was too airy).
                ui.column(NodeKey::new(29))
                    .gap(1)
                    .px(0)
                    .py(0)
                    .w_full()
                    .show(|ui| {
                        ui.section_label(NodeKey::new(30), "Connections");

                        // FRICK public row
                        let frick_selected = state.connection.operator == OperatorKind::Official;
                        ui.list_row(
                            NodeKey::new(31),
                            "server",
                            FRICK_PUBLIC_DISPLAY_NAME,
                            FRICK_PUBLIC_DISPLAY_HOST,
                            frick_selected,
                            |ui| {
                                let nk = step1_widget_key(WidgetId::OperatorOfficial);
                                map.bind(nk, WidgetId::OperatorOfficial);
                                ui.button_ex(nk, "Connect", ButtonVariant::Primary);
                            },
                        );

                        // Fit Recent rows above the Federation footer (x0138/x0139).
                        let row_h = 48.0_f32;
                        let row_stride = row_h + ui.theme().space.get(1);
                        let browse_top = content_h;
                        // Next-child Y already includes this column's gap (no extra subtract).
                        let y_next = ui.content_cursor_y();
                        let space_for_recent = (browse_top - y_next).max(0.0);
                        let fit_slots = if space_for_recent + 1e-3 < row_h {
                            0
                        } else {
                            1 + ((space_for_recent - row_h) / row_stride).floor() as usize
                        };
                        let recent_slots = state
                            .connection
                            .connection_profiles
                            .len()
                            .min(crate::prefs::operator::RECENT_PROFILE_UI_SLOTS)
                            .min(fit_slots);
                        for i in 0..recent_slots {
                            let Some(profile) = state.connection.connection_profiles.get(i) else {
                                break;
                            };
                            let Some(connect_id) = recent_connect_id(i) else {
                                break;
                            };
                            let Some(delete_id) = recent_delete_id(i) else {
                                break;
                            };
                            let selected = state.connection.operator == OperatorKind::Custom
                                && state.connection.custom_auth_url == profile.auth_url
                                && state.connection.custom_world_url == profile.world_url
                                && state.connection.custom_assets_url == profile.assets_url
                                && state.connection.custom_zenoh_connect == profile.zenoh_connect;
                            ui.list_row(
                                NodeKey::new(40 + i as u32),
                                "server",
                                &profile.display_name,
                                &profile.auth_url,
                                selected,
                                |ui| {
                                    let dk = step1_widget_key(delete_id);
                                    map.bind(dk, delete_id);
                                    ui.button_ex(dk, "Delete", ButtonVariant::Neutral);
                                    let ck = step1_widget_key(connect_id);
                                    map.bind(ck, connect_id);
                                    ui.button_ex(ck, "Connect", ButtonVariant::Primary);
                                },
                            );
                        }
                    });
            });
    }

    apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
    let mut body_layout = AdaptedLayout::default();
    adapted_from_ui_frame(&frame, &map, &mut body_layout);
    // Scissor body to the content band so a tall Advanced card cannot paint into federation.
    let content_clip_r = Rect::new(0.0, 0.0, body.w, content_h);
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
        if h.rect[1] + h.rect[3] > content_h {
            h.rect[3] = (content_h - h.rect[1]).max(0.0);
        }
    }
    body_layout
        .hits
        .retain(|h| h.rect[1] < content_h - 0.5 && h.rect[3] > 1.0);
    offset_adapted_layout(&mut body_layout, body.x, body.y);

    // Body first, then federation on top. Hit-test is rev() — full strip wins (x0138).
    append_adapted_layout(out, &body_layout);
    {
        use crate::system_ui::paint::AdaptedViewBuilder;
        let mut fed = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut fed);
            let browse = Rect::new(body.x, body.y + content_h, body.w, FEDERATION_H);
            view.push_control(browse, state.interact(WidgetId::OperatorFederation, BTN));
            view.push_label(
                Rect::new(browse.x + 10.0, browse.y + 6.0, browse.w - 20.0, 16.0),
                "Browse federation - Coming soon",
                MUTED,
                1.0,
            );
            view.register_hit(WidgetId::OperatorFederation, browse);
        }
        append_adapted_layout(out, &fed);
    }
}

pub(super) fn step1_widget_key(id: WidgetId) -> alchemy_ui_core::NodeKey {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    alchemy_ui_core::NodeKey::new((h.finish() as u32) | 1)
}
