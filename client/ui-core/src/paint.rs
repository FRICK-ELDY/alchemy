//! PaintList / HitList — same nodes feed both (foundation P3).
//!
//! # PrimRange nesting
//! Parent containers (card / column / row) record a range that **spans child prims**.
//! Leaf widgets also record their own ranges. Hosts doing GPU `write_buffer` must
//! either write **leaf ranges only**, or write a parent range **once** — walking
//! every entry in [`PaintList::ranges`] blindly double-writes overlapping spans.
//!
//! # Extras
//! [`PaintList::extras`] is index-aligned with [`PaintList::prims`]. Label / icon /
//! brand-mark payloads live here so geometry stays in [`PaintPrim`].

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
    /// Idle / variant fill restored when not hovered or pressed.
    pub base_color: Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintKind {
    /// Filled rounded rect (shell / card / control).
    Rect,
    /// Glyph run — atlas UV / string filled via [`PaintExtra::Label`] or icon name.
    GlyphRun,
    /// Zero-String numeric field; host sidecar supplies value (x0103).
    DirectNumber,
}

/// Text payload for a [`PaintKind::GlyphRun`] (host pack / ui-text).
#[derive(Clone, Debug, PartialEq)]
pub struct PaintLabel {
    pub text: String,
    pub size_dp: f32,
}

/// Icon name for a [`PaintKind::GlyphRun`]. Host maps to IconId.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaintIcon {
    pub name: &'static str,
}

/// Per-prim sidecar, parallel to [`PaintList::prims`].
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PaintExtra {
    #[default]
    None,
    Label(PaintLabel),
    Icon(PaintIcon),
    BrandMark,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlRole {
    /// Non-interactive or legacy prim (falls back to `control_hot` / `control_press`).
    #[default]
    None,
    /// Standard neutral button / interactive control.
    Neutral,
    /// Primary accent CTA (retints via `accent_hot` / `accent_press`, keeping `on_accent` contrast).
    Primary,
    /// Danger-tinted interactive control.
    Danger,
    /// Text-only ghost control (subtle wash on hover/press).
    Ghost,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintList {
    pub prims: Vec<PaintPrim>,
    /// Index-aligned with [`Self::prims`].
    pub extras: Vec<PaintExtra>,
    pub ranges: Vec<PrimRange>,
    /// Optional SoA sidecar: interactive control role per prim (s-986).
    pub control_roles: Vec<ControlRole>,
    /// Optional SoA sidecar: explicit border color override (e.g. `focus_ring` · s-986).
    pub border_colors: Vec<Option<Color>>,
    /// Optional SoA sidecar: idle border thickness restored when focus leaves (s-986).
    pub base_border_dp: Vec<f32>,
}

impl PaintList {
    pub fn clear(&mut self) {
        self.prims.clear();
        self.extras.clear();
        self.ranges.clear();
        self.control_roles.clear();
        self.border_colors.clear();
        self.base_border_dp.clear();
    }

    /// Keep [`Self::extras`] length ≥ [`Self::prims`] (host paths that push prims only).
    pub fn sync_extras(&mut self) {
        while self.extras.len() < self.prims.len() {
            self.extras.push(PaintExtra::None);
        }
    }

    /// Ensure SoA state sidecars (`control_roles`, `border_colors`, `base_border_dp`) match `prims.len()`.
    pub fn sync_state_sidecars(&mut self) {
        let len = self.prims.len();
        if self.control_roles.len() < len {
            self.control_roles.resize(len, ControlRole::None);
        }
        if self.border_colors.len() < len {
            self.border_colors.resize(len, None);
        }
        while self.base_border_dp.len() < len {
            let idx = self.base_border_dp.len();
            self.base_border_dp.push(self.prims[idx].border_dp);
        }
    }

    /// Explicit border color override for prim `index` (e.g. `Some(theme.colors.focus_ring)`).
    #[inline]
    pub fn border_color(&self, index: usize) -> Option<Color> {
        self.border_colors.get(index).copied().flatten()
    }

    /// Interactive control role for prim `index`.
    #[inline]
    pub fn control_role(&self, index: usize) -> ControlRole {
        self.control_roles
            .get(index)
            .copied()
            .unwrap_or(ControlRole::None)
    }

    /// Stable fingerprint for snapshot tests (no floats-as-bits surprises beyond Debug).
    pub fn snapshot_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(self.prims.len());
        for (i, p) in self.prims.iter().enumerate() {
            let mut line = format!(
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
            );
            match self.extras.get(i).unwrap_or(&PaintExtra::None) {
                PaintExtra::None => {}
                PaintExtra::Label(l) => {
                    line.push_str(&format!(" label={:?} size={:.1}", l.text, l.size_dp));
                }
                PaintExtra::Icon(ic) => {
                    line.push_str(&format!(" icon={}", ic.name));
                }
                PaintExtra::BrandMark => {
                    line.push_str(" brand_mark");
                }
            }
            lines.push(line);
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
