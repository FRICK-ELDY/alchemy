//! Fluent builder call handles (`StackCall`, `BarCall`, `TextCall`).

use crate::color::Color;
use crate::node::NodeKey;
use crate::paint::{PaintExtra, PaintKind, PaintLabel, PaintPrim};
use crate::style::{Align, Justify, TextColor, TextSize};

use super::frame::{text_ink_advance, Axis, UiBuilder};

/// Fluent stack builder (`row` / `column`).
pub struct StackCall<'b, 'a> {
    ui: &'b mut UiBuilder<'a>,
    key: NodeKey,
    axis: Axis,
    gap: u8,
    pad: u8,
    px: Option<u8>,
    py: Option<u8>,
    items: Align,
    justify: Justify,
    w_full: bool,
    h: Option<f32>,
    min_h: Option<f32>,
}

impl<'b, 'a> StackCall<'b, 'a> {
    pub(super) fn new(ui: &'b mut UiBuilder<'a>, key: NodeKey, axis: Axis) -> Self {
        let default_pad = match axis {
            Axis::Vertical => 3,
            Axis::Horizontal => 2,
        };
        Self {
            ui,
            key,
            axis,
            gap: 2,
            pad: default_pad,
            px: None,
            py: None,
            items: Align::Start,
            justify: Justify::Start,
            w_full: false,
            h: None,
            min_h: None,
        }
    }

    pub fn gap(mut self, n: u8) -> Self {
        self.gap = n.min(16);
        self
    }

    pub fn pad(mut self, n: u8) -> Self {
        self.pad = n.min(16);
        self
    }

    pub fn px(mut self, n: u8) -> Self {
        self.px = Some(n.min(16));
        self
    }

    pub fn py(mut self, n: u8) -> Self {
        self.py = Some(n.min(16));
        self
    }

    pub fn items(mut self, align: Align) -> Self {
        self.items = align;
        self
    }

    pub fn items_center(self) -> Self {
        self.items(Align::Center)
    }

    pub fn justify(mut self, j: Justify) -> Self {
        self.justify = j;
        self
    }

    pub fn justify_between(self) -> Self {
        self.justify(Justify::Between)
    }

    pub fn w_full(mut self) -> Self {
        self.w_full = true;
        self
    }

    pub fn h(mut self, h: f32) -> Self {
        self.h = Some(h);
        self
    }

    pub fn min_h(mut self, h: f32) -> Self {
        self.min_h = Some(h);
        self
    }

    pub fn show(self, f: impl FnOnce(&mut UiBuilder<'a>)) {
        // Index 0 means zero inset/gap (SpacingScale::get clamps 1..=16).
        let pad = if self.pad == 0 {
            0.0
        } else {
            self.ui.space(self.pad)
        };
        let pad_x = match self.px {
            Some(0) => 0.0,
            Some(n) => self.ui.space(n),
            None => pad,
        };
        let pad_y = match self.py {
            Some(0) => 0.0,
            Some(n) => self.ui.space(n),
            None => pad,
        };
        let gap = if self.gap == 0 {
            0.0
        } else {
            self.ui.space(self.gap)
        };
        let fixed_cross = if self.w_full {
            match self.axis {
                Axis::Vertical => Some(self.ui.parent_inner_cross().unwrap_or(self.ui.panel.w_dp)),
                Axis::Horizontal => self.h.or(self.min_h),
            }
        } else {
            match self.axis {
                Axis::Vertical => None,
                Axis::Horizontal => self.h.or(self.min_h),
            }
        };
        let fixed_main = match self.axis {
            Axis::Vertical => self.h,
            Axis::Horizontal => {
                if self.w_full {
                    Some(self.ui.parent_inner_cross().unwrap_or(self.ui.panel.w_dp))
                } else {
                    None
                }
            }
        };
        // For horizontal w_full, fixed_main is width; fixed_cross is height.
        let (fixed_main, fixed_cross) = match self.axis {
            Axis::Horizontal => (fixed_main, fixed_cross.or(self.h).or(self.min_h)),
            Axis::Vertical => {
                let cross = if self.w_full {
                    Some(self.ui.parent_inner_cross().unwrap_or(self.ui.panel.w_dp))
                } else {
                    None
                };
                (self.h, cross)
            }
        };
        self.ui.push_stack(
            self.key,
            self.axis,
            pad_x,
            pad_y,
            gap,
            self.items,
            self.justify,
            fixed_main,
            fixed_cross,
        );
        f(self.ui);
        let rect = self.ui.finish_stack();
        if let Some(min_h) = self.min_h {
            if rect[3] < min_h {
                // already advanced; ignore clamp for now (card path handles min)
            }
        }
    }
}

/// Fluent chrome bar.
pub struct BarCall<'b, 'a> {
    ui: &'b mut UiBuilder<'a>,
    key: NodeKey,
    height: f32,
    px: u8,
    fill: Option<Color>,
}

impl<'b, 'a> BarCall<'b, 'a> {
    pub(super) fn new(ui: &'b mut UiBuilder<'a>, key: NodeKey) -> Self {
        Self {
            height: 44.0,
            px: 3,
            fill: None,
            ui,
            key,
        }
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    pub fn pad_x(mut self, n: u8) -> Self {
        self.px = n.clamp(1, 16);
        self
    }

    pub fn show(self, f: impl FnOnce(&mut UiBuilder<'a>)) {
        let w = self.ui.parent_inner_cross().unwrap_or(self.ui.panel.w_dp);
        let (ox, oy) = self.ui.content_origin();
        let fill = self.fill.unwrap_or(self.ui.theme.colors.chrome_fill);
        self.ui.paint.prims.push(PaintPrim {
            key: self.key,
            kind: PaintKind::Rect,
            rect: [ox, oy, w, self.height],
            color: fill,
            radius_dp: self.ui.theme.shell.card_radius,
            border_dp: self.ui.theme.shell.card_border_t,
            interactive_control: false,
            base_color: fill,
        });
        self.ui.paint.extras.push(PaintExtra::None);
        let pad_x = self.ui.space(self.px);
        // Children start after the bar fill so Between/items do not move the bg.
        let children_paint_start = self.ui.paint.prims.len();
        let children_hit_start = self.ui.hits.rects.len();
        self.ui.push_stack(
            self.key,
            Axis::Horizontal,
            pad_x,
            0.0,
            self.ui.space(2),
            Align::Center,
            Justify::Between,
            Some(w),
            Some(self.height),
        );
        if let Some(top) = self.ui.stack.last_mut() {
            top.origin = [ox, oy];
            top.paint_start = children_paint_start;
            top.hit_start = children_hit_start;
        }
        f(self.ui);
        let _ = self.ui.finish_stack();
    }
}

/// Fluent text.
pub struct TextCall<'b, 'a> {
    ui: &'b mut UiBuilder<'a>,
    key: NodeKey,
    text: String,
    size: TextSize,
    color: TextColor,
    align: Align,
    /// Minimum advance width (label columns in forms).
    min_w: f32,
    /// Minimum paint/advance height (match sibling icons / brand marks).
    min_h: f32,
}

impl<'b, 'a> TextCall<'b, 'a> {
    pub(super) fn new(ui: &'b mut UiBuilder<'a>, key: NodeKey, text: String) -> Self {
        Self {
            ui,
            key,
            text,
            size: TextSize::Base,
            color: TextColor::Content,
            align: Align::Start,
            min_w: 0.0,
            min_h: 0.0,
        }
    }

    pub fn size(mut self, size: TextSize) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: TextColor) -> Self {
        self.color = color;
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Pad advance width so sibling fields share a common left edge.
    pub fn min_w(mut self, w: f32) -> Self {
        self.min_w = w.max(0.0);
        self
    }

    /// Grow the glyph box (and row cross) so `items_center` lines up with icons.
    pub fn min_h(mut self, h: f32) -> Self {
        self.min_h = h.max(0.0);
        self
    }

    pub fn show(self) {
        let size = self.ui.text_size_dp(self.size);
        let metrics = self
            .ui
            .shaper
            .measure_line(&self.text, self.ui.theme.font_family, size);
        // Em box, or taller when pairing with brand/icon siblings.
        let height = metrics.line_height.max(1.0).max(self.min_h);
        // Host Dash tracking (~1.05) + MSDF plane overflow past advance — pad the
        // paint box and the row advance so the next sibling does not sit under ink.
        let ink_w = text_ink_advance(metrics.width);
        let mut width = ink_w.max(self.min_w);
        // Long previews (auth·world·assets·relay) must not paint past the card.
        let avail = self.ui.parent_content_width();
        if avail > 0.0 {
            width = width.min(avail);
        }
        let (ox, oy) = self.ui.content_origin();
        let mut x = ox;
        if matches!(self.align, Align::Center | Align::End) {
            if let Some(cross) = self.ui.parent_inner_cross() {
                x = match self.align {
                    Align::Center => ox + (cross - width) * 0.5,
                    Align::End => ox + cross - width,
                    _ => ox,
                };
            }
        }
        let rect = [x, oy, width, height];
        let start = self.ui.paint.prims.len();
        let color = self.ui.text_color(self.color);
        self.ui.emit_glyph_run(
            self.key,
            rect,
            color,
            PaintExtra::Label(PaintLabel {
                text: self.text,
                size_dp: size,
            }),
        );
        self.ui.record_range(self.key, start);
        self.ui.advance_box(width, height);
    }
}
