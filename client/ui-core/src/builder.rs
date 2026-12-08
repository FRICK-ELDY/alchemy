//! Declarative UiBuilder — pages write structure; core owns interaction paint.

use crate::color::Color;
use crate::interaction::InteractionState;
use crate::node::NodeKey;
use crate::paint::{
    HitList, HitRect, PaintExtra, PaintIcon, PaintKind, PaintLabel, PaintList, PaintPrim, PrimRange,
};
use crate::resp::PanelSize;
use crate::style::{
    Align, BadgeTone, ButtonVariant, FieldAction, Justify, ListRowSpec, StatusChipKind, TabItem,
    TabState, TextColor, TextSize,
};
use crate::text::TextShaper;
use crate::theme::{RadiusScale, Theme};
use crate::tween::TweenTable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

/// Explicit field geometry for [`UiBuilder::field_sized`] (keeps that API under clippy's arity cap).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldSize {
    /// `None` = fill from parent row/column rules (same as [`UiBuilder::field`]).
    pub width: Option<f32>,
    pub height: f32,
}

impl FieldSize {
    #[inline]
    pub const fn height(height: f32) -> Self {
        Self {
            width: None,
            height,
        }
    }

    #[inline]
    pub const fn exact(width: f32, height: f32) -> Self {
        Self {
            width: Some(width),
            height,
        }
    }
}

struct RectSpec {
    key: NodeKey,
    rect: [f32; 4],
    color: Color,
    radius_dp: f32,
    border_dp: f32,
    hit: bool,
    interactive_control: bool,
}

struct StackFrame {
    axis: Axis,
    origin: [f32; 2],
    cursor: f32,
    cross_max: f32,
    gap: f32,
    pad_x: f32,
    pad_y: f32,
    items: Align,
    justify: Justify,
    /// Fixed main-axis size when set (e.g. bar height / w_full width).
    fixed_main: Option<f32>,
    fixed_cross: Option<f32>,
    /// Child boxes recorded for justify-between / center.
    child_mains: Vec<f32>,
    child_crosses: Vec<f32>,
    /// Exclusive end indices in paint.prims after each child (for per-child shifts).
    child_paint_ends: Vec<usize>,
    /// Exclusive end indices in hits.rects after each child.
    child_hit_ends: Vec<usize>,
    /// Start index in paint.prims when this frame opened (children only; exclude chrome bg).
    paint_start: usize,
    /// Start index in hits.rects when this frame opened.
    hit_start: usize,
    key: NodeKey,
}

/// Persistent frame state owned by the host across ticks.
#[derive(Debug)]
pub struct UiFrame {
    pub theme: Theme,
    pub interaction: InteractionState,
    pub tweens: TweenTable,
    pub paint: PaintList,
    pub hits: HitList,
}

impl UiFrame {
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            interaction: InteractionState::default(),
            tweens: TweenTable::default(),
            paint: PaintList::default(),
            hits: HitList::default(),
        }
    }

    /// Patch interactive control fills from current [`InteractionState`].
    ///
    /// Call after [`InteractionState::apply_pointer`] when it returns true.
    /// Does not re-run `view` (foundation §4).
    ///
    /// Walks [`PaintList::ranges`] (not a flat prim scan). Within each range only
    /// prims whose `key` equals the range key are updated, so nested parent spans
    /// do not retint children twice.
    ///
    /// - `None` — update every interactive control range (safe fallback).
    /// - `Some(keys)` — only those keys; **`Some(&[])` is a no-op** (unlike a bare
    ///   empty slice meaning “all”). Prefer
    ///   [`InteractionState::take_retint_keys`] for the `Some` path.
    pub fn resolve_interactive_colors(&mut self, keys: Option<&[NodeKey]>) {
        let hover = self.interaction.hover;
        let press = self.interaction.press;
        let hot = self.theme.colors.control_hot;
        for range in &self.paint.ranges {
            if let Some(filter) = keys {
                if !filter.contains(&range.key) {
                    continue;
                }
            }
            let start = range.start as usize;
            let end = (range.start + range.count) as usize;
            let end = end.min(self.paint.prims.len());
            let start = start.min(end);
            for p in &mut self.paint.prims[start..end] {
                if p.key != range.key || !p.interactive_control || p.kind != PaintKind::Rect {
                    continue;
                }
                p.color = if press == Some(p.key) || hover == Some(p.key) {
                    hot
                } else {
                    p.base_color
                };
            }
        }
    }
}

/// Max trailing actions measured without heap in [`UiBuilder::field_with_action`].
const MAX_FIELD_ACTIONS: usize = 8;

/// Horizontal advance for a text run (matches [`TextCall::show`] ink padding).
#[inline]
fn text_ink_advance(metrics_width: f32) -> f32 {
    (metrics_width * 1.12).max(metrics_width + 4.0)
}

/// Ephemeral builder borrowed for one `view` pass.
pub struct UiBuilder<'a> {
    theme: &'a Theme,
    panel: PanelSize,
    now_ms: u64,
    #[allow(dead_code)] // reserved for focus rings / tween kicks in later slices
    interaction: &'a InteractionState,
    #[allow(dead_code)] // reserved for structure-change crossfades
    tweens: &'a mut TweenTable,
    shaper: &'a mut dyn TextShaper,
    paint: &'a mut PaintList,
    hits: &'a mut HitList,
    stack: Vec<StackFrame>,
    /// Remaining width budget for buttons inside a list-row trail (None = uncapped).
    button_cap_remaining: Option<f32>,
    /// True after the first capped button in the current trail (inserts gap).
    button_cap_started: bool,
}

impl<'a> UiBuilder<'a> {
    pub fn begin(
        frame: &'a mut UiFrame,
        panel: PanelSize,
        now_ms: u64,
        shaper: &'a mut dyn TextShaper,
    ) -> Self {
        frame.paint.clear();
        frame.hits.clear();
        let theme = &frame.theme;
        Self {
            theme,
            panel,
            now_ms,
            interaction: &frame.interaction,
            tweens: &mut frame.tweens,
            shaper,
            paint: &mut frame.paint,
            hits: &mut frame.hits,
            stack: Vec::new(),
            button_cap_remaining: None,
            button_cap_started: false,
        }
    }

    pub fn panel_size(&self) -> PanelSize {
        self.panel
    }

    pub fn now_ms(&self) -> u64 {
        self.now_ms
    }

    pub fn theme(&self) -> &Theme {
        self.theme
    }

    fn space(&self, n: u8) -> f32 {
        if n == 0 {
            0.0
        } else {
            self.theme.space.get(n)
        }
    }

    fn text_size_dp(&self, size: TextSize) -> f32 {
        let t = &self.theme.text;
        let raw = match size {
            TextSize::Xs => t.xs,
            TextSize::Sm => t.sm,
            TextSize::Base => t.base,
            TextSize::Lg => t.lg,
            TextSize::Xl => t.xl,
            TextSize::Xxl => t.xxl,
        };
        raw.max(self.theme.density.min_text_dp())
    }

    fn text_color(&self, role: TextColor) -> Color {
        let c = &self.theme.colors;
        match role {
            TextColor::Content => c.text,
            TextColor::Muted => c.muted,
            TextColor::Accent => c.accent,
            TextColor::Danger => c.danger,
        }
    }

    fn button_fill(&self, variant: ButtonVariant) -> Color {
        let c = &self.theme.colors;
        match variant {
            ButtonVariant::Primary => c.accent,
            ButtonVariant::Neutral => c.control_idle,
            ButtonVariant::Danger => c.control_danger,
            ButtonVariant::Ghost => Color::new(0.0, 0.0, 0.0, 0.0),
        }
    }

    fn button_radius(&self, variant: ButtonVariant) -> f32 {
        match variant {
            ButtonVariant::Ghost => 0.0,
            _ => self.theme.shell.control_radius,
        }
    }

    fn content_origin(&self) -> (f32, f32) {
        if let Some(top) = self.stack.last() {
            // Match advance_parent: gap is reserved before the next child paints.
            let lead = if top.child_mains.is_empty() {
                0.0
            } else {
                top.gap
            };
            match top.axis {
                Axis::Vertical => (top.origin[0] + top.pad_x, top.origin[1] + top.cursor + lead),
                Axis::Horizontal => (top.origin[0] + top.cursor + lead, top.origin[1] + top.pad_y),
            }
        } else {
            (0.0, 0.0)
        }
    }

    /// Next child Y in panel space (vertical parent cursor). Used for fit-slot budgets.
    pub fn content_cursor_y(&self) -> f32 {
        self.content_origin().1
    }

    /// Available cross-axis size inside the parent (for stretch / w_full).
    fn parent_inner_cross(&self) -> Option<f32> {
        let top = self.stack.last()?;
        match top.axis {
            Axis::Vertical => top
                .fixed_cross
                .map(|w| (w - 2.0 * top.pad_x).max(0.0))
                .or_else(|| {
                    // Fall back to remaining panel width from origin.
                    Some((self.panel.w_dp - top.origin[0] - top.pad_x).max(0.0))
                }),
            Axis::Horizontal => top
                .fixed_cross
                .map(|h| (h - 2.0 * top.pad_y).max(0.0))
                .or_else(|| Some((self.panel.h_dp - top.origin[1] - top.pad_y).max(0.0))),
        }
    }

    /// Available width for a leaf that wants to grow horizontally.
    fn parent_content_width(&self) -> f32 {
        let Some(top) = self.stack.last() else {
            return self.panel.w_dp;
        };
        match top.axis {
            Axis::Vertical => top
                .fixed_cross
                .map(|w| (w - 2.0 * top.pad_x).max(0.0))
                .unwrap_or_else(|| (self.panel.w_dp - top.origin[0] - top.pad_x).max(0.0)),
            Axis::Horizontal => {
                // Remaining main-axis budget after already-placed children.
                // Do not floor to 40 — narrow list-row trails / cards must report the
                // true remainder so TextCall::show can clip instead of overflowing.
                if let Some(fixed) = top.fixed_main {
                    let used = top.cursor - top.pad_x;
                    (fixed - top.pad_x - used - top.pad_x).max(0.0)
                } else {
                    (self.panel.w_dp - top.origin[0] - top.cursor).max(0.0)
                }
            }
        }
    }

    fn parent_inner_main_budget(&self) -> Option<f32> {
        let top = self.stack.last()?;
        top.fixed_main.map(|m| match top.axis {
            Axis::Vertical => (m - 2.0 * top.pad_y).max(0.0),
            Axis::Horizontal => (m - 2.0 * top.pad_x).max(0.0),
        })
    }

    fn advance_box(&mut self, w: f32, h: f32) {
        let axis = self.stack.last().map(|s| s.axis);
        match axis {
            Some(Axis::Horizontal) => self.advance_parent(w, h),
            Some(Axis::Vertical) | None => self.advance_parent(h, w),
        }
    }

    fn advance_parent(&mut self, main: f32, cross: f32) {
        let paint_len = self.paint.prims.len();
        let hit_len = self.hits.rects.len();
        if let Some(top) = self.stack.last_mut() {
            if !top.child_mains.is_empty() {
                top.cursor += top.gap;
            }
            top.cursor += main;
            top.cross_max = top.cross_max.max(cross);
            top.child_mains.push(main);
            top.child_crosses.push(cross);
            top.child_paint_ends.push(paint_len);
            top.child_hit_ends.push(hit_len);
        }
    }

    fn bump_parent_box_delta(&mut self, old: [f32; 4], new: [f32; 4]) {
        let Some(top) = self.stack.last_mut() else {
            return;
        };
        match top.axis {
            Axis::Vertical => {
                top.cursor += new[3] - old[3];
                top.cross_max = top.cross_max.max(new[2]);
                if let Some(last) = top.child_mains.last_mut() {
                    *last += new[3] - old[3];
                }
                if let Some(last) = top.child_crosses.last_mut() {
                    *last = (*last).max(new[2]);
                }
            }
            Axis::Horizontal => {
                top.cursor += new[2] - old[2];
                top.cross_max = top.cross_max.max(new[3]);
                if let Some(last) = top.child_mains.last_mut() {
                    *last += new[2] - old[2];
                }
                if let Some(last) = top.child_crosses.last_mut() {
                    *last = (*last).max(new[3]);
                }
            }
        }
    }

    fn record_range(&mut self, key: NodeKey, start: usize) {
        let count = (self.paint.prims.len() - start) as u32;
        if count > 0 {
            self.paint.ranges.push(PrimRange {
                key,
                start: start as u32,
                count,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_stack(
        &mut self,
        key: NodeKey,
        axis: Axis,
        pad_x: f32,
        pad_y: f32,
        gap: f32,
        items: Align,
        justify: Justify,
        fixed_main: Option<f32>,
        fixed_cross: Option<f32>,
    ) {
        let (ox, oy) = self.content_origin();
        let start_cursor = match axis {
            Axis::Vertical => pad_y,
            Axis::Horizontal => pad_x,
        };
        self.stack.push(StackFrame {
            axis,
            origin: [ox, oy],
            cursor: start_cursor,
            cross_max: 0.0,
            gap,
            pad_x,
            pad_y,
            items,
            justify,
            fixed_main,
            fixed_cross,
            child_mains: Vec::new(),
            child_crosses: Vec::new(),
            child_paint_ends: Vec::new(),
            child_hit_ends: Vec::new(),
            paint_start: self.paint.prims.len(),
            hit_start: self.hits.rects.len(),
            key,
        });
    }

    /// Main-axis justify when `fixed_main` is set (Center / End / Between).
    fn apply_main_axis_justify(&mut self, frame: &StackFrame, fixed_main: f32) {
        let pad_main = match frame.axis {
            Axis::Vertical => frame.pad_y,
            Axis::Horizontal => frame.pad_x,
        };
        let content_main = frame.cursor - pad_main;
        let mains_sum: f32 = frame.child_mains.iter().copied().sum();
        let inner = (fixed_main - 2.0 * pad_main).max(0.0);
        let free = (inner - content_main).max(0.0);
        let free_between = (inner - mains_sum).max(0.0);
        let n = frame.child_mains.len();
        let shift0 = match frame.justify {
            Justify::Start => 0.0,
            Justify::Center => free * 0.5,
            Justify::End => free,
            Justify::Between => 0.0,
        };
        if shift0 == 0.0 && !(matches!(frame.justify, Justify::Between) && n > 1) {
            return;
        }
        let between_gap = if matches!(frame.justify, Justify::Between) && n > 1 {
            free_between / (n as f32 - 1.0)
        } else {
            0.0
        };
        let mut deltas = Vec::with_capacity(n);
        if matches!(frame.justify, Justify::Between) && n > 1 {
            let mut old_cursor = pad_main;
            let mut new_cursor = pad_main;
            for (i, &main) in frame.child_mains.iter().enumerate() {
                if i > 0 {
                    old_cursor += frame.gap;
                    new_cursor += between_gap;
                }
                deltas.push(new_cursor - old_cursor);
                old_cursor += main;
                new_cursor += main;
            }
        } else {
            deltas.resize(n, shift0);
        }
        let mut prev_p = frame.paint_start;
        let mut prev_h = frame.hit_start;
        for (i, &end_p) in frame.child_paint_ends.iter().enumerate() {
            let dlt = deltas.get(i).copied().unwrap_or(0.0);
            if dlt.abs() > 0.0 {
                for p in &mut self.paint.prims[prev_p..end_p] {
                    match frame.axis {
                        Axis::Vertical => p.rect[1] += dlt,
                        Axis::Horizontal => p.rect[0] += dlt,
                    }
                }
                let end_h = frame
                    .child_hit_ends
                    .get(i)
                    .copied()
                    .unwrap_or(self.hits.rects.len());
                for h in &mut self.hits.rects[prev_h..end_h] {
                    match frame.axis {
                        Axis::Vertical => h.rect[1] += dlt,
                        Axis::Horizontal => h.rect[0] += dlt,
                    }
                }
            }
            prev_p = end_p;
            prev_h = frame.child_hit_ends.get(i).copied().unwrap_or(prev_h);
        }
    }

    /// Cross-axis items alignment. Uses `fixed_cross` when set, else `cross_max`
    /// so `items_center` works on auto-sized rows (chrome icons / brand + title).
    fn apply_cross_axis_items(&mut self, frame: &StackFrame) {
        if matches!(frame.items, Align::Start | Align::Stretch) || frame.child_crosses.is_empty() {
            return;
        }
        let pad_cross = match frame.axis {
            Axis::Vertical => frame.pad_x,
            Axis::Horizontal => frame.pad_y,
        };
        let inner_cross = if let Some(fixed) = frame.fixed_cross {
            (fixed - 2.0 * pad_cross).max(0.0)
        } else {
            frame.cross_max
        };
        if inner_cross <= 0.0 {
            return;
        }
        let mut prev_p = frame.paint_start;
        let mut prev_h = frame.hit_start;
        for (i, &child_cross) in frame.child_crosses.iter().enumerate() {
            let end_p = frame.child_paint_ends[i];
            let end_h = frame.child_hit_ends[i];
            let free_c = (inner_cross - child_cross).max(0.0);
            let shift_c = match frame.items {
                Align::Start | Align::Stretch => 0.0,
                Align::Center => free_c * 0.5,
                Align::End => free_c,
            };
            if shift_c.abs() > 0.0 {
                for p in &mut self.paint.prims[prev_p..end_p] {
                    match frame.axis {
                        Axis::Vertical => p.rect[0] += shift_c,
                        Axis::Horizontal => p.rect[1] += shift_c,
                    }
                }
                for h in &mut self.hits.rects[prev_h..end_h] {
                    match frame.axis {
                        Axis::Vertical => h.rect[0] += shift_c,
                        Axis::Horizontal => h.rect[1] += shift_c,
                    }
                }
            }
            prev_p = end_p;
            prev_h = end_h;
        }
    }

    fn finish_stack_inner(&mut self, advance: bool) -> [f32; 4] {
        let mut frame = self.stack.pop().expect("stack underflow");
        if let Some(fixed_main) = frame.fixed_main {
            let pad_main = match frame.axis {
                Axis::Vertical => frame.pad_y,
                Axis::Horizontal => frame.pad_x,
            };
            self.apply_main_axis_justify(&frame, fixed_main);
            frame.cursor = pad_main + (fixed_main - 2.0 * pad_main).max(0.0);
        }
        self.apply_cross_axis_items(&frame);

        let main = if let Some(fm) = frame.fixed_main {
            fm
        } else {
            frame.cursor
                + match frame.axis {
                    Axis::Vertical => frame.pad_y,
                    Axis::Horizontal => frame.pad_x,
                }
        };
        let cross = if let Some(fc) = frame.fixed_cross {
            fc
        } else {
            frame.cross_max
                + match frame.axis {
                    Axis::Vertical => 2.0 * frame.pad_x,
                    Axis::Horizontal => 2.0 * frame.pad_y,
                }
        };
        let rect = match frame.axis {
            Axis::Vertical => [frame.origin[0], frame.origin[1], cross, main],
            Axis::Horizontal => [frame.origin[0], frame.origin[1], main, cross],
        };
        self.record_range(frame.key, frame.paint_start);
        if advance {
            self.advance_box(rect[2], rect[3]);
        }
        rect
    }

    fn finish_stack(&mut self) -> [f32; 4] {
        self.finish_stack_inner(true)
    }

    /// Finish the current stack applying justify/items, without advancing the parent.
    fn finish_stack_no_advance(&mut self) -> [f32; 4] {
        self.finish_stack_inner(false)
    }

    fn emit_rect(&mut self, spec: RectSpec) {
        self.paint.prims.push(PaintPrim {
            key: spec.key,
            kind: PaintKind::Rect,
            rect: spec.rect,
            color: spec.color,
            radius_dp: spec.radius_dp,
            border_dp: spec.border_dp,
            interactive_control: spec.interactive_control,
            base_color: spec.color,
        });
        self.paint.extras.push(PaintExtra::None);
        if spec.hit {
            self.hits.rects.push(HitRect {
                key: spec.key,
                rect: spec.rect,
            });
        }
    }

    fn emit_glyph_run(&mut self, key: NodeKey, rect: [f32; 4], color: Color, extra: PaintExtra) {
        self.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect,
            color,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: color,
        });
        self.paint.extras.push(extra);
    }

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
        TextCall {
            ui: self,
            key,
            text: text.into(),
            size: TextSize::Base,
            color: TextColor::Content,
            align: Align::Start,
            min_w: 0.0,
            min_h: 0.0,
        }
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

    /// Like [`Self::button_ex`] with an optional width cap (narrow `field_with_action` rows).
    ///
    /// Also respects [`Self::button_cap_remaining`] when set by `list_row_ex` trail.
    fn button_ex_max_w(
        &mut self,
        key: NodeKey,
        text: &str,
        variant: ButtonVariant,
        max_w: Option<f32>,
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
        let fill = self.button_fill(variant);
        let interactive = !matches!(variant, ButtonVariant::Ghost);
        self.emit_rect(RectSpec {
            key,
            rect,
            color: fill,
            radius_dp: self.button_radius(variant),
            border_dp: if matches!(variant, ButtonVariant::Ghost) {
                0.0
            } else {
                self.theme.shell.control_border_t
            },
            hit: true,
            interactive_control: interactive,
        });
        let label_w = (w - 2.0 * pad_x).max(0.0).min(metrics.width);
        let label_rect = [
            ox + pad_x.min(w * 0.5),
            oy + (h - metrics.line_height) * 0.5,
            label_w,
            metrics.line_height,
        ];
        self.emit_glyph_run(
            key,
            label_rect,
            self.text_color(TextColor::Content),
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

    fn status_chip_max_w(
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
    fn new(ui: &'b mut UiBuilder<'a>, key: NodeKey, axis: Axis) -> Self {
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
    fn new(ui: &'b mut UiBuilder<'a>, key: NodeKey) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::{PointerButtons, PointerInput};
    use crate::style::TabItem;
    use crate::text::FixedAdvanceShaper;

    #[test]
    fn paint_snapshot_is_stable() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        let panel = PanelSize::new(400.0, 300.0);

        {
            let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
            ui.card(NodeKey(1), |ui| {
                ui.label(NodeKey(2), "Hello");
                ui.button(NodeKey(3), "OK");
            });
        }

        assert!(frame.paint.extras.len() == frame.paint.prims.len());
        assert!(matches!(
            frame.paint.extras[1],
            PaintExtra::Label(PaintLabel { .. })
        ));
        let btn_paint = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(3) && p.kind == PaintKind::Rect)
            .unwrap();
        let btn_hit = frame
            .hits
            .rects
            .iter()
            .find(|h| h.key == NodeKey(3))
            .unwrap();
        assert_eq!(btn_hit.rect, btn_paint.rect);
        assert_eq!(frame.hits.hit_test(20.0, 40.0), Some(NodeKey(3)));
    }

    #[test]
    fn row_advances_on_width_and_hit_matches_paint() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
            ui.row(NodeKey(1)).show(|ui| {
                ui.button(NodeKey(2), "A");
                ui.button(NodeKey(3), "B");
            });
        }

        let a = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
            .unwrap();
        let b = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(3) && p.kind == PaintKind::Rect)
            .unwrap();
        assert!(
            b.rect[0] >= a.rect[0] + a.rect[2],
            "row must advance on width; a={:?} b={:?}",
            a.rect,
            b.rect
        );
        assert!((a.rect[1] - b.rect[1]).abs() < 1e-3, "same row baseline");
    }

    #[test]
    fn column_gap_separates_header_and_title() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
            ui.column(NodeKey(1))
                .gap(6)
                .px(0)
                .py(0)
                .w_full()
                .show(|ui| {
                    ui.row(NodeKey(2))
                        .gap(3)
                        .px(0)
                        .py(0)
                        .items_center()
                        .h(36.0)
                        .show(|ui| {
                            ui.brand_mark(NodeKey(3), 36.0);
                            ui.text(NodeKey(4), "Alchemy")
                                .size(TextSize::Lg)
                                .min_h(36.0)
                                .show();
                        });
                    ui.text(NodeKey(5), "Choose where to connect")
                        .size(TextSize::Xl)
                        .show();
                });
        }
        let brand = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(3))
            .unwrap();
        let alchemy = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(4) && p.kind == PaintKind::GlyphRun)
            .unwrap();
        let title = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(5) && p.kind == PaintKind::GlyphRun)
            .unwrap();
        let gap = title.rect[1] - (brand.rect[1] + brand.rect[3]);
        let mid_delta =
            (alchemy.rect[1] + alchemy.rect[3] * 0.5) - (brand.rect[1] + brand.rect[3] * 0.5);
        assert!(gap >= 20.0, "column gap too small: {gap}");
        assert!(
            mid_delta.abs() < 1.0,
            "Alchemy box should share brand midline, delta={mid_delta}"
        );
        assert!(
            (alchemy.rect[3] - 36.0).abs() < 1e-3,
            "Alchemy paint box should match brand height"
        );
    }

    #[test]
    fn stepper_row_gaps_are_equal() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(900.0, 80.0), 0, &mut shaper);
            ui.row(NodeKey(1))
                .gap(3)
                .px(0)
                .items_center()
                .w_full()
                .h(44.0)
                .justify_between()
                .show(|ui| {
                    ui.text(NodeKey(2), "Alchemy").size(TextSize::Lg).show();
                    ui.row(NodeKey(3)).gap(3).px(0).items_center().show(|ui| {
                        for (i, label) in ["1 Server", "2 Sign in", "3 Home"].iter().enumerate() {
                            ui.text(NodeKey(70 + i as u32), *label)
                                .size(TextSize::Sm)
                                .min_w(84.0)
                                .show();
                        }
                    });
                    ui.button_ex(NodeKey(4), "EN", ButtonVariant::Neutral);
                });
        }
        let xs: Vec<(u32, f32, f32)> = [70u32, 71, 72]
            .into_iter()
            .map(|id| {
                let p = frame
                    .paint
                    .prims
                    .iter()
                    .find(|p| p.key == NodeKey(id) && p.kind == PaintKind::GlyphRun)
                    .unwrap();
                (id, p.rect[0], p.rect[2])
            })
            .collect();
        let g01 = xs[1].1 - (xs[0].1 + xs[0].2);
        let g12 = xs[2].1 - (xs[1].1 + xs[1].2);
        let min_gap = Theme::DEFAULT.space.get(3);
        assert!(
            g01 + 1e-3 >= min_gap && g12 + 1e-3 >= min_gap,
            "step gaps too small: {g01} {g12}; want >= {min_gap}; {xs:?}"
        );
        assert!(xs.iter().all(|(_, _, w)| *w >= 84.0 - 1e-3));
    }

    #[test]
    fn host_row_field_connect_geometry() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(900.0, 400.0), 0, &mut shaper);
            ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
                ui.card_ex(NodeKey(2), false, |ui| {
                    ui.field_with_action(FieldAction {
                        field_key: NodeKey(4),
                        shown: "127.0.0.1",
                        focused: false,
                        select_all: false,
                        leading_icon: Some("link"),
                        actions: &[
                            crate::FieldActionButton {
                                key: NodeKey(6),
                                label: "Advanced",
                                variant: ButtonVariant::Ghost,
                            },
                            crate::FieldActionButton {
                                key: NodeKey(5),
                                label: "Connect",
                                variant: ButtonVariant::Primary,
                            },
                        ],
                    });
                });
            });
        }
        let card = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
            .unwrap();
        let field = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(4) && p.kind == PaintKind::Rect)
            .unwrap();
        let btn = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(5) && p.kind == PaintKind::Rect)
            .unwrap();
        let card_right = card.rect[0] + card.rect[2];
        let pad = Theme::DEFAULT.space.get(2);
        assert!(
            field.rect[0] + field.rect[2] <= btn.rect[0] + 1.0,
            "field must not overlap Connect; field={:?} btn={:?}",
            field.rect,
            btn.rect
        );
        assert!(
            (btn.rect[0] + btn.rect[2] - (card_right - pad)).abs() < 1.0,
            "Connect should pack to the card's right inset; btn={:?} card_right={card_right}",
            btn.rect
        );
        assert!(
            field.rect[0] + field.rect[2] <= card_right + 1.0
                && btn.rect[0] + btn.rect[2] <= card_right + 1.0,
            "field/actions must stay inside card"
        );
    }

    #[test]
    fn field_with_action_does_not_overflow_narrow_parent() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        // Tight enough that natural Advanced(hide)+Connect exceeds parent; buttons must shrink.
        let parent_w = 200.0;
        {
            let mut ui =
                UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 80.0), 0, &mut shaper);
            ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
                ui.field_with_action(FieldAction {
                    field_key: NodeKey(4),
                    shown: "host",
                    focused: false,
                    select_all: false,
                    leading_icon: Some("link"),
                    actions: &[
                        crate::FieldActionButton {
                            key: NodeKey(6),
                            label: "Advanced (hide)",
                            variant: ButtonVariant::Ghost,
                        },
                        crate::FieldActionButton {
                            key: NodeKey(5),
                            label: "Connect",
                            variant: ButtonVariant::Primary,
                        },
                    ],
                });
            });
        }
        let field = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(4) && p.kind == PaintKind::Rect)
            .unwrap();
        let connect = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(5) && p.kind == PaintKind::Rect)
            .unwrap();
        let adv = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(6) && p.kind == PaintKind::Rect)
            .unwrap();
        let right = [field, adv, connect]
            .into_iter()
            .map(|p| p.rect[0] + p.rect[2])
            .fold(0.0_f32, f32::max);
        assert!(
            right <= parent_w + 1.0,
            "row must not exceed parent; right={right} parent={parent_w}; field={:?} adv={:?} connect={:?}",
            field.rect,
            adv.rect,
            connect.rect
        );
    }

    #[test]
    fn badge_and_status_chip_emit_pills() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 120.0), 0, &mut shaper);
            ui.row(NodeKey(1)).gap(2).px(0).show(|ui| {
                ui.badge(NodeKey(2), "Beta", BadgeTone::Accent);
                ui.status_chip(
                    NodeKey(3),
                    "All systems operational",
                    StatusChipKind::Operational,
                );
            });
        }
        let badge = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
            .unwrap();
        assert!(
            badge.radius_dp > 8.0,
            "badge should be pill-ish: {}",
            badge.radius_dp
        );
        assert!(frame.paint.extras.iter().any(|e| matches!(
            e,
            PaintExtra::Label(PaintLabel { text, .. }) if text == "All systems operational"
        )));
    }

    #[test]
    fn list_row_ex_taller_with_status() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(640.0, 200.0), 0, &mut shaper);
            ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
                ui.list_row_ex(
                    NodeKey(10),
                    ListRowSpec {
                        icon: "server",
                        title: "Official",
                        subtitle: "ops.example",
                        selected: true,
                        status: Some(("All systems operational", StatusChipKind::Operational)),
                        meta: Some("online"),
                    },
                    |ui| ui.button_ex(NodeKey(11), "Connect", ButtonVariant::Primary),
                );
            });
        }
        let row = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(10) && p.kind == PaintKind::Rect)
            .unwrap();
        assert!(
            row.rect[3] >= 64.0 - 1e-3,
            "status row must fit chip under subtitle, got {}",
            row.rect[3]
        );
        let title = frame
            .paint
            .prims
            .iter()
            .zip(&frame.paint.extras)
            .find(|(p, e)| {
                p.key == NodeKey(10)
                    && p.kind == PaintKind::GlyphRun
                    && matches!(e, PaintExtra::Label(PaintLabel { text, .. }) if text == "Official")
            })
            .map(|(p, _)| p)
            .unwrap();
        let status_chip = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(10).child(1) && p.kind == PaintKind::Rect)
            .unwrap();
        let connect = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(11) && p.kind == PaintKind::Rect)
            .unwrap();
        assert!(
            title.rect[0] + title.rect[2] <= connect.rect[0] + 1.0,
            "text column must not overlap trail; title={:?} connect={:?}",
            title.rect,
            connect.rect
        );
        assert!(
            status_chip.rect[0] + status_chip.rect[2] <= connect.rect[0] + 1.0,
            "status chip must stay left of trail; chip={:?} connect={:?}",
            status_chip.rect,
            connect.rect
        );
    }

    #[test]
    fn list_row_meta_stays_inside_narrow_trail() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        let parent_w = 100.0;
        {
            let mut ui =
                UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 160.0), 0, &mut shaper);
            ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
                ui.list_row_ex(
                    NodeKey(10),
                    ListRowSpec {
                        icon: "server",
                        title: "T",
                        subtitle: "s",
                        selected: false,
                        status: None,
                        meta: Some("1,248 online"),
                    },
                    |ui| ui.button_ex(NodeKey(11), "Go", ButtonVariant::Primary),
                );
            });
        }
        let row = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(10) && p.kind == PaintKind::Rect)
            .unwrap();
        let meta = frame
            .paint
            .prims
            .iter()
            .zip(&frame.paint.extras)
            .find(|(p, e)| {
                p.key == NodeKey(10).child(2)
                    && matches!(e, PaintExtra::Label(PaintLabel { text, .. }) if text == "1,248 online")
            })
            .map(|(p, _)| p)
            .unwrap();
        assert!(
            meta.rect[0] + meta.rect[2] <= row.rect[0] + row.rect[2] + 1.0,
            "meta must not overflow row; meta={:?} row={:?}",
            meta.rect,
            row.rect
        );
    }

    #[test]
    fn card_ex_narrow_parent_matches_parent_width() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        let parent_w = 100.0;
        {
            let mut ui =
                UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 120.0), 0, &mut shaper);
            ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
                ui.card_ex(NodeKey(2), false, |ui| {
                    ui.label(NodeKey(3), "x");
                });
            });
        }
        let card = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
            .unwrap();
        assert!(
            (card.rect[2] - parent_w).abs() < 1e-3,
            "card must not exceed parent; got {}",
            card.rect[2]
        );
    }

    #[test]
    fn list_row_narrow_parent_stays_inside() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        let parent_w = 100.0;
        // Formerly: clamp panic and/or w=max(120) overflowing the parent.
        {
            let mut ui =
                UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 120.0), 0, &mut shaper);
            ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
                ui.list_row(NodeKey(10), "server", "A", "b", false, |ui| {
                    ui.button_ex(NodeKey(12), "Delete", ButtonVariant::Neutral);
                    ui.button_ex(NodeKey(11), "Connect", ButtonVariant::Primary);
                });
            });
        }
        let row = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(10) && p.kind == PaintKind::Rect)
            .unwrap();
        assert!(
            (row.rect[2] - parent_w).abs() < 1e-3,
            "row must match parent width, got {}",
            row.rect[2]
        );
        let delete = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(12) && p.kind == PaintKind::Rect)
            .unwrap();
        let connect = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(11) && p.kind == PaintKind::Rect)
            .unwrap();
        let right = (delete.rect[0] + delete.rect[2]).max(connect.rect[0] + connect.rect[2]);
        assert!(
            right <= row.rect[0] + row.rect[2] + 1.0,
            "trailing buttons must stay in row; right={right} row={:?} delete={:?} connect={:?}",
            row.rect,
            delete.rect,
            connect.rect
        );
    }

    #[test]
    fn badge_success_differs_from_accent() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(300.0, 80.0), 0, &mut shaper);
            ui.badge(NodeKey(1), "Ok", BadgeTone::Success);
            ui.badge(NodeKey(2), "Go", BadgeTone::Accent);
        }
        let success = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(1) && p.kind == PaintKind::Rect)
            .unwrap();
        let accent = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
            .unwrap();
        assert_ne!(success.color, accent.color);
    }

    #[test]
    fn text_stores_label_extra() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(200.0, 100.0), 0, &mut shaper);
            ui.text(NodeKey(1), "Hi")
                .size(TextSize::Sm)
                .color(TextColor::Muted)
                .show();
        }
        assert!(matches!(
            &frame.paint.extras[0],
            PaintExtra::Label(PaintLabel { text, size_dp }) if text == "Hi" && (*size_dp - 14.0).abs() < 1e-3
        ));
        assert_eq!(frame.paint.prims[0].color, Theme::DEFAULT.colors.muted);
    }

    #[test]
    fn tab_strip_locked_has_no_hit() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(600.0, 80.0), 0, &mut shaper);
            ui.tab_strip(
                NodeKey(1),
                &[
                    TabItem {
                        key: NodeKey(2),
                        icon: "home",
                        label: "Home",
                        state: TabState::Locked,
                    },
                    TabItem {
                        key: NodeKey(3),
                        icon: "power",
                        label: "Exit",
                        state: TabState::Active,
                    },
                ],
            );
        }
        assert!(!frame.hits.rects.iter().any(|h| h.key == NodeKey(2)));
        assert!(frame.hits.rects.iter().any(|h| h.key == NodeKey(3)));
    }

    #[test]
    fn icon_button_emits_icon_extra() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(100.0, 100.0), 0, &mut shaper);
            ui.icon_button(NodeKey(9), "mic");
        }
        assert!(frame
            .paint
            .extras
            .iter()
            .any(|e| matches!(e, PaintExtra::Icon(PaintIcon { name: "mic" }))));
    }

    #[test]
    fn hover_retints_without_rerunning_view() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
            ui.button(NodeKey(9), "Go");
        }
        let idle = frame.theme.colors.control_idle;
        let hot = frame.theme.colors.control_hot;
        assert_eq!(frame.paint.prims[0].color, idle, "view writes idle only");

        let changed = frame.interaction.apply_pointer(
            &frame.hits,
            PointerInput {
                pos_dp: Some((5.0, 5.0)),
                buttons: PointerButtons::default(),
            },
        );
        assert!(changed);
        let keys = frame.interaction.take_retint_keys();
        frame.resolve_interactive_colors(Some(&keys));
        assert_eq!(frame.paint.prims[0].color, hot);
    }

    #[test]
    fn same_inputs_same_paint() {
        let mut a = UiFrame::new(Theme::DEFAULT);
        let mut b = UiFrame::new(Theme::DEFAULT);
        let mut shaper_a = FixedAdvanceShaper;
        let mut shaper_b = FixedAdvanceShaper;
        let panel = PanelSize::new(320.0, 240.0);
        for (frame, shaper) in [(&mut a, &mut shaper_a), (&mut b, &mut shaper_b)] {
            let mut ui = UiBuilder::begin(frame, panel, 42, shaper);
            ui.card(NodeKey(10), |ui| {
                ui.label(NodeKey(11), "Settings");
                ui.button(NodeKey(12), "Save");
            });
        }
        assert_eq!(a.paint, b.paint);
        assert_eq!(a.hits, b.hits);
    }
}
