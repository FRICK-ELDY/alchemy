//! Declarative UiBuilder — pages write structure; core owns interaction paint.

use crate::color::Color;
use crate::interaction::InteractionState;
use crate::node::NodeKey;
use crate::paint::{HitList, HitRect, PaintKind, PaintList, PaintPrim, PrimRange};
use crate::resp::PanelSize;
use crate::text::TextShaper;
use crate::theme::Theme;
use crate::tween::TweenTable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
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
    pad: f32,
    /// Start index in paint.prims when this frame opened (for range bookkeeping).
    paint_start: usize,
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
        let idle = self.theme.colors.control_idle;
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
                    idle
                };
            }
        }
    }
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

    fn gap_default(&self) -> f32 {
        self.theme.space.get(2)
    }

    fn push_stack(&mut self, key: NodeKey, axis: Axis, pad: f32, gap: f32) {
        let (ox, oy) = self.content_origin();
        self.stack.push(StackFrame {
            axis,
            origin: [ox, oy],
            cursor: pad,
            cross_max: 0.0,
            gap,
            pad,
            paint_start: self.paint.prims.len(),
            key,
        });
    }

    fn content_origin(&self) -> (f32, f32) {
        if let Some(top) = self.stack.last() {
            match top.axis {
                Axis::Vertical => (top.origin[0] + top.pad, top.origin[1] + top.cursor),
                Axis::Horizontal => (top.origin[0] + top.cursor, top.origin[1] + top.pad),
            }
        } else {
            (0.0, 0.0)
        }
    }

    /// Advance parent cursor by a child's box. `w`/`h` are always width/height;
    /// mapping to main/cross follows the parent axis.
    fn advance_box(&mut self, w: f32, h: f32) {
        let axis = self.stack.last().map(|s| s.axis);
        match axis {
            Some(Axis::Horizontal) => self.advance_parent(w, h),
            Some(Axis::Vertical) | None => self.advance_parent(h, w),
        }
    }

    fn advance_parent(&mut self, main: f32, cross: f32) {
        if let Some(top) = self.stack.last_mut() {
            if top.cursor > top.pad {
                top.cursor += top.gap;
            }
            top.cursor += main;
            top.cross_max = top.cross_max.max(cross);
        }
    }

    /// After a child already advanced `old` via [`finish_stack`], grow parent by
    /// the delta to `new` (e.g. card min-size clamp).
    fn bump_parent_box_delta(&mut self, old: [f32; 4], new: [f32; 4]) {
        let Some(top) = self.stack.last_mut() else {
            return;
        };
        match top.axis {
            Axis::Vertical => {
                top.cursor += new[3] - old[3];
                top.cross_max = top.cross_max.max(new[2]);
            }
            Axis::Horizontal => {
                top.cursor += new[2] - old[2];
                top.cross_max = top.cross_max.max(new[3]);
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

    fn finish_stack(&mut self) -> [f32; 4] {
        let frame = self.stack.pop().expect("stack underflow");
        let main = frame.cursor + frame.pad;
        let cross = frame.cross_max + 2.0 * frame.pad;
        let rect = match frame.axis {
            Axis::Vertical => [frame.origin[0], frame.origin[1], cross, main],
            Axis::Horizontal => [frame.origin[0], frame.origin[1], main, cross],
        };
        self.record_range(frame.key, frame.paint_start);
        self.advance_box(rect[2], rect[3]);
        rect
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
        });
        if spec.hit {
            self.hits.rects.push(HitRect {
                key: spec.key,
                rect: spec.rect,
            });
        }
    }

    fn emit_glyph_run(&mut self, key: NodeKey, rect: [f32; 4], color: Color) {
        self.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect,
            color,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
        });
    }

    /// Vertical stack container.
    pub fn column(&mut self, key: NodeKey, f: impl FnOnce(&mut Self)) {
        let pad = self.theme.space.get(3);
        let gap = self.gap_default();
        self.push_stack(key, Axis::Vertical, pad, gap);
        f(self);
        let _ = self.finish_stack();
    }

    /// Horizontal stack container (same advance contract as column; leaf uses [`advance_box`]).
    pub fn row(&mut self, key: NodeKey, f: impl FnOnce(&mut Self)) {
        let pad = self.theme.space.get(2);
        let gap = self.gap_default();
        self.push_stack(key, Axis::Horizontal, pad, gap);
        f(self);
        let _ = self.finish_stack();
    }

    /// Card with fill + inner column.
    pub fn card(&mut self, key: NodeKey, f: impl FnOnce(&mut Self)) {
        let pad = self.theme.space.get(3);
        let gap = self.gap_default();
        let (ox, oy) = self.content_origin();
        let paint_start = self.paint.prims.len();
        // Reserve index for bg rect; hit slot before children so children win hit_test.
        let bg_index = self.paint.prims.len();
        self.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect: [ox, oy, 0.0, 0.0],
            color: self.theme.colors.card_fill,
            radius_dp: self.theme.shell.card_radius,
            border_dp: self.theme.shell.card_border_t,
            interactive_control: false,
        });
        let hit_index = self.hits.rects.len();
        self.hits.rects.push(HitRect {
            key,
            rect: [ox, oy, 0.0, 0.0],
        });
        self.push_stack(key, Axis::Vertical, pad, gap);
        if let Some(top) = self.stack.last_mut() {
            top.origin = [ox, oy];
            // Include card background in this node's PrimRange (foundation §3.3).
            top.paint_start = paint_start;
        }
        f(self);
        let inner = self.finish_stack();
        let min = self.theme.space.get(8);
        let rect = [ox, oy, inner[2].max(min), inner[3].max(min)];
        self.paint.prims[bg_index].rect = rect;
        self.hits.rects[hit_index].rect = rect;
        if rect != inner {
            self.bump_parent_box_delta(inner, rect);
        }
    }

    /// Label (non-hit). Click / hover are not produced for labels.
    pub fn label(&mut self, key: NodeKey, text: &str) {
        let size = self.theme.text.base.max(self.theme.density.min_text_dp());
        let width = self
            .shaper
            .measure_width(text, self.theme.font_family, size);
        let height = size * 1.25;
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, width, height];
        let start = self.paint.prims.len();
        self.emit_glyph_run(key, rect, self.theme.colors.text);
        self.record_range(key, start);
        self.advance_box(width, height);
    }

    /// Button. Idle fill is written here; hover/press fills come from
    /// [`UiFrame::resolve_interactive_colors`]. Clicks arrive as [`crate::UiEvent`].
    pub fn button(&mut self, key: NodeKey, text: &str) {
        let size = self.theme.text.sm.max(self.theme.density.min_text_dp());
        let text_w = self
            .shaper
            .measure_width(text, self.theme.font_family, size);
        let pad_x = self.theme.space.get(3);
        let pad_y = self.theme.space.get(2);
        let min_h = self.theme.density.min_hit_dp();
        let w = text_w + 2.0 * pad_x;
        let h = (size * 1.25 + 2.0 * pad_y).max(min_h);
        let (ox, oy) = self.content_origin();
        let rect = [ox, oy, w, h];
        let start = self.paint.prims.len();

        self.emit_rect(RectSpec {
            key,
            rect,
            color: self.theme.colors.control_idle,
            radius_dp: self.theme.shell.control_radius,
            border_dp: self.theme.shell.control_border_t,
            hit: true,
            interactive_control: true,
        });
        let label_rect = [
            ox + pad_x,
            oy + (h - size * 1.25) * 0.5,
            text_w,
            size * 1.25,
        ];
        self.emit_glyph_run(key, label_rect, self.theme.colors.text);
        self.record_range(key, start);
        self.advance_box(w, h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::{PointerButtons, PointerInput};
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

        let lines = frame.paint.snapshot_lines();
        assert_eq!(
            lines,
            vec![
                "Rect key=1 rect=[0.00,0.00,72.00,85.50] rgba=[0.120,0.130,0.160,0.980] r=8.00 b=1.00"
                    .to_string(),
                "GlyphRun key=2 rect=[12.00,12.00,48.00,20.00] rgba=[0.920,0.930,0.950,1.000] r=0.00 b=0.00"
                    .to_string(),
                "Rect key=3 rect=[12.00,32.00,40.80,33.50] rgba=[0.140,0.160,0.200,1.000] r=6.00 b=1.00"
                    .to_string(),
                "GlyphRun key=3 rect=[24.00,40.00,16.80,17.50] rgba=[0.920,0.930,0.950,1.000] r=0.00 b=0.00"
                    .to_string(),
            ]
        );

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

        // Leaf + card each have a PrimRange covering their prims.
        assert!(frame
            .paint
            .ranges
            .iter()
            .any(|r| r.key == NodeKey(2) && r.count == 1));
        assert!(frame
            .paint
            .ranges
            .iter()
            .any(|r| r.key == NodeKey(3) && r.count == 2));
        assert!(frame
            .paint
            .ranges
            .iter()
            .any(|r| r.key == NodeKey(1) && r.start == 0 && r.count == 4));
    }

    #[test]
    fn row_advances_on_width_and_hit_matches_paint() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
            ui.row(NodeKey(1), |ui| {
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
        // Horizontal: B's x should be to the right of A's right edge (gap ≥ 0).
        assert!(
            b.rect[0] >= a.rect[0] + a.rect[2],
            "row must advance on width; a={:?} b={:?}",
            a.rect,
            b.rect
        );
        assert!((a.rect[1] - b.rect[1]).abs() < 1e-3, "same row baseline");

        let hit_a = frame
            .hits
            .rects
            .iter()
            .find(|h| h.key == NodeKey(2))
            .unwrap();
        assert_eq!(hit_a.rect, a.rect);
        assert_eq!(
            frame.hits.hit_test(a.rect[0] + 1.0, a.rect[1] + 1.0),
            Some(NodeKey(2))
        );
        assert_eq!(
            frame.hits.hit_test(b.rect[0] + 1.0, b.rect[1] + 1.0),
            Some(NodeKey(3))
        );
    }

    #[test]
    fn empty_card_min_size_advances_parent() {
        let mut frame = UiFrame::new(Theme::DEFAULT);
        let mut shaper = FixedAdvanceShaper;
        {
            let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 300.0), 0, &mut shaper);
            ui.column(NodeKey(1), |ui| {
                ui.card(NodeKey(2), |_| {});
                ui.label(NodeKey(3), "after");
            });
        }
        let card = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
            .unwrap();
        let label = frame
            .paint
            .prims
            .iter()
            .find(|p| p.key == NodeKey(3))
            .unwrap();
        let min = Theme::DEFAULT.space.get(8);
        assert!((card.rect[2] - min).abs() < 1e-3);
        assert!((card.rect[3] - min).abs() < 1e-3);
        assert!(
            label.rect[1] >= card.rect[1] + card.rect[3],
            "label must sit below min-sized card; card={:?} label={:?}",
            card.rect,
            label.rect
        );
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
