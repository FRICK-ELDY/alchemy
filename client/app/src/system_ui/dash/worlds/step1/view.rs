//! Paint and hit construction for the responsive Step1 connection picker (s-977).

use super::super::super::*;
use super::layout::{
    step1_is_narrow, step1_recent_slot_base, step1_scroll_list_width, step1_scroll_viewport_rect,
    truncate_display_text, STEP1_HEADER_H, STEP1_RECENT_WINDOW_SLOTS,
};
use super::sections::{paint_direct_section, paint_preset_row, paint_recent_row};
use crate::system_ui::dash::metrics::settings_scrollbar_geom;

fn recent_connect_id(slot: usize) -> Option<WidgetId> {
    match slot {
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

fn recent_delete_id(slot: usize) -> Option<WidgetId> {
    match slot {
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

/// Build the Step1 onboarding view (Welcome on first run, responsive scrollable picker otherwise).
pub(crate) fn build_step1_operator_view(out: &mut AdaptedLayout, state: &DashState) {
    if state.step1_shows_welcome() {
        super::super::welcome::build_step1_welcome_view(out, state);
        return;
    }

    use crate::system_ui::paint::{append_adapted_layout, AdaptedViewBuilder};

    let shell = step1_float_shell_rect(state);
    let body = step1_content_rect(shell);
    let viewport = step1_scroll_viewport_rect(state);
    let header_h = (viewport.y - body.y).max(0.0);
    let (list_w, content_h) = step1_scroll_list_width(state);
    let max_scroll = (content_h - viewport.h).max(0.0);
    let scroll = state.step1_scroll.clamp(0.0, max_scroll);

    // Outer floating glass board (x0135).
    {
        let mut shell_layout = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut shell_layout);
            view.push_shell(shell, BG);
        }
        *out = shell_layout;
    }

    // 1. Fixed header (brand, wide stepper, locale, title/Back, subtitle or cleartext warning).
    let header_layout = build_header_layout(state, body, header_h);
    append_adapted_layout(out, &header_layout);

    // 2. Scrollable picker body (mismatch banner, preset, recent profiles, progressive Direct).
    let scroll_layout = build_scroll_body_layout(state, viewport, list_w, content_h, scroll);
    append_adapted_layout(out, &scroll_layout);

    // 3. Resonite-style scrollbar when content overflows the viewport.
    if let Some(bar) = settings_scrollbar_geom(viewport, content_h, scroll) {
        let mut bar_layout = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut bar_layout);
            let track_base = Color::rgba(0.22, 0.24, 0.28, 1.0);
            let thumb_base = Color::rgba(0.88, 0.90, 0.92, 1.0);
            let pill = |r: Rect| {
                let radius = 0.5 * r.w.min(r.h);
                crate::spatial_lens::prim::rounded_box_payload(radius, 0.0, 0.0)
            };
            view.push_rect_styled(
                bar.track,
                state.interact(WidgetId::Step1ScrollTrack, track_base),
                Some(pill(bar.track)),
                None,
            );
            view.register_hit(WidgetId::Step1ScrollTrack, bar.track);
            view.push_rect_styled(
                bar.thumb,
                state.interact(WidgetId::Step1ScrollThumb, thumb_base),
                Some(pill(bar.thumb)),
                None,
            );
            view.register_hit(WidgetId::Step1ScrollThumb, bar.thumb);
        }
        append_adapted_layout(out, &bar_layout);
    }
}

fn build_header_layout(state: &DashState, body: Rect, header_h: f32) -> AdaptedLayout {
    use crate::system_ui::ui_bridge::{
        adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
    };
    use alchemy_ui_core::{
        ButtonVariant, NodeKey, PanelSize, TextColor, TextSize, Theme, UiBuilder, UiFrame,
    };
    use alchemy_ui_text::DefaultShaper;

    let locale = state.locale;
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = DefaultShaper::default();
    let mut map = NodeWidgetMap::new();
    let panel = PanelSize::new(body.w, header_h.max(STEP1_HEADER_H));
    let show_stepper = body.w >= 620.0;
    let stepper_labels = gateway_i18n::step1_stepper_labels(locale);

    {
        let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
        ui.column(NodeKey::new(1))
            .gap(2)
            .px(0)
            .py(0)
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
                        if show_stepper {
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
                        }
                        let locale_k = step1_widget_key(WidgetId::Step1LocaleToggle);
                        map.bind(locale_k, WidgetId::Step1LocaleToggle);
                        ui.button_ex(locale_k, locale.button_label(), ButtonVariant::Neutral);
                    });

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
                                ui.text(NodeKey::new(10), gateway_i18n::step1_title(locale))
                                    .size(if body.w < 500.0 {
                                        TextSize::Lg
                                    } else {
                                        TextSize::Xl
                                    })
                                    .color(TextColor::Content)
                                    .show();
                                if state.step1_can_return_to_welcome() {
                                    let back_k = step1_widget_key(WidgetId::Step1Back);
                                    map.bind(back_k, WidgetId::Step1Back);
                                    ui.button_ex(
                                        back_k,
                                        gateway_i18n::step1_back(locale),
                                        ButtonVariant::Neutral,
                                    );
                                }
                            });
                        let (hint, hint_color) = match state.cleartext_remote_warning() {
                            Some(warning) => (warning, TextColor::Danger),
                            None if !state.connection.home_status.is_empty()
                                && state.connection.home_status
                                    != "Sign in to create or join a world" =>
                            {
                                (
                                    gateway_i18n::localize_known_status(
                                        locale,
                                        &state.connection.home_status,
                                    ),
                                    TextColor::Muted,
                                )
                            }
                            None => (gateway_i18n::step1_default_hint(locale), TextColor::Muted),
                        };
                        ui.text(NodeKey::new(11), hint)
                            .size(TextSize::Sm)
                            .color(hint_color)
                            .show();
                    });
            });
    }

    apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
    let mut layout = AdaptedLayout::default();
    adapted_from_ui_frame(&frame, &map, &mut layout);
    let clip_r = Rect::new(body.x, body.y, body.w, header_h);
    offset_adapted_layout(&mut layout, body.x, body.y);
    clip_adapted_layout(&mut layout, clip_r);
    layout
}

fn build_scroll_body_layout(
    state: &DashState,
    viewport: Rect,
    list_w: f32,
    content_h: f32,
    scroll: f32,
) -> AdaptedLayout {
    use crate::system_ui::ui_bridge::{
        adapted_from_ui_frame, apply_host_interaction, offset_adapted_layout, NodeWidgetMap,
    };
    use alchemy_ui_core::{
        ButtonVariant, NodeKey, PanelSize, TextColor, TextSize, Theme, UiBuilder, UiFrame,
    };
    use alchemy_ui_text::DefaultShaper;

    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = DefaultShaper::default();
    let mut map = NodeWidgetMap::new();
    let panel = PanelSize::new(list_w, content_h.max(viewport.h));
    let narrow = step1_is_narrow(list_w);
    let slot_base = step1_recent_slot_base(state);

    {
        let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
        ui.column(NodeKey::new(100))
            .gap(2)
            .px(0)
            .py(0)
            .w_full()
            .show(|ui| {
                // 1. Post-hoc operator_id mismatch banner & explicit reset button (s-965).
                let locale = state.locale;
                if let crate::api::auth::AffiliationState::OperatorMismatch {
                    endpoint,
                    expected_operator_id,
                    observed_operator_id,
                    ..
                } = &state.connection.home_affiliation
                {
                    let reset_k = step1_widget_key(WidgetId::OperatorMismatchReset);
                    map.bind(reset_k, WidgetId::OperatorMismatchReset);
                    let max_chars = ((list_w - 32.0) / 7.0).max(24.0) as usize;
                    let raw_detail = format!(
                        "{} ({endpoint}: {expected_operator_id} != {observed_operator_id})",
                        gateway_i18n::operator_mismatch_label(locale)
                    );
                    let detail = truncate_display_text(&raw_detail, max_chars);
                    ui.column(NodeKey::new(114))
                        .px(0)
                        .py(0)
                        .w_full()
                        .h(super::layout::mismatch_card_height())
                        .show(|ui| {
                            ui.card_ex(NodeKey::new(115), false, |ui| {
                                ui.text(NodeKey::new(116), &detail)
                                    .size(TextSize::Sm)
                                    .color(TextColor::Danger)
                                    .show();
                                ui.button_ex(
                                    reset_k,
                                    gateway_i18n::operator_mismatch_reset(locale),
                                    ButtonVariant::Neutral,
                                );
                            });
                        });
                }

                // 1b. Active connection-status & s-966 operator-verification card (s-993).
                super::status::paint_connection_status_banner(ui, &mut map, state, list_w);

                // 2. Preset connection (FRICK public).
                ui.column(NodeKey::new(129))
                    .gap(1)
                    .px(0)
                    .py(0)
                    .w_full()
                    .show(|ui| {
                        ui.section_label(
                            NodeKey::new(130),
                            gateway_i18n::step1_section_connections(locale),
                        );
                        let frick_selected = state.connection.operator == OperatorKind::Official;
                        paint_preset_row(ui, &mut map, state, narrow, frick_selected);
                    });

                // 3. Saved recent profiles (all scrollable, windowed 8 WidgetId slots).
                if !state.connection.connection_profiles.is_empty() {
                    ui.column(NodeKey::new(139))
                        .gap(2)
                        .px(0)
                        .py(0)
                        .w_full()
                        .show(|ui| {
                            ui.section_label(
                                NodeKey::new(140),
                                gateway_i18n::step1_section_recent(locale),
                            );
                            for (i, profile) in
                                state.connection.connection_profiles.iter().enumerate()
                            {
                                let slot = i
                                    .checked_sub(slot_base)
                                    .filter(|s| *s < STEP1_RECENT_WINDOW_SLOTS);
                                let connect_id = slot.and_then(recent_connect_id);
                                let delete_id = slot.and_then(recent_delete_id);
                                let selected = state.connection.operator == OperatorKind::Custom
                                    && state.connection.custom_auth_url == profile.auth_url
                                    && state.connection.custom_world_url == profile.world_url
                                    && state.connection.custom_assets_url == profile.assets_url
                                    && state.connection.custom_zenoh_connect
                                        == profile.zenoh_connect;
                                paint_recent_row(
                                    ui, &mut map, state, i, list_w, narrow, profile, selected,
                                    connect_id, delete_id,
                                );
                            }
                        });
                }

                // 4. Direct connect (progressive disclosure: collapsed by default so dev address
                //    `127.0.0.1` is not shown as primary until expanded).
                paint_direct_section(ui, &mut map, state, list_w, narrow);
            });
    }

    apply_host_interaction(&mut frame, &map, state.hover, state.pressed);
    let mut layout = AdaptedLayout::default();
    adapted_from_ui_frame(&frame, &map, &mut layout);
    offset_adapted_layout(&mut layout, viewport.x, viewport.y - scroll);
    clip_adapted_layout(&mut layout, viewport);
    layout
}

/// Clip all paint metadata and hit rects to `clip_r`.
///
/// For partially clipped hits that survive inside `clip_r`, emits an invisible zero-alpha rect
/// matching the clipped hit so `hit == paint` remains valid at every scroll offset.
fn clip_adapted_layout(layout: &mut AdaptedLayout, clip_r: Rect) {
    let clip_arr = [clip_r.x, clip_r.y, clip_r.w, clip_r.h];
    for m in &mut layout.meta {
        let clipped = match m.clip {
            Some(c) => Rect::new(c[0], c[1], c[2], c[3])
                .intersect(clip_r)
                .unwrap_or(Rect::new(clip_r.x, clip_r.y, 0.0, 0.0)),
            None => clip_r,
        };
        m.clip = Some([clipped.x, clipped.y, clipped.w, clipped.h]);
    }

    let mut clipped_pads: Vec<[f32; 4]> = Vec::new();
    layout.hits.retain_mut(|h| {
        let orig = Rect::new(h.rect[0], h.rect[1], h.rect[2], h.rect[3]);
        let Some(inter) = orig.intersect(clip_r) else {
            return false;
        };
        if inter.w <= 1.0 || inter.h <= 1.0 {
            return false;
        }
        let next = [inter.x, inter.y, inter.w, inter.h];
        if next != h.rect {
            h.rect = next;
            clipped_pads.push(next);
        }
        true
    });

    for rect in clipped_pads {
        let start = layout.paint.prims.len() as u32;
        let key = alchemy_ui_core::NodeKey::new(0x7fff_0000 | start);
        layout.paint.prims.push(alchemy_ui_core::PaintPrim {
            key,
            kind: alchemy_ui_core::PaintKind::Rect,
            rect,
            color: alchemy_ui_core::Color::new(0.0, 0.0, 0.0, 0.0),
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: alchemy_ui_core::Color::new(0.0, 0.0, 0.0, 0.0),
        });
        layout.paint.extras.push(alchemy_ui_core::PaintExtra::None);
        layout.paint.ranges.push(alchemy_ui_core::PrimRange {
            key,
            start,
            count: 1,
        });
        layout.meta.push(crate::system_ui::paint::DrawMeta {
            clip: Some(clip_arr),
            ..Default::default()
        });
    }
}

pub(in crate::system_ui::dash::worlds) fn step1_widget_key(
    id: WidgetId,
) -> alchemy_ui_core::NodeKey {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    alchemy_ui_core::NodeKey::new((h.finish() as u32) | 1)
}
