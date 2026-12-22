//! Bridge: [`alchemy_ui_core::UiFrame`] PaintList → [`AdaptedLayout`] for GPU pack.
//!
//! Guarantees: geometry / color / label / icon / brand extras survive; hits map via
//! [`NodeWidgetMap`]. Non-guarantees: clip scopes (none from UiBuilder yet).

use std::collections::HashMap;

use alchemy_ui_core::{HitList, NodeKey, PaintExtra, PaintKind, PaintList, Theme, UiFrame};

use crate::spatial_lens::glass::{
    card_payload, card_selected_payload, control_payload, select_ring_border_packed, shell_payload,
};
use crate::spatial_lens::prim::rounded_box_payload;

use super::layout::WidgetId;
use super::paint::{AdaptedHit, AdaptedLayout, DrawMeta, LabelRun, LabelText};

/// Maps [`NodeKey`] written by UiBuilder to Dash [`WidgetId`] for hits / input.
#[derive(Clone, Debug, Default)]
pub struct NodeWidgetMap {
    by_key: HashMap<NodeKey, WidgetId>,
}

impl NodeWidgetMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stable key: WidgetId discriminant via Debug hash is avoided — bind with an
    /// explicit [`NodeKey`] the view chooses (usually `NodeKey::new(n)`).
    pub fn bind(&mut self, key: NodeKey, widget: WidgetId) {
        self.by_key.insert(key, widget);
    }

    pub fn widget(&self, key: NodeKey) -> Option<WidgetId> {
        self.by_key.get(&key).copied()
    }

    pub fn key_for(&self, widget: WidgetId) -> Option<NodeKey> {
        self.by_key
            .iter()
            .find(|(_, id)| **id == widget)
            .map(|(k, _)| *k)
    }
}

/// Convert a finished [`UiFrame`] paint/hit into host [`AdaptedLayout`].
pub fn adapted_from_ui_frame(frame: &UiFrame, key_map: &NodeWidgetMap, out: &mut AdaptedLayout) {
    adapted_from_paint(&frame.paint, &frame.hits, &frame.theme, key_map, out);
}

pub fn adapted_from_paint(
    paint: &PaintList,
    hits: &HitList,
    theme: &Theme,
    key_map: &NodeWidgetMap,
    out: &mut AdaptedLayout,
) {
    out.clear();
    debug_assert_eq!(
        paint.prims.len(),
        paint.extras.len(),
        "PaintList prims/extras length mismatch"
    );

    for (prim_idx, (prim, extra)) in paint.prims.iter().zip(&paint.extras).enumerate() {
        let start = out.paint.prims.len() as u32;
        let mut meta = DrawMeta::default();
        let mut color = prim.color;
        let radius = prim.radius_dp;
        let border = prim.border_dp;
        let mut rounded_payload = None;
        let mut border_rgba = None;
        let default_outline = theme.colors.outline.packed();
        let explicit_border = paint
            .border_color(prim_idx)
            .map(alchemy_ui_core::Color::packed);

        match prim.kind {
            PaintKind::Rect => {
                match extra {
                    PaintExtra::BrandMark => {
                        meta.brand_mark = true;
                        color = theme.colors.text;
                    }
                    _ => {
                        // Heuristic: shell / card / control from radius tokens.
                        if (radius - theme.shell.radius).abs() < 0.1 {
                            rounded_payload = Some(shell_payload(false));
                            border_rgba = Some(explicit_border.unwrap_or(default_outline));
                        } else if (radius - theme.shell.card_radius).abs() < 0.1 {
                            if border + 0.1 >= theme.border_2_dp {
                                rounded_payload = Some(card_selected_payload());
                                border_rgba =
                                    Some(explicit_border.unwrap_or_else(select_ring_border_packed));
                            } else {
                                rounded_payload = Some(card_payload());
                                border_rgba = Some(explicit_border.unwrap_or(default_outline));
                            }
                        } else if (radius - theme.shell.control_radius).abs() < 0.1
                            || radius > 0.0
                            || border > 0.0
                        {
                            if let Some(focus_rgba) = explicit_border {
                                rounded_payload = Some(rounded_box_payload(radius, border, 0.0));
                                border_rgba = Some(focus_rgba);
                            } else {
                                rounded_payload = Some(control_payload());
                                border_rgba = Some(default_outline);
                            }
                        }
                    }
                }
                meta.rounded_payload = rounded_payload;
                meta.border_rgba = border_rgba;
                out.paint.prims.push(alchemy_ui_core::PaintPrim {
                    key: prim.key,
                    kind: PaintKind::Rect,
                    rect: prim.rect,
                    color,
                    radius_dp: radius,
                    border_dp: border,
                    interactive_control: prim.interactive_control,
                    base_color: prim.base_color,
                });
                // AdaptedLayout still uses core PaintList without host extras vector —
                // extras live in meta only. Ensure paint.extras stays aligned if present.
                if out.paint.extras.len() < out.paint.prims.len() {
                    out.paint.extras.push(PaintExtra::None);
                }
                out.meta.push(meta);
            }
            PaintKind::GlyphRun => {
                match extra {
                    PaintExtra::Label(label) => {
                        // pack_paint_to_gpu: size_px = 12.0 * scale
                        let scale = (label.size_dp / 12.0).max(0.5);
                        meta.label = Some(LabelRun {
                            text: LabelText::Owned(label.text.clone()),
                            scale,
                        });
                    }
                    PaintExtra::Icon(icon) => {
                        meta.icon = Some(icon.name);
                    }
                    _ => {}
                }
                out.paint.prims.push(alchemy_ui_core::PaintPrim {
                    key: prim.key,
                    kind: PaintKind::GlyphRun,
                    rect: prim.rect,
                    color,
                    radius_dp: 0.0,
                    border_dp: 0.0,
                    interactive_control: false,
                    base_color: color,
                });
                if out.paint.extras.len() < out.paint.prims.len() {
                    out.paint.extras.push(extra.clone());
                }
                out.meta.push(meta);
            }
            PaintKind::DirectNumber => {
                // Not emitted by chrome/Step1 UiBuilder path yet.
                out.paint.prims.push(prim.clone());
                if out.paint.extras.len() < out.paint.prims.len() {
                    out.paint.extras.push(PaintExtra::None);
                }
                out.meta.push(meta);
            }
        }
        out.paint.ranges.push(alchemy_ui_core::PrimRange {
            key: prim.key,
            start,
            count: 1,
        });
    }

    for h in &hits.rects {
        let Some(widget) = key_map.widget(h.key) else {
            continue;
        };
        out.hits.push(AdaptedHit {
            widget,
            rect: h.rect,
        });
    }
}

/// Translate all paint / hit / clip rects by `(dx, dy)` (canvas space).
pub fn offset_adapted_layout(layout: &mut AdaptedLayout, dx: f32, dy: f32) {
    for p in &mut layout.paint.prims {
        p.rect[0] += dx;
        p.rect[1] += dy;
    }
    for m in &mut layout.meta {
        if let Some(clip) = m.clip.as_mut() {
            clip[0] += dx;
            clip[1] += dy;
        }
    }
    for h in &mut layout.hits {
        h.rect[0] += dx;
        h.rect[1] += dy;
    }
}

/// Apply host hover/press WidgetIds onto a [`UiFrame`] then retint.
pub fn apply_host_interaction(
    frame: &mut UiFrame,
    key_map: &NodeWidgetMap,
    hover: Option<WidgetId>,
    pressed: Option<WidgetId>,
) {
    apply_host_interaction_with_focus(frame, key_map, hover, pressed, None);
}

/// Apply host hover/press/focus WidgetIds onto a [`UiFrame`] then retint (s-986).
pub fn apply_host_interaction_with_focus(
    frame: &mut UiFrame,
    key_map: &NodeWidgetMap,
    hover: Option<WidgetId>,
    pressed: Option<WidgetId>,
    focus: Option<WidgetId>,
) {
    frame.interaction.hover = hover.and_then(|w| key_map.key_for(w));
    frame.interaction.press = pressed.and_then(|w| key_map.key_for(w));
    frame.interaction.focus = focus.and_then(|w| key_map.key_for(w));
    frame.resolve_interactive_colors(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_ui_core::{
        FixedAdvanceShaper, PanelSize, TabItem, TabState, TextColor, TextSize, UiBuilder,
    };

    #[test]
    fn bridge_preserves_label_and_hit() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        let mut map = NodeWidgetMap::new();
        let key = NodeKey::new(7);
        map.bind(key, WidgetId::HomeSubmit);
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
            ui.button_ex(key, "Go", alchemy_ui_core::ButtonVariant::Primary);
        }
        let mut adapted = AdaptedLayout::default();
        adapted_from_ui_frame(&frame, &map, &mut adapted);
        assert!(!adapted.paint.prims.is_empty());
        assert!(adapted.meta.iter().any(|m| m.label.is_some()));
        assert_eq!(adapted.hits[0].widget, WidgetId::HomeSubmit);
    }

    #[test]
    fn tab_strip_bridge_maps_exit_only_when_locked() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        let mut map = NodeWidgetMap::new();
        let home = NodeKey::new(1);
        let exit = NodeKey::new(2);
        map.bind(home, WidgetId::TabHome);
        map.bind(exit, WidgetId::TabExit);
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(700.0, 80.0), 0, &mut shaper);
            ui.tab_strip(
                NodeKey::new(0),
                &[
                    TabItem {
                        key: home,
                        icon: "home",
                        label: "Home",
                        state: TabState::Locked,
                    },
                    TabItem {
                        key: exit,
                        icon: "power",
                        label: "Exit",
                        state: TabState::Active,
                    },
                ],
            );
        }
        let mut adapted = AdaptedLayout::default();
        adapted_from_ui_frame(&frame, &map, &mut adapted);
        assert!(!adapted.hits.iter().any(|h| h.widget == WidgetId::TabHome));
        assert!(adapted.hits.iter().any(|h| h.widget == WidgetId::TabExit));
        let _ = TextColor::Content;
        let _ = TextSize::Base;
    }

    #[test]
    fn bridge_forwards_focus_ring_and_on_accent_for_gateway_primary() {
        let theme = Theme::GATEWAY;
        let mut frame = UiFrame::new(theme.clone());
        let mut shaper = FixedAdvanceShaper;
        let mut map = NodeWidgetMap::new();
        let key = NodeKey::new(11);
        map.bind(key, WidgetId::WelcomeStart);
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(320.0, 120.0), 0, &mut shaper);
            ui.button_ex(key, "はじめる", alchemy_ui_core::ButtonVariant::Primary);
        }
        apply_host_interaction_with_focus(
            &mut frame,
            &map,
            None,
            None,
            Some(WidgetId::WelcomeStart),
        );
        let mut adapted = AdaptedLayout::default();
        adapted_from_ui_frame(&frame, &map, &mut adapted);

        let rect_idx = match adapted
            .paint
            .prims
            .iter()
            .position(|p| p.kind == PaintKind::Rect)
        {
            Some(i) => i,
            None => panic!("missing button rect prim"),
        };
        let label = match adapted
            .paint
            .prims
            .iter()
            .find(|p| p.kind == PaintKind::GlyphRun)
        {
            Some(p) => p,
            None => panic!("missing button label prim"),
        };
        assert_eq!(label.color, theme.colors.on_accent);
        assert_eq!(
            adapted.meta[rect_idx].border_rgba,
            Some(theme.colors.focus_ring.packed())
        );
        let payload = match adapted.meta[rect_idx].rounded_payload {
            Some(p) => p,
            None => panic!("missing rounded payload on focused button"),
        };
        assert_eq!(payload[1], theme.border_2_dp.to_bits());
    }
}
