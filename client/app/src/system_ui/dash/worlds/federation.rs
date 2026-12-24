//! Onboarding Step1 Browse federation stub view.

use super::super::*;
use super::step1::step1_widget_key;
use crate::prefs::operator::GatewayLocale;

pub(crate) fn build_federation_stub_view(out: &mut AdaptedLayout, state: &DashState) {
    use crate::system_ui::paint::{append_adapted_layout, AdaptedViewBuilder};
    use crate::system_ui::ui_bridge::{
        adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
    };
    use alchemy_ui_core::{
        ButtonVariant, NodeKey, PanelSize, TextColor, TextSize, UiBuilder, UiFrame,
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

    let locale = state.locale;
    let stepper_labels = gateway_i18n::step1_stepper_labels(locale);
    let mut frame = UiFrame::new(state.theme());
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
                                for (i, (label, active)) in [
                                    (stepper_labels[0], true),
                                    (stepper_labels[1], false),
                                    (stepper_labels[2], false),
                                ]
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
                        ui.button_ex(locale_k, locale.button_label(), ButtonVariant::Neutral);
                    });
                ui.text(NodeKey::new(10), gateway_i18n::federation_kicker(locale))
                    .size(TextSize::Sm)
                    .color(TextColor::Muted)
                    .show();
                ui.text(NodeKey::new(11), gateway_i18n::federation_heading(locale))
                    .size(TextSize::Xl)
                    .color(TextColor::Content)
                    .show();
                ui.text(NodeKey::new(12), gateway_i18n::federation_body(locale))
                    .size(TextSize::Base)
                    .color(TextColor::Muted)
                    .show();
                let back_k = step1_widget_key(WidgetId::FederationStubBack);
                map.bind(back_k, WidgetId::FederationStubBack);
                ui.button_ex(
                    back_k,
                    gateway_i18n::step1_back(locale),
                    ButtonVariant::Neutral,
                );
            });
    }
    apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
    let mut body_layout = AdaptedLayout::default();
    adapted_from_ui_frame(&frame, &map, &mut body_layout);
    offset_adapted_layout(&mut body_layout, body.x, body.y);
    append_adapted_layout(out, &body_layout);
}

/// MainHub Participation: federated exhibit rows (up to 4 visible, s-1115).
pub(crate) const MAIN_HUB_FED_ROW_IDS: [WidgetId; 4] = [
    WidgetId::MainHubFedRow0,
    WidgetId::MainHubFedRow1,
    WidgetId::MainHubFedRow2,
    WidgetId::MainHubFedRow3,
];

/// Reserved height for the "交流先（外部案内）" section when exhibits are present.
pub(crate) const FED_SECTION_H: f32 = 120.0;
pub(crate) const FED_SECTION_GAP: f32 = 10.0;

/// Total vertical reserve consumed by the MainHub federated exhibits section (0 when empty).
pub(crate) fn federated_section_reserve_h(state: &DashState) -> f32 {
    if state.room.federated_exhibits.is_empty() {
        0.0
    } else {
        FED_SECTION_H + FED_SECTION_GAP
    }
}
const FED_ROW_H: f32 = 22.0;
const FED_ROW_GAP: f32 = 3.0;

/// Paint the visually separated "交流先（外部案内）" section on MainHub Participation (s-1115).
///
/// Guarantees:
/// - Visually separated from the local public room catalog (distinct border/tint + header).
/// - Displays only the sanitized `operator_name` and `title` from `state.room.federated_exhibits`.
/// - Clicking a row opens the confirmation modal (`federation_visit_confirm`), never switching
///   connections immediately.
pub(crate) fn paint_main_hub_federation_section(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    rect: Rect,
) {
    // Distinct warm-slate tint + accent bar so external exhibits cannot be mistaken for local rooms.
    view.push_rect(rect, Color::rgba(0.11, 0.13, 0.17, 1.0));
    view.push_rect(
        Rect::new(rect.x, rect.y, 4.0, rect.h),
        Color::rgba(0.32, 0.62, 0.88, 1.0),
    );

    let inner_x = rect.x + 12.0;
    let inner_w = (rect.w - 20.0).max(40.0);
    let heading = match state.locale {
        GatewayLocale::Ja => "交流先（外部案内）",
        GatewayLocale::En => "Partner Exhibits (External)",
    };
    view.push_label(
        Rect::new(inner_x, rect.y + 6.0, inner_w, 16.0),
        heading,
        Color::rgba(0.58, 0.80, 0.98, 1.0),
        1.05,
    );

    let rows_y = rect.y + 26.0;
    for (idx, &wid) in MAIN_HUB_FED_ROW_IDS.iter().enumerate() {
        let Some(exhibit) = state.room.federated_exhibits.get(idx) else {
            break;
        };
        let ry = rows_y + idx as f32 * (FED_ROW_H + FED_ROW_GAP);
        if ry + FED_ROW_H > rect.y + rect.h - 2.0 {
            break;
        }
        let row_rect = Rect::new(inner_x, ry, inner_w, FED_ROW_H);
        let row_bg = Color::rgba(0.15, 0.18, 0.24, 1.0);
        view.push_rect(row_rect, state.interact(wid, row_bg));
        let label = format!("[{}] {}", exhibit.operator_name, exhibit.title);
        view.push_label(
            Rect::new(
                row_rect.x + 8.0,
                row_rect.y + 3.0,
                (row_rect.w - 16.0).max(20.0),
                16.0,
            ),
            label,
            TEXT,
            0.95,
        );
        view.register_hit(wid, row_rect);
    }
}

/// Paint the "ここから先は相手の運営です" confirmation modal over MainHub (s-1115).
pub(crate) fn paint_federation_visit_modal(
    view: &mut PageViewBuilder<'_>,
    state: &DashState,
    bounds: Rect,
    exhibit: &crate::api::federation::FederatedExhibit,
) {
    // Full-bounds backdrop blocks clicks behind the confirmation card.
    view.push_rect(bounds, Color::rgba(0.02, 0.03, 0.05, 0.78));
    view.register_hit(WidgetId::FederationVisitBlocker, bounds);

    let card_w = (bounds.w - 48.0).clamp(280.0, 460.0);
    let card_h = 228.0_f32.min((bounds.h - 32.0).max(180.0));
    let card = Rect::new(
        bounds.x + (bounds.w - card_w) * 0.5,
        bounds.y + (bounds.h - card_h) * 0.5,
        card_w,
        card_h,
    );
    view.push_rect(card, Color::rgba(0.12, 0.14, 0.18, 1.0));
    view.push_rect(
        Rect::new(card.x, card.y, card.w, 4.0),
        Color::rgba(0.32, 0.62, 0.88, 1.0),
    );

    let pad = 16.0;
    let cw = (card.w - pad * 2.0).max(80.0);
    let cx = card.x + pad;
    let mut y = card.y + 16.0;

    let (title_text, notice_line1, notice_line2, confirm_label, cancel_label) = match state.locale {
        GatewayLocale::Ja => (
            "ここから先は相手の運営です",
            "現在の運営のアカウントやトークンは送信されません。",
            "接続先を切り替えて相手の運営でサインインします。",
            "接続先を切り替える",
            "キャンセル",
        ),
        GatewayLocale::En => (
            "You are leaving for another operator",
            "Your current account tokens will NOT be sent.",
            "Switch connection and sign in with that operator.",
            "Switch operator",
            "Cancel",
        ),
    };

    let (op_prefix, ep_prefix) = match state.locale {
        GatewayLocale::Ja => ("運営", "接続先"),
        GatewayLocale::En => ("Operator", "Endpoint"),
    };
    view.push_label(Rect::new(cx, y, cw, 20.0), title_text, TEXT, 1.25);
    y += 28.0;
    view.push_label(
        Rect::new(cx, y, cw, 18.0),
        format!(
            "{op_prefix}: {}  /  {}",
            exhibit.operator_name, exhibit.title
        ),
        Color::rgba(0.58, 0.80, 0.98, 1.0),
        1.0,
    );
    y += 24.0;
    view.push_label(
        Rect::new(cx, y, cw, 18.0),
        format!("{ep_prefix}: {}", exhibit.entry_endpoint),
        MUTED,
        0.95,
    );
    y += 26.0;
    view.push_label(Rect::new(cx, y, cw, 16.0), notice_line1, MUTED, 0.9);
    y += 18.0;
    view.push_label(Rect::new(cx, y, cw, 16.0), notice_line2, MUTED, 0.9);

    let btn_h = 34.0;
    let btn_gap = 12.0;
    let btn_w = ((cw - btn_gap) * 0.5).max(100.0);
    let btn_y = (card.y + card.h - btn_h - 16.0).max(y + 18.0);
    let cancel_rect = Rect::new(cx, btn_y, btn_w, btn_h);
    let confirm_rect = Rect::new(cx + btn_w + btn_gap, btn_y, btn_w, btn_h);

    view.push_rect(
        cancel_rect,
        state.interact(WidgetId::FederationVisitCancel, BTN),
    );
    view.push_label(
        Rect::new(
            cancel_rect.x + 10.0,
            cancel_rect.y + 8.0,
            btn_w - 20.0,
            16.0,
        ),
        cancel_label,
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::FederationVisitCancel, cancel_rect);

    view.push_rect(
        confirm_rect,
        state.interact(WidgetId::FederationVisitConfirm, ACCENT),
    );
    view.push_label(
        Rect::new(
            confirm_rect.x + 10.0,
            confirm_rect.y + 8.0,
            btn_w - 20.0,
            16.0,
        ),
        confirm_label,
        TEXT,
        1.0,
    );
    view.register_hit(WidgetId::FederationVisitConfirm, confirm_rect);
}
