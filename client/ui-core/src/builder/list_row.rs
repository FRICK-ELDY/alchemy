//! Structured list-row widgets (`list_row` / `list_row_ex`) for [`UiBuilder`].

use crate::node::NodeKey;
use crate::paint::{PaintExtra, PaintIcon, PaintLabel};
use crate::style::{Align, Justify, ListRowSpec, TextColor, TextSize};

use super::frame::{text_ink_advance, Axis, RectSpec, UiBuilder};

impl<'a> UiBuilder<'a> {
    /// List row: leading icon + title/subtitle + trailing action area via closure.
    pub fn list_row(
        &mut self,
        key: NodeKey,
        icon: &'static str,
        title: &str,
        subtitle: &str,
        selected: bool,
        trailing: impl FnOnce(&mut Self),
    ) {
        self.list_row_ex(
            key,
            ListRowSpec {
                icon,
                title,
                subtitle,
                selected,
                status: None,
                meta: None,
            },
            trailing,
        );
    }

    /// List row with optional status chip + meta label (mock server card density).
    pub fn list_row_ex(
        &mut self,
        key: NodeKey,
        spec: ListRowSpec<'_>,
        trailing: impl FnOnce(&mut Self),
    ) {
        let has_status = spec.status.is_some();
        let pad = self.space(2);
        let icon_s = 22.0;
        let icon_gap = self.space(2);
        let title_size = self.text_size_dp(TextSize::Base);
        let sub_size = self.text_size_dp(TextSize::Xs);
        let title_m = self
            .shaper
            .measure_line(spec.title, self.theme.font_family, title_size);
        let sub_m = self
            .shaper
            .measure_line(spec.subtitle, self.theme.font_family, sub_size);
        let title_lh = title_m.line_height.max(title_size);
        let sub_lh = sub_m.line_height.max(sub_size);
        let chip_pad_y = 3.0_f32;
        let chip_h = if let Some((status_text, _)) = spec.status {
            let xs = self.text_size_dp(TextSize::Xs);
            let chip_m = self
                .shaper
                .measure_line(status_text, self.theme.font_family, xs);
            (chip_m.line_height + 2.0 * chip_pad_y).max(18.0)
        } else {
            0.0
        };
        let title_y = if has_status { 6.0 } else { 8.0 };
        let sub_y = if has_status {
            title_y + title_lh + 2.0
        } else {
            28.0
        };
        let status_y = sub_y + sub_lh + 2.0;
        // Status chip needs room under subtitle; keep a bottom inset so it never clips.
        let h = if has_status {
            (status_y + chip_h + pad).max(64.0)
        } else {
            48.0
        };
        // Never wider than the parent (no 120dp floor that overflows narrow panels).
        let w = self.parent_content_width().max(1.0);
        let (ox, oy) = self.content_origin();
        let paint_start = self.paint.prims.len();
        let fill = self.theme.colors.card_fill;
        self.emit_rect(RectSpec {
            key,
            rect: [ox, oy, w, h],
            color: fill,
            radius_dp: self.theme.shell.card_radius,
            border_dp: if spec.selected {
                self.theme.border_2_dp
            } else {
                self.theme.shell.card_border_t
            },
            hit: false,
            interactive_control: false,
        });
        self.emit_glyph_run(
            key,
            [ox + pad, oy + (h - icon_s) * 0.5, icon_s, icon_s],
            self.theme.colors.text,
            PaintExtra::Icon(PaintIcon { name: spec.icon }),
        );
        let text_x = ox + pad + icon_s + icon_gap;
        // Split remaining width without f32::clamp(min,max) when min>max (narrow parents).
        let inner = (w - 2.0 * pad - icon_s - icon_gap).max(1.0);
        let trail_w = {
            let preferred = inner * 0.38;
            let lo = 96.0_f32.min(inner * 0.5);
            let hi = (inner * 0.5).max(lo);
            preferred.clamp(lo, hi)
        };
        let text_col_w = (inner - trail_w).max(1.0);
        let trail_x = ox + w - pad - trail_w;
        self.emit_glyph_run(
            key,
            [text_x, oy + title_y, text_col_w, title_lh],
            self.theme.colors.text,
            PaintExtra::Label(PaintLabel {
                text: spec.title.to_string(),
                size_dp: title_size,
            }),
        );
        self.emit_glyph_run(
            key,
            [text_x, oy + sub_y, text_col_w, sub_lh],
            self.theme.colors.muted,
            PaintExtra::Label(PaintLabel {
                text: spec.subtitle.to_string(),
                size_dp: sub_size,
            }),
        );
        if let Some((status_text, kind)) = spec.status {
            let status_stack = key.child(10);
            self.push_stack(
                status_stack,
                Axis::Horizontal,
                0.0,
                0.0,
                0.0,
                Align::Start,
                Justify::Start,
                Some(text_col_w),
                Some(chip_h),
            );
            if let Some(top) = self.stack.last_mut() {
                top.origin = [text_x, oy + status_y];
                top.cursor = 0.0;
            }
            self.status_chip_max_w(key.child(1), status_text, kind, Some(text_col_w));
            let _ = self.finish_stack_no_advance();
        }
        // Trailing: optional meta + actions, right-aligned (own key → distinct PrimRange).
        let trail_stack = key.child(11);
        self.push_stack(
            trail_stack,
            Axis::Horizontal,
            0.0,
            0.0,
            self.space(2),
            Align::Center,
            Justify::End,
            Some(trail_w),
            Some(h),
        );
        if let Some(top) = self.stack.last_mut() {
            top.origin = [trail_x, oy];
            top.cursor = 0.0;
        }
        let mut button_budget = trail_w;
        if let Some(meta) = spec.meta {
            let meta_size = self.text_size_dp(TextSize::Xs);
            let meta_m = self
                .shaper
                .measure_line(meta, self.theme.font_family, meta_size);
            // Match TextCall::show ink advance, capped to trail (show also clips via
            // parent_content_width once that reports the true remainder).
            let meta_adv = text_ink_advance(meta_m.width).min(trail_w);
            button_budget = (button_budget - meta_adv - self.space(2)).max(0.0);
            self.text(key.child(2), meta)
                .size(TextSize::Xs)
                .color(TextColor::Muted)
                .show();
        }
        self.button_cap_remaining = Some(button_budget);
        self.button_cap_started = false;
        trailing(self);
        self.button_cap_remaining = None;
        self.button_cap_started = false;
        let _ = self.finish_stack_no_advance();
        self.record_range(key, paint_start);
        self.advance_box(w, h);
    }
}
