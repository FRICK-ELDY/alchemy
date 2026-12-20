//! Text fields, trailing field actions, badges, and status chips for [`UiBuilder`].

use crate::color::Color;
use crate::node::NodeKey;
use crate::paint::{PaintExtra, PaintIcon, PaintLabel};
use crate::style::{BadgeTone, FieldAction, StatusChipKind, TextSize};
use crate::theme::RadiusScale;

use super::frame::{Axis, FieldSize, RectSpec, UiBuilder};

/// Max trailing actions measured without heap in [`UiBuilder::field_with_action`].
const MAX_FIELD_ACTIONS: usize = 8;

impl<'a> UiBuilder<'a> {
    /// Single-line field with optional leading icon (36dp — Settings host row).
    ///
    /// `select_all` uses the soft accent wash (legacy FIELD_SELECT) when focused.
    pub fn field(
        &mut self,
        key: NodeKey,
        shown: &str,
        focused: bool,
        select_all: bool,
        leading_icon: Option<&'static str>,
    ) {
        self.field_with_height(key, shown, focused, select_all, leading_icon, 36.0);
    }

    /// Like [`Self::field`] with an explicit height (compact Advanced endpoint rows).
    pub fn field_with_height(
        &mut self,
        key: NodeKey,
        shown: &str,
        focused: bool,
        select_all: bool,
        leading_icon: Option<&'static str>,
        h: f32,
    ) {
        self.field_sized(
            key,
            shown,
            focused,
            select_all,
            leading_icon,
            FieldSize::height(h),
        );
    }

    /// Field with optional explicit width (Advanced 2×2 grid) and height.
    pub fn field_sized(
        &mut self,
        key: NodeKey,
        shown: &str,
        focused: bool,
        select_all: bool,
        leading_icon: Option<&'static str>,
        size: FieldSize,
    ) {
        let h = size.height.max(24.0);
        let w = if let Some(w) = size.width {
            w.max(40.0)
        } else {
            match self.stack.last() {
                Some(top) if matches!(top.axis, Axis::Horizontal) => {
                    let avail = self.parent_content_width();
                    let first = top.child_mains.is_empty();
                    if first {
                        // Leave room for a primary trailing control; row justify_between
                        // packs any leftover so Connect sits on the right edge.
                        let size = self.text_size_dp(TextSize::Sm);
                        let btn = self
                            .shaper
                            .measure_line("Connect", self.theme.font_family, size);
                        let trailing = btn.width + 2.0 * self.space(3);
                        (avail - trailing - top.gap).clamp(120.0, 4096.0)
                    } else {
                        avail.clamp(80.0, 4096.0)
                    }
                }
                _ => self.parent_content_width().clamp(80.0, 4096.0),
            }
        };
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, w, h];
        let start = self.paint.prims.len();
        let fill = if focused && select_all {
            self.theme.colors.accent.with_alpha(0.38)
        } else if focused {
            self.theme.colors.field_focus
        } else {
            self.theme.colors.field_idle
        };
        self.emit_rect(RectSpec {
            key,
            rect,
            color: fill,
            radius_dp: self.theme.shell.control_radius,
            border_dp: self.theme.shell.control_border_t,
            hit: true,
            interactive_control: true,
        });
        let mut text_x = ox + self.space(2);
        if let Some(name) = leading_icon {
            let icon = (h - 8.0).clamp(16.0, 20.0);
            let iy = oy + (h - icon) * 0.5;
            self.emit_glyph_run(
                key,
                [text_x, iy, icon, icon],
                self.theme.colors.text,
                PaintExtra::Icon(PaintIcon { name }),
            );
            text_x += icon + self.space(2);
        }
        let size = self.text_size_dp(TextSize::Sm);
        let color = if shown.is_empty() {
            self.theme.colors.muted
        } else {
            self.theme.colors.text
        };
        // Label box scales with control height; paint centers the em box inside.
        let label_box_h = (h - 8.0).clamp(14.0, 20.0);
        self.emit_glyph_run(
            key,
            [
                text_x,
                oy + (h - label_box_h) * 0.5,
                (ox + w - self.space(2) - text_x).max(20.0),
                label_box_h,
            ],
            color,
            PaintExtra::Label(PaintLabel {
                text: shown.to_string(),
                size_dp: size,
            }),
        );
        self.record_range(key, start);
        self.advance_box(w, h);
    }

    /// Field with trailing action button(s) in one row (e.g. Advanced then Connect).
    ///
    /// Field width is the leftover after measuring actions. If actions alone exceed the
    /// parent, each button is width-capped proportionally so the row stays inside.
    /// Measures up to [`MAX_FIELD_ACTIONS`] without heap allocation.
    pub fn field_with_action(&mut self, spec: FieldAction<'_>) {
        let size = self.text_size_dp(TextSize::Sm);
        let pad_x = self.space(3);
        let btn_gap = self.space(2);
        let row_gap = self.space(4);
        assert!(
            spec.actions.len() <= MAX_FIELD_ACTIONS,
            "field_with_action supports at most {MAX_FIELD_ACTIONS} actions (got {})",
            spec.actions.len()
        );
        let n = spec.actions.len();
        let mut naturals = [0.0_f32; MAX_FIELD_ACTIONS];
        for (i, action) in spec.actions.iter().enumerate() {
            let metrics = self
                .shaper
                .measure_line(action.label, self.theme.font_family, size);
            naturals[i] = metrics.width + 2.0 * pad_x;
        }
        let avail = self.parent_content_width();
        let min_field = 40.0_f32;
        let gaps_sum = btn_gap * (n.saturating_sub(1) as f32);
        let buttons_sum: f32 = naturals[..n].iter().sum();
        let max_trail = (avail - row_gap - min_field).max(0.0);
        let max_buttons = (max_trail - gaps_sum).max(0.0);
        let scale = if buttons_sum > max_buttons && buttons_sum > 1e-3 {
            max_buttons / buttons_sum
        } else {
            1.0
        };
        let mut caps = [0.0_f32; MAX_FIELD_ACTIONS];
        for i in 0..n {
            caps[i] = naturals[i] * scale;
        }
        let trail_used = caps[..n].iter().sum::<f32>() + gaps_sum;
        let field_w = (avail - trail_used - row_gap).max(0.0);
        // Row container key is derived so field/action hit keys stay unique.
        self.row(spec.field_key.child(0))
            .gap(4)
            .px(0)
            .py(0)
            .items_center()
            .w_full()
            .justify_between()
            .show(|ui| {
                ui.field_sized(
                    spec.field_key,
                    spec.shown,
                    spec.focused,
                    spec.select_all,
                    spec.leading_icon,
                    FieldSize::exact(field_w, 36.0),
                );
                ui.row(spec.field_key.child(1))
                    .gap(2)
                    .px(0)
                    .py(0)
                    .items_center()
                    .show(|ui| {
                        for (i, action) in spec.actions.iter().enumerate() {
                            let max_w = if scale < 1.0 - 1e-6 {
                                Some(caps[i])
                            } else {
                                None
                            };
                            ui.button_ex_max_w(action.key, action.label, action.variant, max_w);
                        }
                    });
            });
    }

    /// Compact pill label (DaisyUI-ish badge).
    pub fn badge(&mut self, key: NodeKey, text: &str, tone: BadgeTone) {
        let size = self.text_size_dp(TextSize::Xs);
        let metrics = self.shaper.measure_line(text, self.theme.font_family, size);
        let pad_x = self.space(2);
        let pad_y = 3.0_f32;
        let h = (metrics.line_height + 2.0 * pad_y).max(18.0);
        let w = metrics.width + 2.0 * pad_x;
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, w, h];
        let (fill, label) = self.badge_colors(tone);
        let radius = RadiusScale::resolve(RadiusScale::FULL_SENTINEL, w, h);
        let start = self.paint.prims.len();
        self.emit_rect(RectSpec {
            key,
            rect,
            color: fill,
            radius_dp: radius,
            border_dp: self.theme.shell.control_border_t,
            hit: false,
            interactive_control: false,
        });
        self.emit_glyph_run(
            key,
            [
                ox + pad_x,
                oy + (h - metrics.line_height) * 0.5,
                metrics.width,
                metrics.line_height,
            ],
            label,
            PaintExtra::Label(PaintLabel {
                text: text.to_string(),
                size_dp: size,
            }),
        );
        self.record_range(key, start);
        self.advance_box(w, h);
    }

    /// Status pill with a leading colored dot (mock: “All systems operational”).
    pub fn status_chip(&mut self, key: NodeKey, text: &str, kind: StatusChipKind) {
        self.status_chip_max_w(key, text, kind, None);
    }

    pub(super) fn status_chip_max_w(
        &mut self,
        key: NodeKey,
        text: &str,
        kind: StatusChipKind,
        max_w: Option<f32>,
    ) {
        let size = self.text_size_dp(TextSize::Xs);
        let metrics = self.shaper.measure_line(text, self.theme.font_family, size);
        let pad_x = self.space(2);
        let pad_y = 3.0_f32;
        let dot = 6.0_f32;
        let gap = self.space(1);
        let h = (metrics.line_height + 2.0 * pad_y).max(18.0);
        let natural_w = pad_x + dot + gap + metrics.width + pad_x;
        let w = match max_w {
            Some(cap) => natural_w.min(cap.max(0.0)),
            None => natural_w,
        };
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, w, h];
        let (dot_c, label_c) = self.status_chip_colors(kind);
        let fill = self.theme.colors.control_idle.with_alpha(0.85);
        let radius = RadiusScale::resolve(RadiusScale::FULL_SENTINEL, w, h);
        let start = self.paint.prims.len();
        self.emit_rect(RectSpec {
            key,
            rect,
            color: fill,
            radius_dp: radius,
            border_dp: self.theme.shell.control_border_t,
            hit: false,
            interactive_control: false,
        });
        let dx = ox + pad_x;
        let dy = oy + (h - dot) * 0.5;
        let show_dot = w >= pad_x + dot;
        if show_dot {
            self.emit_rect(RectSpec {
                key,
                rect: [dx, dy, dot, dot],
                color: dot_c,
                radius_dp: RadiusScale::resolve(RadiusScale::FULL_SENTINEL, dot, dot),
                border_dp: 0.0,
                hit: false,
                interactive_control: false,
            });
        }
        let label_x = if show_dot { dx + dot + gap } else { ox + pad_x };
        let label_w = (ox + w - pad_x - label_x).max(0.0);
        self.emit_glyph_run(
            key,
            [
                label_x,
                oy + (h - metrics.line_height) * 0.5,
                label_w,
                metrics.line_height,
            ],
            label_c,
            PaintExtra::Label(PaintLabel {
                text: text.to_string(),
                size_dp: size,
            }),
        );
        self.record_range(key, start);
        self.advance_box(w, h);
    }

    fn badge_colors(&self, tone: BadgeTone) -> (Color, Color) {
        let c = &self.theme.colors;
        match tone {
            BadgeTone::Neutral => (c.control_idle, c.muted),
            BadgeTone::Accent => (c.accent.with_alpha(0.28), c.accent),
            BadgeTone::Success => (c.success.with_alpha(0.28), c.success),
            BadgeTone::Danger => (c.danger.with_alpha(0.28), c.danger),
        }
    }

    fn status_chip_colors(&self, kind: StatusChipKind) -> (Color, Color) {
        let c = &self.theme.colors;
        match kind {
            StatusChipKind::Operational => (c.accent, c.muted),
            StatusChipKind::Offline => (c.danger, c.muted),
            StatusChipKind::Neutral => (c.muted, c.muted),
        }
    }
}
