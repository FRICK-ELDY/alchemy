//! Onboarding Step1 Browse federation stub view.

use super::super::*;
use super::step1::step1_widget_key;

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

    let locale = state.locale;
    let stepper_labels = gateway_i18n::step1_stepper_labels(locale);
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
