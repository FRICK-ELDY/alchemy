//! PaintList / HitList — same nodes feed both (foundation P3).
//!
//! # PrimRange nesting
//! Parent containers (card / column / row) record a range that **spans child prims**.
//! Leaf widgets also record their own ranges. Hosts doing GPU `write_buffer` must
//! either write **leaf ranges only**, or write a parent range **once** — walking
//! every entry in [`PaintList::ranges`] blindly double-writes overlapping spans.

use crate::color::Color;
use crate::node::NodeKey;

/// One drawable prim in panel dp space.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintPrim {
    pub key: NodeKey,
    pub kind: PaintKind,
    /// x, y, w, h in dp.
    pub rect: [f32; 4],
    pub color: Color,
    pub radius_dp: f32,
    pub border_dp: f32,
    /// When true, [`crate::UiFrame::resolve_interactive_colors`] drives fill from
    /// hover/press (foundation: hover does not re-run `view`).
    pub interactive_control: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintKind {
    /// Filled rounded rect (shell / card / control).
    Rect,
    /// Glyph run placeholder — atlas UV filled by ui-text later.
    GlyphRun,
    /// Zero-String numeric field; host sidecar supplies value (x0103).
    DirectNumber,
}

/// Half-open prim span for one node: indices `[start, start + count)`.
///
/// Parent ranges may nest over children — see module docs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimRange {
    pub key: NodeKey,
    pub start: u32,
    pub count: u32,
}

impl PrimRange {
    #[inline]
    pub fn end(self) -> u32 {
        self.start.saturating_add(self.count)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintList {
    pub prims: Vec<PaintPrim>,
    pub ranges: Vec<PrimRange>,
}

impl PaintList {
    pub fn clear(&mut self) {
        self.prims.clear();
        self.ranges.clear();
    }

    /// Stable fingerprint for snapshot tests (no floats-as-bits surprises beyond Debug).
    pub fn snapshot_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(self.prims.len());
        for p in &self.prims {
            lines.push(format!(
                "{:?} key={} rect=[{:.2},{:.2},{:.2},{:.2}] rgba=[{:.3},{:.3},{:.3},{:.3}] r={:.2} b={:.2}",
                p.kind,
                p.key.0,
                p.rect[0],
                p.rect[1],
                p.rect[2],
                p.rect[3],
                p.color.rgba[0],
                p.color.rgba[1],
                p.color.rgba[2],
                p.color.rgba[3],
                p.radius_dp,
                p.border_dp,
            ));
        }
        lines
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitRect {
    pub key: NodeKey,
    /// x, y, w, h in dp — must match the interactive paint rect.
    pub rect: [f32; 4],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HitList {
    pub rects: Vec<HitRect>,
}

impl HitList {
    pub fn clear(&mut self) {
        self.rects.clear();
    }

    /// Top-most (last) hit wins.
    pub fn hit_test(&self, x_dp: f32, y_dp: f32) -> Option<NodeKey> {
        for h in self.rects.iter().rev() {
            let [x, y, w, hgt] = h.rect;
            if x_dp >= x && y_dp >= y && x_dp < x + w && y_dp < y + hgt {
                return Some(h.key);
            }
        }
        None
    }
}
