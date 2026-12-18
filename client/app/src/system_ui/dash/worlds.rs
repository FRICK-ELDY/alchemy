//! Step1 connection list / Federation stub / MainHub (Participation | Organizing) views.

use super::home::{build_home_left_pane, home_split_rects, HOME_PANE_PAD};
use super::*;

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
                        ui.text(NodeKey::new(10), "Choose where to connect")
                            .size(TextSize::Xl)
                            .color(TextColor::Content)
                            .show();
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

fn step1_widget_key(id: WidgetId) -> alchemy_ui_core::NodeKey {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    alchemy_ui_core::NodeKey::new((h.finish() as u32) | 1)
}

pub(crate) fn build_federation_stub_view(out: &mut AdaptedLayout, state: &DashState) {
    use crate::system_ui::paint::{append_adapted_layout, AdaptedViewBuilder};
    use crate::system_ui::ui_bridge::{
        adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
    };
    use alchemy_ui_core::{
        ButtonVariant, NodeKey, PanelSize, TextColor, TextSize, Theme, UiBuilder, UiFrame,
    };
    use alchemy_ui_text::DefaultShaper;

    let shell = step1_float_shell_rect(state);
    let body = step1_content_rect(shell);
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
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(body.w, body.h), 0, &mut shaper);
        ui.column(NodeKey::new(1))
            .gap(6)
            .pad(0)
            .w_full()
            .show(|ui| {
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
                                    if i > 0 {
                                        ui.text(NodeKey::new(80 + i as u32), "|")
                                            .size(TextSize::Sm)
                                            .color(TextColor::Muted)
                                            .show();
                                    }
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
                ui.text(NodeKey::new(10), "Browse federation")
                    .size(TextSize::Sm)
                    .color(TextColor::Muted)
                    .show();
                ui.text(NodeKey::new(11), "Federation directory (Coming soon)")
                    .size(TextSize::Xl)
                    .color(TextColor::Content)
                    .show();
                ui.text(
                    NodeKey::new(12),
                    "No federation hubs listed yet. Coming soon.",
                )
                .size(TextSize::Base)
                .color(TextColor::Muted)
                .show();
                let back_k = step1_widget_key(WidgetId::FederationStubBack);
                map.bind(back_k, WidgetId::FederationStubBack);
                ui.button_ex(back_k, "BACK", ButtonVariant::Neutral);
            });
    }
    apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
    let mut body_layout = AdaptedLayout::default();
    adapted_from_ui_frame(&frame, &map, &mut body_layout);
    offset_adapted_layout(&mut body_layout, body.x, body.y);
    append_adapted_layout(out, &body_layout);
}

const MAIN_PUBLIC_ROW_IDS: [WidgetId; 8] = [
    WidgetId::MainPublicRow0,
    WidgetId::MainPublicRow1,
    WidgetId::MainPublicRow2,
    WidgetId::MainPublicRow3,
    WidgetId::MainPublicRow4,
    WidgetId::MainPublicRow5,
    WidgetId::MainPublicRow6,
    WidgetId::MainPublicRow7,
];

const MAIN_MY_WORLD_ROW_IDS: [WidgetId; 8] = [
    WidgetId::MainMyWorldRow0,
    WidgetId::MainMyWorldRow1,
    WidgetId::MainMyWorldRow2,
    WidgetId::MainMyWorldRow3,
    WidgetId::MainMyWorldRow4,
    WidgetId::MainMyWorldRow5,
    WidgetId::MainMyWorldRow6,
    WidgetId::MainMyWorldRow7,
];

pub(crate) fn build_main_hub_view(out: &mut AdaptedLayout, state: &DashState) {
    let body = page_body_rect(state);
    let (split, left, main) = home_split_rects(body);
    let main_x = main.x;
    let cy0 = main.y;
    let main_w = main.w;
    let ch = main.h;

    let mut view = PageViewBuilder::new(out);
    if split {
        view.push_center_board(state, left);
        view.with_clip(left, |view| {
            build_home_left_pane(view, state, left);
        });
    }
    view.push_center_board(state, main);
    view.with_clip(main, |view| {
        // Narrow hub: keep logout reachable without the left rail.
        let (hub_y, hub_h) = if !split && state.connection.home_logged_in_as.is_some() {
            let logout_w = 132.0_f32.min(main_w);
            let logout = Rect::new(main_x + main_w - logout_w, cy0 + 2.0, logout_w, 28.0);
            let name_w = (logout.x - main_x - 16.0).max(0.0);
            if name_w >= 40.0 {
                let name = state.connection.home_logged_in_as.as_deref().unwrap_or("");
                view.push_label(
                    Rect::new(main_x + 8.0, cy0 + 4.0, name_w, 18.0),
                    name,
                    TEXT,
                    1.0,
                );
            }
            view.push_rect(logout, state.interact(WidgetId::HomeLogout, BTN_DANGER));
            view.push_label(
                Rect::new(
                    logout.x + 16.0,
                    logout.y + 6.0,
                    (logout_w - 32.0).max(0.0),
                    16.0,
                ),
                "Log out",
                TEXT,
                1.0,
            );
            view.register_hit(WidgetId::HomeLogout, logout);
            let y = cy0 + 36.0;
            (y, (ch - 36.0).max(80.0))
        } else {
            (cy0, ch)
        };
        // Same content inset as the left rail (`HOME_PANE_PAD`).
        let pad = HOME_PANE_PAD;
        let cx = main_x + pad;
        let cy0 = hub_y + pad;
        let cw = (main_w - pad * 2.0).max(1.0);
        let ch = (hub_h - pad * 2.0).max(80.0);
        build_main_hub_view_inner(view, state, cx, cy0, cw, ch);
    });
}

fn build_main_hub_view_inner(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    cy0: f32,
    cw: f32,
    ch: f32,
) {
    view.push_label(
        Rect::new(cx, cy0, cw, 18.0),
        &state.connection.home_status,
        MUTED,
        1.0,
    );

    let tab_y = cy0 + 28.0;
    let tab_h = 36.0;
    let tab_gap = 12.0;
    let tab_w = ((cw - tab_gap) * 0.5).max(120.0);
    let part = Rect::new(cx, tab_y, tab_w, tab_h);
    let org = Rect::new(cx + tab_w + tab_gap, tab_y, tab_w, tab_h);
    let part_c = if state.main_hub_tab == MainHubTab::Participation {
        ACCENT
    } else {
        BTN
    };
    let org_c = if !state.server_operator {
        Color::rgba(0.22, 0.23, 0.26, 1.0)
    } else if state.main_hub_tab == MainHubTab::Organizing {
        ACCENT
    } else {
        BTN
    };
    view.push_rect(part, state.interact(WidgetId::MainTabParticipation, part_c));
    view.push_label(
        Rect::new(part.x + 12.0, part.y + 10.0, part.w - 24.0, 16.0),
        "Participation",
        TEXT,
        1.3,
    );
    view.register_hit(WidgetId::MainTabParticipation, part);
    view.push_rect(
        org,
        if state.server_operator {
            state.interact(WidgetId::MainTabOrganizing, org_c)
        } else {
            org_c
        },
    );
    view.push_label(
        Rect::new(org.x + 12.0, org.y + 10.0, org.w - 24.0, 16.0),
        if state.server_operator {
            "Organizing"
        } else {
            "Organizing (Settings)"
        },
        if state.server_operator { TEXT } else { MUTED },
        1.3,
    );
    // Always hittable so off-state can show the Settings tip.
    view.register_hit(WidgetId::MainTabOrganizing, org);

    let body_y = tab_y + tab_h + 16.0;
    let body_h = (ch - (body_y - cy0)).max(80.0);
    // Gate body even if chrome sync / create-back left Organizing while flag is OFF.
    let hub_tab = if state.server_operator {
        state.main_hub_tab
    } else {
        MainHubTab::Participation
    };
    match hub_tab {
        MainHubTab::Participation => {
            build_main_hub_participation_view(view, state, cx, body_y, cw, body_h);
        }
        MainHubTab::Organizing => {
            build_main_hub_organizing_view(view, state, cx, body_y, cw, body_h);
        }
    }
}

fn build_main_hub_participation_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
    ch: f32,
) {
    let mut y = y0;
    view.push_label(
        Rect::new(cx, y, cw, 18.0),
        "Friends & Following - Active sessions",
        TEXT,
        1.4,
    );
    y += 24.0;
    // Compact stub so Public sessions keeps more rows at 960×540.
    view.push_rect(
        Rect::new(cx, y, cw, 32.0),
        Color::rgba(0.10, 0.11, 0.14, 1.0),
    );
    view.push_label(
        Rect::new(cx + 12.0, y + 8.0, cw - 24.0, 16.0),
        "Friends coming soon.",
        MUTED,
        1.0,
    );
    y += 40.0;

    view.push_label(
        Rect::new(cx, y, cw * 0.55, 18.0),
        "Public sessions",
        TEXT,
        1.4,
    );
    let refresh = Rect::new(cx + cw - 100.0, y - 4.0, 100.0, 28.0);
    view.push_rect(refresh, state.interact(WidgetId::MainHubRefresh, BTN));
    view.push_label(
        Rect::new(refresh.x + 16.0, refresh.y + 6.0, 68.0, 16.0),
        "Refresh",
        TEXT,
        1.1,
    );
    view.register_hit(WidgetId::MainHubRefresh, refresh);
    y += 28.0;

    // Keep Join inside the content box so bottom [`HOME_PANE_PAD`] stays clear of the board edge.
    let join_gap = 8.0;
    let join_h = 36.0;
    let list_h = (ch - (y - y0) - join_gap - join_h)
        .max(72.0)
        .min(state.worlds_catalog_list_h());
    let list = Rect::new(cx, y, cw, list_h);
    view.push_rect(list, Color::rgba(0.10, 0.11, 0.14, 1.0));

    // Catalog API already returns visible/joinable rooms only (x007c).
    let page_label;
    if state.room.worlds_rooms.is_empty() {
        page_label = None;
        let empty_hint = if state.server_operator {
            "No public sessions yet. Refresh, or create one under Organizing."
        } else {
            "No public sessions yet. Refresh, or enable Server Operator in Settings to create."
        };
        view.push_label(
            Rect::new(cx + 12.0, y + 20.0, cw - 24.0, 40.0),
            empty_hint,
            MUTED,
            1.1,
        );
    } else {
        let row_h = 36.0;
        let gap = 4.0;
        let visible = DashState::worlds_catalog_visible_rows(list_h);
        let max_scroll = state.room.worlds_rooms.len().saturating_sub(visible);
        let start = state.room.worlds_catalog_scroll.min(max_scroll);
        let end = (start + visible).min(state.room.worlds_rooms.len());
        view.with_clip(list, |view| {
            for (vis_i, &id) in MAIN_PUBLIC_ROW_IDS.iter().enumerate().take(visible) {
                let room_i = start + vis_i;
                let Some((room_id, visibility, _role, _owner)) =
                    state.room.worlds_rooms.get(room_i)
                else {
                    break;
                };
                let ry = y + 8.0 + vis_i as f32 * (row_h + gap);
                let r = Rect::new(cx + 8.0, ry, cw - 16.0, row_h);
                let selected = state.room.worlds_selected.as_deref() == Some(room_id.as_str());
                let base = if selected { ACCENT } else { BTN };
                view.push_rect(r, state.interact(id, base));
                view.push_label(
                    Rect::new(r.x + 8.0, r.y + 10.0, r.w - 16.0, 16.0),
                    format!("{room_id} - {visibility}"),
                    TEXT,
                    1.1,
                );
                view.register_hit(id, r);
            }
        });
        page_label = if max_scroll > 0 {
            Some(format!(
                "{start}-{end}/{n}",
                start = start + 1,
                n = state.room.worlds_rooms.len()
            ))
        } else {
            None
        };
    }

    let join_y = y + list_h + join_gap;
    let join = Rect::new(cx, join_y, cw.min(280.0), join_h);
    let join_enabled = state
        .room
        .worlds_selected
        .as_ref()
        .is_some_and(|sel| state.room.worlds_rooms.iter().any(|(id, ..)| id == sel));
    let join_c = if join_enabled { ACCENT } else { BTN };
    view.push_rect(join, state.interact(WidgetId::MainHubJoin, join_c));
    view.push_label(
        Rect::new(join.x + 12.0, join.y + 10.0, join.w - 24.0, 16.0),
        "Join",
        TEXT,
        1.3,
    );
    if join_enabled {
        view.register_hit(WidgetId::MainHubJoin, join);
    }
    if let Some(page) = page_label.as_ref() {
        let page_w = 88.0;
        view.push_label(
            Rect::new(cx + cw - page_w, join_y + 10.0, page_w, 16.0),
            page,
            MUTED,
            0.9,
        );
    }
    if !state.room.worlds_status.is_empty() {
        let status_w = if page_label.is_some() {
            (cw - join.w - 12.0 - 96.0).max(40.0)
        } else {
            (cw - join.w - 12.0).max(40.0)
        };
        view.push_label(
            Rect::new(cx + join.w + 12.0, join_y + 10.0, status_w, 16.0),
            &state.room.worlds_status,
            MUTED,
            1.0,
        );
    }
}

fn build_main_hub_organizing_view(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    cx: f32,
    y0: f32,
    cw: f32,
    ch: f32,
) {
    let body = Rect::new(cx, y0, cw, ch);
    // Outer float shell already paints the board; skip flat fill so corners stay (x0142).
    if !state.connection.shell.float_chrome_bars() {
        view.push_rect(body, Color::rgba(0.12, 0.13, 0.16, 1.0));
    }

    let content_h = organizing_content_height(state);
    let max_body_scroll = (content_h - ch).max(0.0);
    let scroll = state.organizing_scroll.clamp(0.0, max_body_scroll);
    let bar = super::metrics::settings_scrollbar_geom(body, content_h, scroll);
    // Reserve right gutter when the scrollbar is shown so cards / Refresh never sit under it.
    let content_w = if bar.is_some() {
        (cw - super::metrics::SETTINGS_SCROLLBAR_W
            - super::metrics::SETTINGS_SCROLLBAR_MARGIN * 2.0)
            .max(1.0)
    } else {
        cw
    };
    let mut y = y0 - scroll;

    // Primary overflow mask: scissor body like Settings (Host / Create stay reachable).
    view.with_clip(body, |view| {
        view.push_label(
            Rect::new(cx, y, content_w, 18.0),
            "Popular worlds",
            TEXT,
            1.4,
        );
        y += 24.0;
        view.push_rect(
            Rect::new(cx, y, content_w, 56.0),
            Color::rgba(0.10, 0.11, 0.14, 1.0),
        );
        view.push_label(
            Rect::new(cx + 12.0, y + 12.0, (content_w - 24.0).max(0.0), 16.0),
            "Popular catalog is not connected yet.",
            MUTED,
            1.1,
        );
        view.push_label(
            Rect::new(cx + 12.0, y + 32.0, (content_w - 24.0).max(0.0), 16.0),
            "Coming soon - templates to host from will appear here.",
            MUTED,
            1.0,
        );
        y += 68.0;

        view.push_label(
            Rect::new(cx, y, content_w * 0.55, 18.0),
            "My worlds",
            TEXT,
            1.4,
        );
        let refresh = Rect::new(cx + content_w - 100.0, y - 4.0, 100.0, 28.0);
        view.push_rect(refresh, state.interact(WidgetId::MainHubRefresh, BTN));
        view.push_label(
            Rect::new(refresh.x + 16.0, refresh.y + 6.0, 68.0, 16.0),
            "Refresh",
            TEXT,
            1.1,
        );
        view.register_hit(WidgetId::MainHubRefresh, refresh);
        y += 28.0;

        let row_h = 32.0;
        let gap = 4.0;
        let visible = DashState::WORLDS_ORGANIZING_VISIBLE_ROWS;
        debug_assert_eq!(visible, MAIN_MY_WORLD_ROW_IDS.len());
        let max_scroll = state.room.worlds_rooms.len().saturating_sub(visible);
        let start = state.room.worlds_catalog_scroll.min(max_scroll);
        let shown = state.room.worlds_rooms.len().min(visible).max(1);
        let list_h = 8.0 + shown as f32 * (row_h + gap) + 4.0;
        let list = Rect::new(cx, y, content_w, list_h);
        view.push_rect(list, Color::rgba(0.10, 0.11, 0.14, 1.0));
        if state.room.worlds_rooms.is_empty() {
            view.push_label(
                Rect::new(cx + 12.0, y + 20.0, (content_w - 24.0).max(0.0), 40.0),
                "No owned worlds yet. Create one below, or Refresh after Hosting.",
                MUTED,
                1.1,
            );
        } else {
            for (vis_i, &id) in MAIN_MY_WORLD_ROW_IDS.iter().enumerate().take(visible) {
                let room_i = start + vis_i;
                let Some((room_id, visibility, _role, _owner)) =
                    state.room.worlds_rooms.get(room_i)
                else {
                    break;
                };
                let ry = y + 8.0 + vis_i as f32 * (row_h + gap);
                let r = Rect::new(cx + 8.0, ry, (content_w - 16.0).max(0.0), row_h);
                let selected = state.room.worlds_selected.as_deref() == Some(room_id.as_str());
                let base = if selected { ACCENT } else { BTN };
                view.push_rect(r, state.interact(id, base));
                view.push_label(
                    Rect::new(r.x + 8.0, r.y + 8.0, (r.w - 16.0).max(0.0), 16.0),
                    format!("{room_id} - {visibility}"),
                    TEXT,
                    1.0,
                );
                view.register_hit(id, r);
            }
            if max_scroll > 0 {
                view.push_label(
                    Rect::new(
                        cx + 12.0,
                        y + list_h - 18.0,
                        (content_w - 24.0).max(0.0),
                        14.0,
                    ),
                    format!(
                        "{}-{} / {} (row scroll)",
                        start + 1,
                        (start + visible).min(state.room.worlds_rooms.len()),
                        state.room.worlds_rooms.len()
                    ),
                    MUTED,
                    0.9,
                );
            }
        }
        y += list_h + 8.0;

        let host = Rect::new(cx, y, content_w.min(280.0), 36.0);
        // tuple: (room_id, visibility, role_hint, owner_sub)
        let host_enabled = state.room.worlds_selected.as_ref().is_some_and(|sel| {
            state
                .room
                .worlds_rooms
                .iter()
                .any(|(id, _, role, _)| id == sel && role == "owner")
        });
        let host_c = if host_enabled { ACCENT } else { BTN };
        view.push_rect(host, state.interact(WidgetId::WorldsHostRoom, host_c));
        view.push_label(
            Rect::new(host.x + 12.0, host.y + 10.0, host.w - 24.0, 16.0),
            "Host this room",
            TEXT,
            1.3,
        );
        if host_enabled {
            view.register_hit(WidgetId::WorldsHostRoom, host);
        }
        y += 48.0;

        let create = Rect::new(cx, y, content_w.min(320.0), 44.0);
        view.push_rect(create, state.interact(WidgetId::MainHubCreateWorld, ACCENT));
        view.push_label(
            Rect::new(create.x + 14.0, create.y + 8.0, create.w - 28.0, 16.0),
            "Create new world",
            TEXT,
            1.4,
        );
        view.push_label(
            Rect::new(create.x + 14.0, create.y + 26.0, create.w - 28.0, 14.0),
            "Grid space and templates",
            MUTED,
            1.0,
        );
        view.register_hit(WidgetId::MainHubCreateWorld, create);
    });

    // Resonite-style scrollbar (outside content clip so the thumb stays visible).
    if let Some(bar) = bar {
        let track_base = Color::rgba(0.22, 0.24, 0.28, 1.0);
        let thumb_base = Color::rgba(0.88, 0.90, 0.92, 1.0);
        let pill = |r: Rect| {
            let radius = 0.5 * r.w.min(r.h);
            crate::spatial_lens::prim::rounded_box_payload(radius, 0.0, 0.0)
        };
        view.push_rect_styled(
            bar.track,
            state.interact(WidgetId::OrganizingScrollTrack, track_base),
            Some(pill(bar.track)),
            None,
        );
        view.register_hit(WidgetId::OrganizingScrollTrack, bar.track);
        view.push_rect_styled(
            bar.thumb,
            state.interact(WidgetId::OrganizingScrollThumb, thumb_base),
            Some(pill(bar.thumb)),
            None,
        );
        view.register_hit(WidgetId::OrganizingScrollThumb, bar.thumb);
    }
}
