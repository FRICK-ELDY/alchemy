//! Stack layout engine (cursor advancement, justify, and cross-axis alignment) for [`UiBuilder`].

use crate::node::NodeKey;
use crate::style::{Align, Justify};

use super::frame::{Axis, StackFrame, UiBuilder};

impl<'a> UiBuilder<'a> {
    pub(super) fn content_origin(&self) -> (f32, f32) {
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
    pub(super) fn parent_inner_cross(&self) -> Option<f32> {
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
    pub(super) fn parent_content_width(&self) -> f32 {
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

    pub(super) fn parent_inner_main_budget(&self) -> Option<f32> {
        let top = self.stack.last()?;
        top.fixed_main.map(|m| match top.axis {
            Axis::Vertical => (m - 2.0 * top.pad_y).max(0.0),
            Axis::Horizontal => (m - 2.0 * top.pad_x).max(0.0),
        })
    }

    pub(super) fn advance_box(&mut self, w: f32, h: f32) {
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

    pub(super) fn bump_parent_box_delta(&mut self, old: [f32; 4], new: [f32; 4]) {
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_stack(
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

    pub(super) fn finish_stack(&mut self) -> [f32; 4] {
        self.finish_stack_inner(true)
    }

    /// Finish the current stack applying justify/items, without advancing the parent.
    pub(super) fn finish_stack_no_advance(&mut self) -> [f32; 4] {
        self.finish_stack_inner(false)
    }
}
