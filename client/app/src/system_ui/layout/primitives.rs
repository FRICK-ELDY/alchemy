//! 2D geometry, color, and retained draw/hit tree primitives for `system_ui`.

use super::WidgetId;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    /// Axis-aligned intersection; `None` if empty.
    pub fn intersect(self, other: Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.w).min(other.x + other.w);
        let y1 = (self.y + self.h).min(other.y + other.h);
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }
}

#[derive(Clone, Debug)]
pub enum DrawCmd {
    Rect {
        rect: Rect,
        color: Color,
    },
    Icon {
        rect: Rect,
        name: &'static str,
        /// Optional scissor (canvas pixels); applied at rasterize.
        clip: Option<Rect>,
    },
    Label {
        rect: Rect,
        text: String,
        color: Color,
        scale: f32,
        /// Optional scissor (canvas pixels); applied at rasterize.
        clip: Option<Rect>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct LayoutTree {
    pub draws: Vec<DrawCmd>,
    /// Later entries are front-most for hit testing.
    pub hits: Vec<(WidgetId, Rect)>,
    /// Optional scissor for subsequent draws / hits (Settings scroll panel, etc.).
    pub clip: Option<Rect>,
}

impl LayoutTree {
    pub fn clear(&mut self) {
        self.draws.clear();
        self.hits.clear();
        self.clip = None;
    }

    pub fn push_rect(&mut self, rect: Rect, color: Color) {
        let rect = match self.clip {
            Some(clip) => match rect.intersect(clip) {
                Some(r) => r,
                None => return,
            },
            None => rect,
        };
        self.draws.push(DrawCmd::Rect { rect, color });
    }

    pub fn push_icon(&mut self, rect: Rect, name: &'static str) {
        if let Some(clip) = self.clip {
            if rect.intersect(clip).is_none() {
                return;
            }
        }
        self.draws.push(DrawCmd::Icon {
            rect,
            name,
            clip: self.clip,
        });
    }

    pub fn push_label(&mut self, rect: Rect, text: impl Into<String>, color: Color, scale: f32) {
        if let Some(clip) = self.clip {
            if rect.intersect(clip).is_none() {
                return;
            }
        }
        self.draws.push(DrawCmd::Label {
            rect,
            text: text.into(),
            color,
            scale,
            clip: self.clip,
        });
    }

    pub fn register_hit(&mut self, id: WidgetId, rect: Rect) {
        let rect = match self.clip {
            Some(clip) => match rect.intersect(clip) {
                Some(r) => r,
                None => return,
            },
            None => rect,
        };
        self.hits.push((id, rect));
    }

    /// Front-most (last registered overlapping) wins.
    pub fn hit_test(&self, px: f32, py: f32) -> Option<WidgetId> {
        self.hits
            .iter()
            .rev()
            .find(|(_, r)| r.contains(px, py))
            .map(|(id, _)| *id)
    }
}
