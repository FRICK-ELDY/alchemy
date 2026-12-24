//! Paint layout data model, append composition, and canvas/board coordinate helpers.

#[cfg(test)]
use alchemy_ui_core::PrimRange;
use alchemy_ui_core::{Color as UiColor, NodeKey, PaintList};

use super::super::layout::{Color, Rect, WidgetId};

/// Per-draw sidecar, **index-aligned** with [`PaintList::prims`] / draw order (`NodeKey.0`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawMeta {
    /// Optional scissor in canvas xywh (from `DrawCmd::Label` / `Icon`).
    /// `None` → full panel at pack time (matches CPU blit when clip is absent).
    pub clip: Option<[f32; 4]>,
    pub label: Option<LabelRun>,
    pub icon: Option<&'static str>,
    /// When set, pack emits [`UiPrimKind::DirectNumber`] (Spatial Lens · x0103).
    pub direct_number: Option<DirectNumberRun>,
    /// Official Alchemy mark → [`UiPrimKind::ImageQuad`] (x0137).
    pub brand_mark: bool,
    /// Dynamic catalog thumbnail atlas UV `[u0, v0, u1, v1]` → [`UiPrimKind::ImageQuad`] (flags=1 · s-992).
    pub thumbnail_uv: Option<[f32; 4]>,
    /// Override RoundedBox payload (`radius` / `border_t` / `glow`); `None` → paint radius/border.
    pub rounded_payload: Option<[u32; 4]>,
    /// GPU `border_rgba`; `None` → 0.
    pub border_rgba: Option<u32>,
    /// Glyph advance scale; `None` → [`DASH_ADVANCE_SCALE`].
    pub advance_scale: Option<f32>,
}

/// Label payload: static literals avoid per-frame `String` alloc (Lens · x0103).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LabelText {
    Static(&'static str),
    Owned(String),
    /// Shared immutable text (`Arc` clone per frame; no heap alloc on pack · I-1 Name field).
    Shared(std::sync::Arc<str>),
}

impl LabelText {
    #[inline]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Static(s) => s,
            Self::Owned(s) => s.as_str(),
            Self::Shared(s) => s,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LabelRun {
    pub text: LabelText,
    pub scale: f32,
}

/// Zero-String numeric field sidecar (x0103).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DirectNumberRun {
    pub value: f64,
    pub decimals: u8,
}

/// Hit target in canvas xywh. Dash chrome / enter / page views use this for input.
/// Desktop snaps these rects in place with paint (x00fa).
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptedHit {
    pub widget: WidgetId,
    pub rect: [f32; 4],
}

/// GPU prim span for one paint node after expansion (GlyphRun → N MsdfGlyphs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuPrimSpan {
    pub key: NodeKey,
    pub start: u32,
    pub count: u32,
}

/// Paint + hit layout for Dash / Context radial views.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdaptedLayout {
    pub paint: PaintList,
    /// Parallel to `paint.prims` (same length, same order).
    pub meta: Vec<DrawMeta>,
    pub hits: Vec<AdaptedHit>,
}

impl AdaptedLayout {
    pub fn clear(&mut self) {
        self.paint.clear();
        self.meta.clear();
        self.hits.clear();
    }
}

/// Append `src` into `dst`, rebasing paint keys so the combined layout stays unique.
#[cfg(test)]
pub fn append_adapted_layout(dst: &mut AdaptedLayout, src: &AdaptedLayout) {
    debug_assert_eq!(
        src.paint.prims.len(),
        src.meta.len(),
        "AdaptedLayout paint/meta length mismatch on append"
    );
    let key_base = dst.paint.prims.len() as u32;
    let prim_start = dst.paint.prims.len() as u32;
    let mut src_extras = src.paint.extras.clone();
    while src_extras.len() < src.paint.prims.len() {
        src_extras.push(alchemy_ui_core::PaintExtra::None);
    }
    for ((prim, meta), extra) in src.paint.prims.iter().zip(&src.meta).zip(src_extras.iter()) {
        let mut prim = prim.clone();
        prim.key = NodeKey::new(prim.key.0 + key_base);
        dst.paint.prims.push(prim);
        dst.paint.extras.push(extra.clone());
        dst.meta.push(meta.clone());
    }
    for range in &src.paint.ranges {
        dst.paint.ranges.push(PrimRange {
            key: NodeKey::new(range.key.0 + key_base),
            start: prim_start + range.start,
            count: range.count,
        });
    }
    dst.hits.extend(src.hits.iter().cloned());
}

#[inline]
pub(super) fn rect_xywh(r: Rect) -> [f32; 4] {
    [r.x, r.y, r.w, r.h]
}

#[inline]
pub(crate) fn to_ui_color(c: Color) -> UiColor {
    UiColor::new(c.r, c.g, c.b, c.a)
}

/// Canvas top-left rect → board bottom-left `[x, y, w, h]`.
#[inline]
pub fn flip_y(rect: [f32; 4], panel_h: f32) -> [f32; 4] {
    [rect[0], panel_h - rect[1] - rect[3], rect[2], rect[3]]
}

/// Snap one canvas xywh rect to the integer pixel grid (Desktop · x00fa / x0101).
#[inline]
pub fn snap_xywh_pixels(rect: &mut [f32; 4]) {
    let x0 = rect[0].round();
    let y0 = rect[1].round();
    let x1 = (rect[0] + rect[2]).round();
    let y1 = (rect[1] + rect[3]).round();
    rect[0] = x0;
    rect[1] = y0;
    rect[2] = (x1 - x0).max(1.0);
    rect[3] = (y1 - y0).max(1.0);
}

/// Align paint rects, clips, and hit rects to integer canvas pixels for Desktop.
#[cfg(test)]
pub fn snap_adapted_layout_pixels(adapted: &mut AdaptedLayout) {
    for prim in &mut adapted.paint.prims {
        snap_xywh_pixels(&mut prim.rect);
    }
    for meta in &mut adapted.meta {
        if let Some(clip) = meta.clip.as_mut() {
            snap_xywh_pixels(clip);
        }
    }
    for hit in &mut adapted.hits {
        snap_xywh_pixels(&mut hit.rect);
    }
}
