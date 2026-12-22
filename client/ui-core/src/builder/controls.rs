//! Core containers and interactive controls (`card`, `button`, `tab_strip`, `spacer`, etc.).

use crate::color::Color;
use crate::node::NodeKey;
use crate::paint::{HitRect, PaintExtra, PaintIcon, PaintKind, PaintLabel, PaintPrim};
use crate::style::{Align, ButtonVariant, Justify, TabItem, TabState, TextColor, TextSize};

use super::fluent::{BarCall, StackCall, TextCall};
use super::frame::{Axis, RectSpec, UiBuilder};

impl<'a> UiBuilder<'a> {
    /// Vertical stack.
    pub fn column(&mut self, key: NodeKey) -> StackCall<'_, 'a> {
        StackCall::new(self, key, Axis::Vertical)
    }

    /// Horizontal stack.
    pub fn row(&mut self, key: NodeKey) -> StackCall<'_, 'a> {
        StackCall::new(self, key, Axis::Horizontal)
    }

    /// Card with fill + inner column.
    pub fn card(&mut self, key: NodeKey, f: impl FnOnce(&mut Self)) {
        self.card_ex(key, false, f);
    }

    /// Card; `selected` uses thicker border (host maps to card_selected_payload).
    ///
    /// Width matches the parent content width (same contract as `list_row`) so
    /// Direct / Connections columns stay flush — never forced wider than the parent.
    pub fn card_ex(&mut self, key: NodeKey, selected: bool, f: impl FnOnce(&mut Self)) {
        // pad=8 keeps Direct+Recent fitting on 540p; gap=8 keeps Advanced/preview tight.
        let pad = self.space(2);
        let gap = self.space(2);
        let (ox, oy) = self.content_origin();
        let card_w = self.parent_content_width().max(1.0);
        let paint_start = self.paint.prims.len();
        let bg_index = self.paint.prims.len();
        let card_fill = self.theme.colors.card_fill;
        self.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect: [ox, oy, card_w, 0.0],
            color: card_fill,
            radius_dp: self.theme.shell.card_radius,
            border_dp: if selected {
                self.theme.border_2_dp
            } else {
                self.theme.shell.card_border_t
            },
            interactive_control: false,
            base_color: card_fill,
        });
        self.paint.extras.push(PaintExtra::None);
        let hit_index = self.hits.rects.len();
        self.hits.rects.push(HitRect {
            key,
            rect: [ox, oy, card_w, 0.0],
        });
        // fixed_cross = card width so inner w_full rows fill the card.
        self.push_stack(
            key,
            Axis::Vertical,
            pad,
            pad,
            gap,
            Align::Start,
            Justify::Start,
            None,
            Some(card_w),
        );
        if let Some(top) = self.stack.last_mut() {
            top.origin = [ox, oy];
            top.paint_start = paint_start;
            top.hit_start = hit_index + 1;
        }
        f(self);
        let inner = self.finish_stack();
        let min_h = self.space(8);
        let rect = [ox, oy, card_w, inner[3].max(min_h)];
        self.paint.prims[bg_index].rect = rect;
        self.hits.rects[hit_index].rect = rect;
        if (rect[2] - inner[2]).abs() > 0.5 || (rect[3] - inner[3]).abs() > 0.5 {
            self.bump_parent_box_delta(inner, rect);
        }
    }

    /// Chrome bar: filled rounded strip with a horizontal inner row.
    pub fn bar(&mut self, key: NodeKey) -> BarCall<'_, 'a> {
        BarCall::new(self, key)
    }

    /// Themed text (stores label extras for host pack).
    pub fn text(&mut self, key: NodeKey, text: impl Into<String>) -> TextCall<'_, 'a> {
        TextCall::new(self, key, text.into())
    }

    /// Compat: content-colored base label.
    pub fn label(&mut self, key: NodeKey, text: &str) {
        self.text(key, text).show();
    }

    /// Compat: neutral button.
    pub fn button(&mut self, key: NodeKey, text: &str) {
        self.button_ex(key, text, ButtonVariant::Neutral);
    }

    pub fn button_ex(&mut self, key: NodeKey, text: &str, variant: ButtonVariant) {
        self.button_ex_max_w(key, text, variant, None);
    }

    /// Disabled neutral button (visually distinct fill/text, non-hittable · s-986).
    pub fn button_disabled(&mut self, key: NodeKey, text: &str) {
        self.button_ex_disabled(key, text, ButtonVariant::Neutral);
    }

    /// Disabled button preserving layout geometry of `variant` with disabled tokens and no hit (s-986).
    pub fn button_ex_disabled(&mut self, key: NodeKey, text: &str, variant: ButtonVariant) {
        self.button_impl(key, text, variant, None, true);
    }

    /// Like [`Self::button_ex`] with an optional width cap (narrow `field_with_action` rows).
    ///
    /// Also respects [`Self::button_cap_remaining`] when set by `list_row_ex` trail.
    pub(super) fn button_ex_max_w(
        &mut self,
        key: NodeKey,
        text: &str,
        variant: ButtonVariant,
        max_w: Option<f32>,
    ) {
        self.button_impl(key, text, variant, max_w, false);
    }

    fn button_impl(
        &mut self,
        key: NodeKey,
        text: &str,
        variant: ButtonVariant,
        max_w: Option<f32>,
        disabled: bool,
    ) {
        let size = self.text_size_dp(TextSize::Sm);
        let metrics = self.shaper.measure_line(text, self.theme.font_family, size);
        let pad_x = self.space(3);
        // Ghost (Advanced) stays compact; other buttons keep hit padding.
        let pad_y = if matches!(variant, ButtonVariant::Ghost) {
            self.space(1)
        } else {
            self.space(2)
        };
        let min_h = self.theme.density.min_hit_dp();
        let natural_w = metrics.width + 2.0 * pad_x;
        let trail_cap = self.consume_button_cap(natural_w);
        let w = match (max_w, trail_cap) {
            (Some(a), Some(b)) => natural_w.min(a.max(0.0)).min(b),
            (Some(a), None) => natural_w.min(a.max(0.0)),
            (None, Some(b)) => natural_w.min(b),
            (None, None) => natural_w,
        };
        // Ghost is text-only chrome; skip min-hit so Advanced etc. don't inflate the card.
        let h = if matches!(variant, ButtonVariant::Ghost) {
            (metrics.line_height + 2.0 * pad_y).max(16.0)
        } else {
            (metrics.line_height + 2.0 * pad_y).max(min_h)
        };
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, w, h];
        let start = self.paint.prims.len();
        let fill = if disabled {
            if matches!(variant, ButtonVariant::Ghost) {
                Color::new(0.0, 0.0, 0.0, 0.0)
            } else {
                self.theme.colors.disabled_fill
            }
        } else {
            self.button_fill(variant)
        };
        let interactive = !disabled;
        let role = if disabled {
            crate::paint::ControlRole::None
        } else {
            Self::button_control_role(variant)
        };
        self.emit_rect_with_role(
            RectSpec {
                key,
                rect,
                color: fill,
                radius_dp: self.button_radius(variant),
                border_dp: if matches!(variant, ButtonVariant::Ghost) {
                    0.0
                } else {
                    self.theme.shell.control_border_t
                },
                hit: !disabled,
                interactive_control: interactive,
            },
            role,
            None,
        );
        let label_w = (w - 2.0 * pad_x).max(0.0).min(metrics.width);
        let label_rect = [
            ox + pad_x.min(w * 0.5),
            oy + (h - metrics.line_height) * 0.5,
            label_w,
            metrics.line_height,
        ];
        let label_color = if disabled {
            self.text_color(TextColor::Disabled)
        } else {
            self.button_text_color(variant)
        };
        self.emit_glyph_run(
            key,
            label_rect,
            label_color,
            PaintExtra::Label(PaintLabel {
                text: text.to_string(),
                size_dp: size,
            }),
        );
        self.record_range(key, start);
        self.advance_box(w, h);
    }

    /// Cap for the next button inside a trail budget; updates remaining width.
    fn consume_button_cap(&mut self, natural_w: f32) -> Option<f32> {
        let rem = self.button_cap_remaining?;
        let gap = if self.button_cap_started {
            self.space(2)
        } else {
            0.0
        };
        let avail = (rem - gap).max(0.0);
        let used = natural_w.min(avail);
        self.button_cap_remaining = Some((rem - gap - used).max(0.0));
        self.button_cap_started = true;
        Some(avail)
    }

    /// Square icon control (default 28dp). Respects list-row trail width budget.
    pub fn icon_button(&mut self, key: NodeKey, name: &'static str) {
        let natural = self.theme.density.min_hit_dp().clamp(24.0, 28.0);
        let side = match self.consume_button_cap(natural) {
            Some(avail) => natural.min(avail),
            None => natural,
        };
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, side, side];
        let start = self.paint.prims.len();
        // Transparent idle; hover retint via interactive_control + ghost path.
        self.emit_rect(RectSpec {
            key,
            rect,
            color: Color::new(0.0, 0.0, 0.0, 0.0),
            radius_dp: self.theme.shell.control_radius,
            border_dp: 0.0,
            hit: true,
            interactive_control: true,
        });
        self.emit_glyph_run(
            key,
            rect,
            self.theme.colors.text,
            PaintExtra::Icon(PaintIcon { name }),
        );
        self.record_range(key, start);
        self.advance_box(side, side);
    }

    /// Official brand mark quad (host packs ImageQuad).
    pub fn brand_mark(&mut self, key: NodeKey, side: f32) {
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, side, side];
        let start = self.paint.prims.len();
        let mark_c = self.theme.colors.text;
        self.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect,
            color: mark_c,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: mark_c,
        });
        self.paint.extras.push(PaintExtra::BrandMark);
        self.record_range(key, start);
        self.advance_box(side, side);
    }

    /// Muted section heading.
    pub fn section_label(&mut self, key: NodeKey, text: &str) {
        self.text(key, text)
            .size(TextSize::Sm)
            .color(TextColor::Muted)
            .show();
    }

    /// Bottom / top tab strip.
    pub fn tab_strip(&mut self, key: NodeKey, tabs: &[TabItem]) {
        let tab_w = 100.0;
        let gap = 10.0_f32; // chrome contract: tab_w × n + gap × (n−1)
        let icon_s = 20.0;
        let pad_x = 6.0_f32;
        // Match chrome strip: hit height BOTTOM_H-8=36, inset +4; label box 18dp.
        let hit_h = 36.0_f32;
        let y_inset = 4.0_f32;
        let strip_h = hit_h + 2.0 * y_inset;
        let label_h = 18.0_f32;
        let n = tabs.len() as f32;
        let total = tab_w * n + gap * (n - 1.0).max(0.0);
        // Center in the parent bar's full width (ignore bar pad), matching x0141.
        let (bar_ox, bar_oy, bar_w) = if let Some(top) = self.stack.last() {
            let w = top
                .fixed_main
                .unwrap_or_else(|| self.parent_content_width());
            (top.origin[0], top.origin[1], w)
        } else {
            let (ox, oy) = self.content_origin();
            (ox, oy, self.panel.w_dp)
        };
        let start_x = bar_ox + ((bar_w - total) * 0.5).max(0.0);
        let oy = bar_oy;
        let paint_start = self.paint.prims.len();
        for (i, tab) in tabs.iter().enumerate() {
            let x = start_x + (tab_w + gap) * i as f32;
            let r = [x, oy + y_inset, tab_w, hit_h];
            let (fill, label_color, hit, interactive) = match tab.state {
                TabState::Active => (self.theme.colors.tab_on, self.theme.colors.text, true, true),
                TabState::Idle => (
                    Color::new(0.0, 0.0, 0.0, 0.0),
                    self.theme.colors.text,
                    true,
                    true,
                ),
                TabState::Hot => (
                    self.theme.colors.control_hot,
                    self.theme.colors.text,
                    true,
                    true,
                ),
                TabState::Locked => (
                    Color::new(0.14, 0.15, 0.18, 0.55),
                    self.theme.colors.muted,
                    false,
                    false,
                ),
            };
            self.emit_rect(RectSpec {
                key: tab.key,
                rect: r,
                color: fill,
                radius_dp: self.theme.shell.control_radius,
                border_dp: if matches!(tab.state, TabState::Idle) {
                    0.0
                } else {
                    self.theme.shell.control_border_t
                },
                hit,
                interactive_control: interactive,
            });
            let icon_r = [x + pad_x, oy + (strip_h - icon_s) * 0.5, icon_s, icon_s];
            self.emit_glyph_run(
                tab.key,
                icon_r,
                label_color,
                PaintExtra::Icon(PaintIcon { name: tab.icon }),
            );
            let label_x = x + pad_x + icon_s + 5.0;
            let label_w = (tab_w - pad_x - icon_s - 12.0).max(20.0);
            let size = self.text_size_dp(TextSize::Sm);
            let metrics = self
                .shaper
                .measure_line(tab.label, self.theme.font_family, size);
            // Locked chrome contract: 18dp label box centered in the strip (x0141).
            let label_r = [
                label_x,
                oy + (strip_h - label_h) * 0.5,
                label_w.min(metrics.width.max(label_w)),
                label_h,
            ];
            self.emit_glyph_run(
                tab.key,
                label_r,
                label_color,
                PaintExtra::Label(PaintLabel {
                    text: tab.label.to_string(),
                    size_dp: size,
                }),
            );
        }
        self.record_range(key, paint_start);
        self.advance_box(bar_w.max(total), strip_h);
    }

    /// Flexible spacer along the parent main axis.
    pub fn spacer(&mut self, key: NodeKey) {
        let main = self.parent_inner_main_budget().unwrap_or(0.0) * 0.0;
        // Zero-size marker; Between justify handles distribution. Keep a 1dp sentinel
        // so child counting works when used with fixed bars.
        let (w, h) = match self.stack.last().map(|s| s.axis) {
            Some(Axis::Horizontal) => (main.max(1.0), 1.0),
            _ => (1.0, main.max(1.0)),
        };
        let (ox, oy) = self.content_origin();
        let start = self.paint.prims.len();
        self.emit_rect(RectSpec {
            key,
            rect: [ox, oy, w, h],
            color: Color::new(0.0, 0.0, 0.0, 0.0),
            radius_dp: 0.0,
            border_dp: 0.0,
            hit: false,
            interactive_control: false,
        });
        self.record_range(key, start);
        self.advance_box(w, h);
    }
}
