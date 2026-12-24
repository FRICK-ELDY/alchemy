//! Section builders for the Step1 connection picker scroll body (preset, recent rows, Direct connect).

use super::super::super::*;
use super::layout::truncate_display_text;
use super::view::step1_widget_key;

pub(super) fn paint_preset_row(
    ui: &mut alchemy_ui_core::UiBuilder<'_>,
    map: &mut crate::system_ui::ui_bridge::NodeWidgetMap,
    state: &DashState,
    narrow: bool,
    selected: bool,
) {
    use alchemy_ui_core::{ButtonVariant, ListRowSpec, NodeKey, TextColor, TextSize};

    let locale = state.locale;
    let connect_k = step1_widget_key(WidgetId::OperatorOfficial);
    map.bind(connect_k, WidgetId::OperatorOfficial);
    let connect_label = gateway_i18n::step1_connect(locale);
    let official_ep = crate::prefs::operator::Endpoints::official();
    let status = if selected {
        super::status::chip_for_endpoints(
            state,
            &official_ep.auth_url,
            &official_ep.world_url,
            &official_ep.assets_url,
        )
    } else {
        None
    };

    if !narrow {
        // s-993: use `list_row_ex` with separated status chip for the selected preset only.
        // `meta` stays `None` (online/friend counts are never fabricated or exposed here).
        ui.list_row_ex(
            NodeKey::new(131),
            ListRowSpec {
                icon: "server",
                title: FRICK_PUBLIC_DISPLAY_NAME,
                subtitle: FRICK_PUBLIC_DISPLAY_HOST,
                selected,
                status,
                meta: None,
            },
            |ui| {
                ui.button_ex(connect_k, connect_label, ButtonVariant::Primary);
            },
        );
        return;
    }

    let card_h = if status.is_some() { 102.0 } else { 80.0 };
    ui.card_ex(NodeKey::new(131), selected, |ui| {
        ui.column(NodeKey::new(132))
            .gap(2)
            .px(0)
            .py(0)
            .w_full()
            .h(card_h)
            .justify_between()
            .show(|ui| {
                ui.column(NodeKey::new(136))
                    .gap(1)
                    .px(0)
                    .py(0)
                    .w_full()
                    .show(|ui| {
                        ui.text(NodeKey::new(133), FRICK_PUBLIC_DISPLAY_NAME)
                            .size(TextSize::Base)
                            .color(TextColor::Content)
                            .show();
                        ui.text(NodeKey::new(134), FRICK_PUBLIC_DISPLAY_HOST)
                            .size(TextSize::Xs)
                            .color(TextColor::Muted)
                            .show();
                        if let Some((chip_text, chip_kind)) = status {
                            ui.status_chip(NodeKey::new(137), chip_text, chip_kind);
                        }
                    });
                ui.row(NodeKey::new(135))
                    .gap(2)
                    .px(0)
                    .py(0)
                    .items_center()
                    .w_full()
                    .justify(alchemy_ui_core::Justify::End)
                    .show(|ui| {
                        ui.button_ex(connect_k, connect_label, ButtonVariant::Primary);
                    });
            });
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_recent_row(
    ui: &mut alchemy_ui_core::UiBuilder<'_>,
    map: &mut crate::system_ui::ui_bridge::NodeWidgetMap,
    state: &DashState,
    index: usize,
    list_w: f32,
    narrow: bool,
    profile: &crate::prefs::operator::ConnectionProfile,
    selected: bool,
    connect_id: Option<WidgetId>,
    delete_id: Option<WidgetId>,
) {
    use alchemy_ui_core::{ButtonVariant, NodeKey, TextColor, TextSize};

    let locale = state.locale;
    let base_key = 500 + (index as u32) * 16;
    let delete_label = gateway_i18n::step1_delete(locale);
    let connect_label = gateway_i18n::step1_connect(locale);
    // Only the actively selected recent profile may display a status chip; non-selected
    // history rows are never polled automatically (s-993).
    let status = if selected {
        super::status::chip_for_endpoints(
            state,
            &profile.auth_url,
            &profile.world_url,
            &profile.assets_url,
        )
    } else {
        None
    };
    let text_avail = if narrow {
        (list_w - 28.0).max(80.0)
    } else {
        // Reserve generous space for Delete + 20dp gap + Connect so long hostnames never collide.
        (list_w - 260.0).max(120.0)
    };
    let name_chars = (text_avail / 9.0).max(12.0) as usize;
    let url_chars = (text_avail / 7.0).max(16.0) as usize;
    let display_name = truncate_display_text(&profile.display_name, name_chars);
    let auth_url = truncate_display_text(&profile.auth_url, url_chars);

    let dk = delete_id.map(|id| {
        let k = step1_widget_key(id);
        map.bind(k, id);
        k
    });
    let ck = connect_id.map(|id| {
        let k = step1_widget_key(id);
        map.bind(k, id);
        k
    });

    ui.card_ex(NodeKey::new(base_key), selected, |ui| {
        if narrow {
            let narrow_h = if status.is_some() { 106.0 } else { 84.0 };
            ui.column(NodeKey::new(base_key + 1))
                .gap(2)
                .px(0)
                .py(0)
                .w_full()
                .h(narrow_h)
                .justify_between()
                .show(|ui| {
                    ui.column(NodeKey::new(base_key + 8))
                        .gap(1)
                        .px(0)
                        .py(0)
                        .w_full()
                        .show(|ui| {
                            ui.text(NodeKey::new(base_key + 2), &display_name)
                                .size(TextSize::Base)
                                .color(TextColor::Content)
                                .show();
                            ui.text(NodeKey::new(base_key + 3), &auth_url)
                                .size(TextSize::Xs)
                                .color(TextColor::Muted)
                                .show();
                            if let Some((chip_text, chip_kind)) = status {
                                ui.status_chip(NodeKey::new(base_key + 9), chip_text, chip_kind);
                            }
                        });
                    // Narrow: Delete on far left, Connect on far right to prevent accidental triggers.
                    ui.row(NodeKey::new(base_key + 4))
                        .gap(4)
                        .px(0)
                        .py(0)
                        .items_center()
                        .w_full()
                        .justify_between()
                        .show(|ui| {
                            let del_key = dk.unwrap_or_else(|| NodeKey::new(base_key + 5));
                            let conn_key = ck.unwrap_or_else(|| NodeKey::new(base_key + 6));
                            ui.button_ex(del_key, delete_label, ButtonVariant::Neutral);
                            ui.button_ex(conn_key, connect_label, ButtonVariant::Primary);
                        });
                });
        } else {
            let wide_h = if status.is_some() { 68.0 } else { 48.0 };
            ui.row(NodeKey::new(base_key + 1))
                .gap(3)
                .px(0)
                .py(0)
                .items_center()
                .w_full()
                .h(wide_h)
                .justify_between()
                .show(|ui| {
                    ui.column(NodeKey::new(base_key + 2))
                        .gap(1)
                        .px(0)
                        .py(0)
                        .show(|ui| {
                            ui.text(NodeKey::new(base_key + 3), &display_name)
                                .size(TextSize::Base)
                                .color(TextColor::Content)
                                .show();
                            ui.text(NodeKey::new(base_key + 4), &auth_url)
                                .size(TextSize::Xs)
                                .color(TextColor::Muted)
                                .show();
                            if let Some((chip_text, chip_kind)) = status {
                                ui.status_chip(NodeKey::new(base_key + 9), chip_text, chip_kind);
                            }
                        });
                    // Wide: wide gap (space[5] = 20dp) between Delete and Connect.
                    ui.row(NodeKey::new(base_key + 5))
                        .gap(5)
                        .px(0)
                        .py(0)
                        .items_center()
                        .show(|ui| {
                            let del_key = dk.unwrap_or_else(|| NodeKey::new(base_key + 6));
                            let conn_key = ck.unwrap_or_else(|| NodeKey::new(base_key + 7));
                            ui.button_ex(del_key, delete_label, ButtonVariant::Neutral);
                            ui.button_ex(conn_key, connect_label, ButtonVariant::Primary);
                        });
                });
        }
    });
}

pub(super) fn paint_direct_section(
    ui: &mut alchemy_ui_core::UiBuilder<'_>,
    map: &mut crate::system_ui::ui_bridge::NodeWidgetMap,
    state: &DashState,
    list_w: f32,
    narrow: bool,
) {
    use alchemy_ui_core::{
        ButtonVariant, FieldAction, FieldActionButton, FieldSize, NodeKey, TextColor, TextSize,
    };

    let locale = state.locale;
    let direct_open = state.connection.custom_direct_open;
    let direct_selected = direct_open && state.connection.operator == OperatorKind::Custom;
    let toggle_k = step1_widget_key(WidgetId::OperatorCustomToggle);
    map.bind(toggle_k, WidgetId::OperatorCustomToggle);
    let connect_label = gateway_i18n::step1_connect(locale);

    ui.card_ex(NodeKey::new(180), direct_selected, |ui| {
        ui.row(NodeKey::new(181))
            .gap(2)
            .px(0)
            .py(0)
            .items_center()
            .w_full()
            .justify_between()
            .show(|ui| {
                ui.text(NodeKey::new(182), gateway_i18n::step1_direct_title(locale))
                    .size(TextSize::Base)
                    .color(TextColor::Content)
                    .show();
                ui.button_ex(
                    toggle_k,
                    gateway_i18n::step1_direct_toggle(locale, direct_open),
                    ButtonVariant::Neutral,
                );
            });

        if !direct_open {
            return;
        }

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

        let host_k = step1_widget_key(WidgetId::OperatorCustomHost);
        map.bind(host_k, WidgetId::OperatorCustomHost);
        let connect_k = step1_widget_key(WidgetId::OperatorCustom);
        map.bind(connect_k, WidgetId::OperatorCustom);
        let adv_k = step1_widget_key(WidgetId::OperatorCustomAdvanced);
        map.bind(adv_k, WidgetId::OperatorCustomAdvanced);
        let adv_label =
            gateway_i18n::step1_advanced_toggle(locale, state.connection.custom_advanced_open);

        if narrow {
            let card_pad = ui.theme().space.get(2);
            let field_w = (list_w - card_pad * 2.0).max(120.0);
            ui.field_sized(
                host_k,
                &host_shown,
                focused,
                field_selected,
                Some("link"),
                FieldSize::exact(field_w, 36.0),
            );
            ui.row(NodeKey::new(185))
                .gap(2)
                .px(0)
                .py(0)
                .items_center()
                .w_full()
                .justify_between()
                .show(|ui| {
                    ui.button_ex(adv_k, adv_label, ButtonVariant::Ghost);
                    ui.button_ex(connect_k, connect_label, ButtonVariant::Primary);
                });
        } else {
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
                        label: connect_label,
                        variant: ButtonVariant::Primary,
                    },
                ],
            });
        }

        if state.connection.custom_advanced_open {
            paint_advanced_fields(ui, map, state, list_w, narrow);
        }
    });
}

fn paint_advanced_fields(
    ui: &mut alchemy_ui_core::UiBuilder<'_>,
    map: &mut crate::system_ui::ui_bridge::NodeWidgetMap,
    state: &DashState,
    list_w: f32,
    narrow: bool,
) {
    use alchemy_ui_core::{FieldSize, NodeKey, TextColor, TextSize};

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

    let card_pad = ui.theme().space.get(2);
    let label_w = 48.0_f32;
    let label_gap = ui.theme().space.get(1);
    let avail = (list_w - card_pad * 2.0).max(120.0);

    ui.column(NodeKey::new(199))
        .gap(1)
        .px(0)
        .py(0)
        .w_full()
        .show(|ui| {
            let cols = if narrow { 1 } else { 2 };
            let pair_gap = ui.theme().space.get(2);
            let col_w = if cols == 1 {
                avail
            } else {
                ((avail - pair_gap) * 0.5).max(80.0)
            };
            let field_w = (col_w - label_w - label_gap).max(56.0);

            for (row_i, chunk) in fields.chunks(cols).enumerate() {
                ui.row(NodeKey::new(200 + row_i as u32))
                    .gap(2)
                    .px(0)
                    .py(0)
                    .items_center()
                    .w_full()
                    .show(|ui| {
                        for (j, (field, value, placeholder)) in chunk.iter().enumerate() {
                            let i = row_i * cols + j;
                            let wid = field.widget_id();
                            let nk = step1_widget_key(wid);
                            map.bind(nk, wid);
                            let f_focus = state.connection.custom_endpoint_focus == Some(*field);
                            let selected = f_focus && state.connection.field_select_all;
                            let mut shown = value.to_string();
                            if f_focus && !state.connection.ime_preedit_paint.is_empty() {
                                shown.push_str(&state.connection.ime_preedit_paint);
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
                                    ui.text(NodeKey::new(220 + i as u32), field.label())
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
