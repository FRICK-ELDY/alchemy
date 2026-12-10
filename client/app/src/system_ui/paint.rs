//! Dash / LayoutTree paint → PaintList → GpuUiPrim (x00f8 S2 / foundation F2·F4 / x00ff / x0100).
//!
//! Guarantees: pure conversion; Rect / Label / Icon; **scissor `clip` preserved** into GPU
//! `clip_rect`; ASCII Tier-1 via `alchemy_ui_text`; Tier2 when given a
//! [`alchemy_ui_text::Tier2Atlas`] (x00fe); GPU prim spans for S4 partial upload;
//! [`append_adapted_layout`] to compose chrome + page (x00ff).
//!
//! Dash chrome / enter / page and Context radial build [`AdaptedLayout`] directly via
//! [`AdaptedViewBuilder`] (x0100). Spatial Lens uses the same path with DirectNumber /
//! glass payload sidecars (x0103). [`adapt_layout_tree`] remains for tests / LayoutTree fixtures.
//!
//! Non-guarantees:
//! - **PNG icon atlas** — only [`IconId`]-mapped names (`close` / `link` / `server` / …)
//!   get MSDF; other Dash PNG names stay muted flat rect placeholders
//! - PaintList `PrimRange` == GPU prim count (GlyphRun expands; see [`GpuPrimSpan`])
//!
//! Dash chrome+page GPU pack skips CPU paint on clean frames via [`crate::system_ui::DashPackKey`]
//! (issue #316). Dash and boards use separate Tier2 atlases so KB/Context `begin_frame`
//! cannot unpin Dash CJK. Context / KB / candidates still pack every time they draw.
//!
//! # Hit input (F4 / x00ff)
//! Dash chrome / enter / page: [`AdaptedHit`] on [`AdaptedLayout`]. [`SystemUi`] merges page
//! then chrome (reverse within each); enter clears the page overlay so Cancel stays on top.
//!
//! # Coordinates
//! Canvas space is **top-left / y-down**. `GpuUiPrim` boards are **bottom-left / y-up**.
//! [`pack_paint_to_gpu`] flips Y with panel size.
//!
//! # Radii
//! [`AdaptedViewBuilder::push_rect`] uses **radius 0** (flat). Prefer
//! [`AdaptedViewBuilder::push_rect_styled`] with G0 `card_payload` / `control_payload`
//! for Dash content glass (x0130).

#![forbid(unsafe_code)]

use alchemy_ui_core::{Color as UiColor, NodeKey, PaintKind, PaintList, PaintPrim, PrimRange};

use crate::spatial_lens::glass::{MUTED, TEXT};
use alchemy_ui_text::Tier2Atlas;

use crate::spatial_lens::Tier2GpuSlot;

use crate::spatial_lens::msdf::{
    flags_for_size, msdf_glyph_payload, push_ascii_glyphs, uv_for_icon, AsciiGlyphBlit, IconId,
    DASH_ADVANCE_SCALE,
};
use crate::spatial_lens::prim::{
    pack_direct_number, pack_panel_kind, rounded_box_payload, GpuUiPrim, UiPrimKind,
};

use super::layout::{Color, Rect, WidgetId};
#[cfg(test)]
use super::layout::{DrawCmd, LayoutTree};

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

/// Thin host-side builder for [`AdaptedLayout`] paint + optional hits (Dash / Context · x0100).
///
/// Guarantees: one `PaintPrim` + `DrawMeta` + `PrimRange` per push; keys are contiguous from 0
/// after [`Self::new`]. Clip scopes via [`Self::with_clip`]. Dash-only widgets (fields) stay
/// in the caller; this type holds the shared paint contract only.
pub struct AdaptedViewBuilder<'a> {
    out: &'a mut AdaptedLayout,
    clip: Option<Rect>,
    next_key: u32,
}

impl<'a> AdaptedViewBuilder<'a> {
    pub fn new(out: &'a mut AdaptedLayout) -> Self {
        out.clear();
        Self {
            out,
            clip: None,
            next_key: 0,
        }
    }

    fn next_key(&mut self) -> NodeKey {
        let key = NodeKey::new(self.next_key);
        self.next_key = self.next_key.saturating_add(1);
        key
    }

    pub fn push_rect(&mut self, rect: Rect, color: Color) {
        self.push_rect_styled(rect, color, None, None);
    }

    /// Rect with optional G0 RoundedBox payload / border (x0130).
    ///
    /// Uses [`Self::next_key`] (unlike [`Self::push_rect_bound`], which takes a fixed binding).
    pub fn push_rect_styled(
        &mut self,
        rect: Rect,
        color: Color,
        rounded_payload: Option<[u32; 4]>,
        border_rgba: Option<u32>,
    ) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect: rect_xywh(rect),
            color: to_ui_color(color),
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: to_ui_color(color),
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            rounded_payload,
            border_rgba,
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    /// Push a label run. Skips empty or whitespace-only text (just like clipped-out
    /// rects) so blank fields do not fall back to a solid placeholder rect at pack time.
    pub fn push_label(&mut self, rect: Rect, text: impl Into<String>, color: Color, scale: f32) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect: rect_xywh(rect),
            color: to_ui_color(color),
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: to_ui_color(color),
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            label: Some(LabelRun {
                text: LabelText::Owned(text),
                scale,
            }),
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    pub fn push_icon(&mut self, rect: Rect, name: &'static str) {
        // Default chrome tone (mapped icons used to force TEXT at pack · x0141).
        let t = TEXT.rgba;
        self.push_icon_colored(rect, name, Color::rgba(t[0], t[1], t[2], t[3]));
    }

    /// Icon with explicit tint and explicit `binding_id` (0 = decorative for Spatial Lens).
    pub fn push_icon_bound(
        &mut self,
        binding_id: u32,
        rect: Rect,
        name: &'static str,
        color: Color,
    ) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        let key = NodeKey(binding_id);
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect: rect_xywh(rect),
            color: to_ui_color(color),
            radius_dp: 0.0,
            border_dp: 0.0,
            // Only hit-bearing icons (binding_id != 0) participate in hover fill resolution.
            interactive_control: binding_id != 0,
            base_color: to_ui_color(color),
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            icon: Some(name),
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    /// Icon with explicit tint (locked tabs use MUTED · x0141).
    pub fn push_icon_colored(&mut self, rect: Rect, name: &'static str, color: Color) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect: rect_xywh(rect),
            color: to_ui_color(color),
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: to_ui_color(color),
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            icon: Some(name),
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    /// Official Alchemy mark (full-color ImageQuad · x0137).
    #[allow(dead_code)] // Step1 uses UiBuilder::brand_mark; kept for AdaptedViewBuilder pages/tests.
    pub fn push_brand_mark(&mut self, rect: Rect) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        let key = self.next_key();
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect: rect_xywh(rect),
            color: TEXT,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: TEXT,
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            brand_mark: true,
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    /// Rect with explicit binding key + optional glass payload / border (Spatial Lens · x0103).
    pub fn push_rect_bound(
        &mut self,
        binding: u32,
        rect: Rect,
        color: Color,
        rounded_payload: Option<[u32; 4]>,
        border_rgba: Option<u32>,
    ) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        let key = NodeKey::new(binding);
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::Rect,
            rect: rect_xywh(rect),
            color: to_ui_color(color),
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: to_ui_color(color),
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            rounded_payload,
            border_rgba,
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    /// DirectNumber field with binding key (Spatial Lens · x0103).
    ///
    /// Invariant: [`PaintKind::DirectNumber`] iff `meta.direct_number` is `Some`.
    pub fn push_direct_number(
        &mut self,
        binding: u32,
        rect: Rect,
        color: Color,
        value: f64,
        decimals: u8,
    ) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        let key = NodeKey::new(binding);
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::DirectNumber,
            rect: rect_xywh(rect),
            color: to_ui_color(color),
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: to_ui_color(color),
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            direct_number: Some(DirectNumberRun { value, decimals }),
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    /// ASCII label with binding key and optional Lens advance scale (decoration · x0103).
    ///
    /// Prefer [`LabelText::Static`] for fixed glyphs so packs do not allocate per frame.
    pub fn push_label_bound(
        &mut self,
        binding: u32,
        rect: Rect,
        text: LabelText,
        color: Color,
        scale: f32,
        advance_scale: Option<f32>,
    ) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        if text.as_str().trim().is_empty() {
            return;
        }
        let key = NodeKey::new(binding);
        let start = self.out.paint.prims.len() as u32;
        self.out.paint.prims.push(PaintPrim {
            key,
            kind: PaintKind::GlyphRun,
            rect: rect_xywh(rect),
            color: to_ui_color(color),
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: to_ui_color(color),
        });
        self.out
            .paint
            .extras
            .push(alchemy_ui_core::PaintExtra::None);
        self.out.meta.push(DrawMeta {
            clip: self.clip.map(rect_xywh),
            label: Some(LabelRun { text, scale }),
            advance_scale,
            ..Default::default()
        });
        self.out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }

    pub fn register_hit(&mut self, widget: WidgetId, rect: Rect) {
        let rect = match self.clip_rect(rect) {
            Some(rect) => rect,
            None => return,
        };
        self.out.hits.push(AdaptedHit {
            widget,
            rect: rect_xywh(rect),
        });
    }

    pub fn with_clip(&mut self, clip: Rect, f: impl FnOnce(&mut Self)) {
        let prev = self.clip;
        self.clip = Some(clip);
        f(self);
        self.clip = prev;
    }

    fn clip_rect(&self, rect: Rect) -> Option<Rect> {
        match self.clip {
            Some(clip) => rect.intersect(clip),
            None => Some(rect),
        }
    }
}

/// Convert `LayoutTree` → PaintList + index-aligned meta + widget hits. Does not flip Y.
/// Production Dash / Context paths build [`AdaptedLayout`] directly; this remains for tests.
#[cfg(test)]
pub fn adapt_layout_tree(tree: &LayoutTree, out: &mut AdaptedLayout) {
    out.clear();
    for (i, cmd) in tree.draws.iter().enumerate() {
        let key = NodeKey::new(i as u32);
        let start = out.paint.prims.len() as u32;
        match cmd {
            DrawCmd::Rect { rect, color } => {
                out.paint.prims.push(PaintPrim {
                    key,
                    kind: PaintKind::Rect,
                    rect: rect_xywh(*rect),
                    color: to_ui_color(*color),
                    radius_dp: 0.0,
                    border_dp: 0.0,
                    interactive_control: false,
                    base_color: to_ui_color(*color),
                });
                out.paint.extras.push(alchemy_ui_core::PaintExtra::None);
                out.meta.push(DrawMeta::default());
            }
            DrawCmd::Label {
                rect,
                text,
                color,
                scale,
                clip,
            } => {
                out.paint.prims.push(PaintPrim {
                    key,
                    kind: PaintKind::GlyphRun,
                    rect: rect_xywh(*rect),
                    color: to_ui_color(*color),
                    radius_dp: 0.0,
                    border_dp: 0.0,
                    interactive_control: false,
                    base_color: to_ui_color(*color),
                });
                out.paint.extras.push(alchemy_ui_core::PaintExtra::None);
                out.meta.push(DrawMeta {
                    clip: clip.map(rect_xywh),
                    label: Some(LabelRun {
                        text: LabelText::Owned(text.clone()),
                        scale: *scale,
                    }),
                    ..Default::default()
                });
            }
            DrawCmd::Icon { rect, name, clip } => {
                // GlyphRun so snapshots / S4 ranges treat icons like text runs, not panels.
                // Default TEXT (LayoutTree has no tint); locked chrome uses push_icon_colored (x0141).
                out.paint.prims.push(PaintPrim {
                    key,
                    kind: PaintKind::GlyphRun,
                    rect: rect_xywh(*rect),
                    color: TEXT,
                    radius_dp: 0.0,
                    border_dp: 0.0,
                    interactive_control: false,
                    base_color: TEXT,
                });
                out.paint.extras.push(alchemy_ui_core::PaintExtra::None);
                out.meta.push(DrawMeta {
                    clip: clip.map(rect_xywh),
                    icon: Some(*name),
                    ..Default::default()
                });
            }
        }
        out.paint.ranges.push(PrimRange {
            key,
            start,
            count: 1,
        });
    }
    debug_assert_eq!(out.paint.prims.len(), out.meta.len());

    for (id, rect) in &tree.hits {
        out.hits.push(AdaptedHit {
            widget: *id,
            rect: rect_xywh(*rect),
        });
    }
}

/// Append `src` into `dst`, rebasing paint keys so the combined layout stays unique.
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

/// Pack adapted paint into `GpuUiPrim`s (board y-up). Fills `spans` with GPU ranges per paint node.
///
/// - Label: **entire** string ASCII → Tier1 MsdfGlyphs; else if `tier2` is `Some`, Tier2
///   dynamic atlas glyphs (x00fe); else one placeholder rect
/// - Icon: [`map_dash_icon`] hit → MsdfGlyph with [`TEXT`]; else muted flat rect (PNG atlas not in S2)
/// - `clip: None` → **full panel** scissor (CPU `font` / blit when clip is absent)
/// - `clip: Some` → that canvas xywh, flipped to board minmax
/// - Mixed labels (e.g. `"Hi日本語"`) intentionally use the **full** Tier2 raster path
///   (not Tier1 MSDF for the ASCII half) so one atlas/shaper owns the run
/// - Tier2 pin epoch: caller must have invoked [`Tier2Atlas::begin_frame`] on **that**
///   atlas once this render frame before packing it
pub fn pack_paint_to_gpu(
    adapted: &AdaptedLayout,
    panel_width_px: f32,
    panel_height_px: f32,
    panel_index: u16,
    out: &mut Vec<GpuUiPrim>,
    spans: &mut Vec<GpuPrimSpan>,
    mut tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
) {
    out.clear();
    spans.clear();
    assert_eq!(
        adapted.paint.prims.len(),
        adapted.meta.len(),
        "AdaptedLayout paint/meta length mismatch"
    );
    let panel_w = panel_width_px.max(1.0);
    let panel_h = panel_height_px.max(1.0);
    let panel_clip_xywh = [0.0, 0.0, panel_w, panel_h];

    for (prim, meta) in adapted.paint.prims.iter().zip(&adapted.meta) {
        let board_rect = flip_y(prim.rect, panel_h);
        let clip_xywh = meta.clip.unwrap_or(panel_clip_xywh);
        let clip = flip_y_clip(clip_xywh, panel_h);
        let gpu_start = out.len() as u32;

        match prim.kind {
            PaintKind::DirectNumber => {
                let Some(dn) = meta.direct_number else {
                    debug_assert!(
                        false,
                        "PaintKind::DirectNumber requires meta.direct_number; skipping"
                    );
                    continue;
                };
                out.push(GpuUiPrim {
                    rect: board_rect,
                    clip_rect: clip,
                    payload: pack_direct_number(dn.value, dn.decimals),
                    panel_and_kind: pack_panel_kind(panel_index, UiPrimKind::DirectNumber, 0),
                    color_rgba: prim.color.packed(),
                    border_rgba: meta.border_rgba.unwrap_or(0),
                    binding_id: prim.key.0,
                });
            }
            PaintKind::Rect => {
                debug_assert!(
                    meta.direct_number.is_none(),
                    "Rect paint must not carry direct_number sidecar"
                );
                if meta.brand_mark {
                    out.push(GpuUiPrim {
                        rect: board_rect,
                        clip_rect: clip,
                        payload: crate::spatial_lens::brand::brand_mark_payload(),
                        panel_and_kind: pack_panel_kind(panel_index, UiPrimKind::ImageQuad, 0),
                        color_rgba: prim.color.packed(),
                        border_rgba: 0,
                        binding_id: prim.key.0,
                    });
                } else {
                    let payload = meta.rounded_payload.unwrap_or_else(|| {
                        rounded_box_payload(prim.radius_dp, prim.border_dp, 0.0)
                    });
                    let color_rgba = prim.color.packed();
                    let border_rgba = meta.border_rgba.unwrap_or(0);
                    let fill_alpha = (color_rgba >> 24) & 0xff;
                    let border_alpha = (border_rgba >> 24) & 0xff;
                    if fill_alpha != 0 || border_alpha != 0 {
                        let is_flat = payload[0] == 0
                            && payload[1] == 0
                            && payload[2] == 0
                            && border_alpha == 0;
                        let kind = if is_flat {
                            UiPrimKind::FlatRect
                        } else {
                            UiPrimKind::RoundedBox
                        };
                        out.push(GpuUiPrim {
                            rect: board_rect,
                            clip_rect: clip,
                            payload,
                            panel_and_kind: pack_panel_kind(panel_index, kind, 0),
                            color_rgba,
                            border_rgba,
                            binding_id: prim.key.0,
                        });
                    }
                }
            }
            PaintKind::GlyphRun => {
                if let Some(name) = meta.icon {
                    if let Some(id) = map_dash_icon(name) {
                        let uv = uv_for_icon(id);
                        let icon_h = board_rect[3].max(1.0);
                        let flags = flags_for_size(icon_h);
                        out.push(GpuUiPrim {
                            rect: board_rect,
                            clip_rect: clip,
                            payload: msdf_glyph_payload(uv),
                            panel_and_kind: pack_panel_kind(
                                panel_index,
                                UiPrimKind::MsdfGlyph,
                                flags,
                            ),
                            // Honor push_icon_colored tint (locked MUTED · x0141).
                            color_rgba: prim.color.packed(),
                            border_rgba: 0,
                            binding_id: prim.key.0,
                        });
                    } else {
                        // Unmapped Dash PNG icons → flat muted rect until icon atlas path exists.
                        out.push(placeholder_rect(
                            panel_index,
                            board_rect,
                            clip,
                            MUTED.packed(),
                            prim.key.0,
                        ));
                    }
                } else if let Some(label) = &meta.label {
                    if label_is_tier1_ascii(label.text.as_str()) {
                        // Keep host scale (size_dp/12); do not floor at 1.0 or small text overflows.
                        let scale = label.scale.max(0.5);
                        // x00f9: em size; layout quad = bearing + plane_* (pen uses advance).
                        let size_px = (12.0 * scale).max(8.0);
                        // Center the em box in taller GlyphRun rects so icons + labels share a midline.
                        let (origin_x, origin_y) = glyph_run_origin(panel_h, prim.rect, size_px);
                        let tracking = meta.advance_scale.unwrap_or(DASH_ADVANCE_SCALE);
                        let n = push_ascii_glyphs(
                            out,
                            AsciiGlyphBlit {
                                panel: panel_index,
                                origin_x,
                                origin_y,
                                size_px,
                                tracking,
                                clip,
                                color_rgba: prim.color.packed(),
                                binding_id: prim.key.0,
                                text: label.text.as_str(),
                                flags_override: None,
                            },
                        );
                        if n == 0 {
                            out.push(placeholder_rect(
                                panel_index,
                                board_rect,
                                clip,
                                prim.color.packed(),
                                prim.key.0,
                            ));
                        }
                    } else if let Some((atlas, which)) = tier2.as_mut() {
                        let scale = label.scale.max(0.5);
                        let size_px = (12.0 * scale).max(8.0);
                        let (origin_x, origin_y) = glyph_run_origin(panel_h, prim.rect, size_px);
                        let layout =
                            atlas.layout_glyphs(label.text.as_str(), origin_x, origin_y, size_px);
                        let flags_or = which.flags_or();
                        // Atlas pressure / pin: omit ⇒ whole-label placeholder (no partial text).
                        if layout.omitted_glyphs || layout.quads.is_empty() {
                            out.push(placeholder_rect(
                                panel_index,
                                board_rect,
                                clip,
                                prim.color.packed(),
                                prim.key.0,
                            ));
                        } else {
                            for q in layout.quads {
                                out.push(GpuUiPrim {
                                    rect: q.rect,
                                    clip_rect: clip,
                                    payload: msdf_glyph_payload(q.uv),
                                    panel_and_kind: pack_panel_kind(
                                        panel_index,
                                        UiPrimKind::MsdfGlyph,
                                        q.flags | flags_or,
                                    ),
                                    color_rgba: prim.color.packed(),
                                    border_rgba: 0,
                                    binding_id: prim.key.0,
                                });
                            }
                        }
                    } else {
                        out.push(placeholder_rect(
                            panel_index,
                            board_rect,
                            clip,
                            prim.color.packed(),
                            prim.key.0,
                        ));
                    }
                } else {
                    out.push(placeholder_rect(
                        panel_index,
                        board_rect,
                        clip,
                        prim.color.packed(),
                        prim.key.0,
                    ));
                }
            }
        }

        spans.push(GpuPrimSpan {
            key: prim.key,
            start: gpu_start,
            count: (out.len() as u32).saturating_sub(gpu_start),
        });
    }
}

/// Tier-1 path: every char is ASCII (empty → false → placeholder).
#[inline]
fn label_is_tier1_ascii(text: &str) -> bool {
    !text.is_empty() && text.is_ascii()
}

/// Board y-up origin for a label em box vertically centered in a GlyphRun rect.
///
/// Latin MSDF caps sit high in the em box; nudge down so titles share a midline
/// with square brand marks / icons.
#[inline]
fn glyph_run_origin(panel_h: f32, rect: [f32; 4], size_px: f32) -> (f32, f32) {
    let y_off = ((rect[3] - size_px) * 0.5).max(0.0) + size_px * 0.18;
    let canvas_top = rect[1] + y_off;
    let origin_y = panel_h - canvas_top - size_px;
    (rect[0], origin_y)
}

#[inline]
fn rect_xywh(r: Rect) -> [f32; 4] {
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

#[inline]
fn flip_y_clip(rect: [f32; 4], panel_h: f32) -> [f32; 4] {
    xywh_to_minmax(flip_y(rect, panel_h))
}

#[inline]
fn xywh_to_minmax(r: [f32; 4]) -> [f32; 4] {
    [r[0], r[1], r[0] + r[2], r[1] + r[3]]
}

/// Only names with a Tier-1 [`IconId`]. All other Dash PNG names stay placeholders (S2/S3).
fn map_dash_icon(name: &str) -> Option<IconId> {
    match name {
        "close" => Some(IconId::Close),
        "check" => Some(IconId::Check),
        "chevron_right" => Some(IconId::ChevronRight),
        "chevron_down" => Some(IconId::ChevronDown),
        "link" => Some(IconId::Link),
        "server" => Some(IconId::Server),
        "home" => Some(IconId::Home),
        "inventory" | "inventory_2" => Some(IconId::Inventory),
        "public" | "sync" => Some(IconId::Public),
        "settings" => Some(IconId::Settings),
        "power" | "exit_to_app" => Some(IconId::Power),
        "wifi" | "streaming" => Some(IconId::Wifi),
        "shop" | "shopping_bag" => Some(IconId::Shop),
        "market" | "storefront" => Some(IconId::Market),
        "mic_mute" | "mic_off" => Some(IconId::MicMute),
        "mic_whisper" => Some(IconId::MicWhisper),
        "mic_normal" | "mic" => Some(IconId::MicNormal),
        "mic_shout" => Some(IconId::MicShout),
        "mic_broadcast" => Some(IconId::MicBroadcast),
        "volume_up" | "speaker" => Some(IconId::Speaker),
        "shield" | "hearing" => Some(IconId::Shield),
        _ => None,
    }
}

fn placeholder_rect(
    panel: u16,
    rect: [f32; 4],
    clip: [f32; 4],
    color: u32,
    binding: u32,
) -> GpuUiPrim {
    GpuUiPrim {
        rect,
        clip_rect: clip,
        payload: rounded_box_payload(0.0, 0.0, 0.0),
        panel_and_kind: pack_panel_kind(panel, UiPrimKind::RoundedBox, 0),
        color_rgba: color,
        border_rgba: 0,
        binding_id: binding,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial_lens::prim::unpack_kind;

    fn sample_tree() -> LayoutTree {
        let mut tree = LayoutTree::default();
        tree.push_rect(
            Rect::new(10.0, 20.0, 100.0, 40.0),
            Color::rgba(0.1, 0.2, 0.3, 0.9),
        );
        tree.push_label(
            Rect::new(12.0, 24.0, 80.0, 16.0),
            "Hi",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            2.0,
        );
        tree.push_icon(Rect::new(200.0, 10.0, 24.0, 24.0), "close");
        tree.register_hit(WidgetId::CloseSession, Rect::new(200.0, 10.0, 24.0, 24.0));
        tree
    }

    #[test]
    fn adapt_snapshot_is_stable() {
        let tree = sample_tree();
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let lines = adapted.paint.snapshot_lines();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("Rect key=0 "));
        assert!(lines[0].contains("r=0.00"), "CPU-matching flat rect");
        assert!(lines[1].starts_with("GlyphRun key=1 "));
        assert!(lines[2].starts_with("GlyphRun key=2 "), "icon is GlyphRun");
        assert_eq!(adapted.meta.len(), 3);
        assert_eq!(adapted.meta[1].label.as_ref().unwrap().text.as_str(), "Hi");
        assert_eq!(adapted.meta[2].icon, Some("close"));
        assert_eq!(adapted.hits.len(), 1);
        assert_eq!(adapted.hits[0].widget, WidgetId::CloseSession);
    }

    #[test]
    fn push_rect_styled_packs_card_payload_and_border() {
        use crate::spatial_lens::glass::{card_payload, SHELL_BORDER};

        let mut adapted = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut adapted);
            view.push_rect_styled(
                Rect::new(8.0, 12.0, 200.0, 48.0),
                Color::rgba(0.12, 0.13, 0.16, 0.98),
                Some(card_payload()),
                Some(SHELL_BORDER.packed()),
            );
        }
        assert_eq!(adapted.meta.len(), 1);
        assert_eq!(adapted.meta[0].rounded_payload, Some(card_payload()));
        assert_eq!(adapted.meta[0].border_rgba, Some(SHELL_BORDER.packed()));

        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 400.0, 300.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(spans.len(), 1);
        assert_eq!(gpu[0].payload, card_payload());
        assert_eq!(gpu[0].border_rgba, SHELL_BORDER.packed());
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
    }

    #[test]
    fn pack_flips_y_and_emits_msdf_for_ascii_and_close() {
        let tree = sample_tree();
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let panel_h = 540.0;
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 960.0, panel_h, 0, &mut gpu, &mut spans, None);

        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].count, 1);
        assert_eq!(spans[1].count, 2, "Hi -> 2 glyphs");
        assert_eq!(spans[2].count, 1);

        let rect_prim = &gpu[spans[0].start as usize];
        assert_eq!(unpack_kind(rect_prim.panel_and_kind), UiPrimKind::FlatRect);
        assert_eq!(rect_prim.rect, [10.0, 480.0, 100.0, 40.0]);

        let icon = &gpu[spans[2].start as usize];
        assert_eq!(unpack_kind(icon.panel_and_kind), UiPrimKind::MsdfGlyph);
        assert_eq!(icon.rect, [200.0, 506.0, 24.0, 24.0]);
        assert_eq!(
            icon.color_rgba,
            TEXT.packed(),
            "mapped close uses TEXT not MUTED"
        );
    }

    #[test]
    fn label_and_icon_clip_reach_gpu() {
        let mut tree = LayoutTree::default();
        tree.clip = Some(Rect::new(0.0, 50.0, 200.0, 100.0));
        tree.push_label(
            Rect::new(10.0, 60.0, 40.0, 16.0),
            "A",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        tree.push_icon(Rect::new(10.0, 80.0, 16.0, 16.0), "close");
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        assert_eq!(adapted.meta[0].clip, Some([0.0, 50.0, 200.0, 100.0]));
        assert_eq!(adapted.meta[1].clip, Some([0.0, 50.0, 200.0, 100.0]));

        let panel_h = 200.0;
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 200.0, panel_h, 0, &mut gpu, &mut spans, None);
        // clip xywh (0,50,200,100) → flip y: y' = 200-50-100 = 50 → minmax [0,50,200,150]
        let expect = [0.0, 50.0, 200.0, 150.0];
        assert_eq!(gpu[0].clip_rect, expect);
        assert_eq!(gpu[spans[1].start as usize].clip_rect, expect);
    }

    #[test]
    fn missing_clip_defaults_to_full_panel() {
        let mut tree = LayoutTree::default();
        tree.push_label(
            Rect::new(10.0, 10.0, 20.0, 14.0),
            "A",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        assert!(adapted.meta[0].clip.is_none());
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 320.0, 200.0, 0, &mut gpu, &mut spans, None);
        // Full panel [0,0,320,200] → flip → minmax [0,0,320,200]
        assert_eq!(gpu[0].clip_rect, [0.0, 0.0, 320.0, 200.0]);
    }

    #[test]
    fn non_ascii_labels_emit_tier2_glyphs() {
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        for text in ["日本語", "Hi日本語"] {
            let mut tree = LayoutTree::default();
            tree.push_label(
                Rect::new(0.0, 0.0, 120.0, 16.0),
                text,
                Color::rgba(1.0, 1.0, 1.0, 1.0),
                1.0,
            );
            let mut adapted = AdaptedLayout::default();
            adapt_layout_tree(&tree, &mut adapted);
            let mut gpu = Vec::new();
            let mut spans = Vec::new();
            pack_paint_to_gpu(
                &adapted,
                100.0,
                100.0,
                0,
                &mut gpu,
                &mut spans,
                Some((&mut atlas, Tier2GpuSlot::Boards)),
            );
            assert!(gpu.len() >= 2, "text={text:?} len={}", gpu.len());
            assert!(gpu
                .iter()
                .all(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::MsdfGlyph));
            assert!(gpu.iter().all(|p| (p.panel_and_kind >> 24) & 0x02 != 0));
            assert!(gpu.iter().all(|p| (p.panel_and_kind >> 24) & 0x04 == 0));
        }
    }

    #[test]
    fn dash_tier2_sets_dash_atlas_flag() {
        let mut atlas = Tier2Atlas::new();
        atlas.begin_frame();
        let mut tree = LayoutTree::default();
        tree.push_label(
            Rect::new(0.0, 0.0, 120.0, 16.0),
            "日本語",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(
            &adapted,
            100.0,
            100.0,
            0,
            &mut gpu,
            &mut spans,
            Some((&mut atlas, Tier2GpuSlot::Dash)),
        );
        assert!(!gpu.is_empty());
        assert!(gpu.iter().all(|p| {
            let flags = (p.panel_and_kind >> 24) & 0xff;
            flags & 0x02 != 0 && flags & 0x04 != 0
        }));
    }

    #[test]
    fn empty_or_no_tier2_stays_placeholder() {
        let mut tree = LayoutTree::default();
        tree.push_label(
            Rect::new(0.0, 0.0, 40.0, 16.0),
            "日本語",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(gpu.len(), 1);
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
    }

    #[test]
    fn unknown_icon_is_muted_placeholder() {
        let mut tree = LayoutTree::default();
        tree.push_icon(Rect::new(0.0, 0.0, 24.0, 24.0), "not_an_icon");
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
        assert_eq!(adapted.meta[0].icon, Some("not_an_icon"));
    }

    #[test]
    fn mic_normal_icon_emits_msdf() {
        let mut tree = LayoutTree::default();
        tree.push_icon(Rect::new(0.0, 0.0, 24.0, 24.0), "mic");
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::MsdfGlyph);
        assert_eq!(adapted.meta[0].icon, Some("mic"));
    }

    #[test]
    fn link_and_server_icons_emit_msdf() {
        let mut tree = LayoutTree::default();
        tree.push_icon(Rect::new(0.0, 0.0, 24.0, 24.0), "link");
        tree.push_icon(Rect::new(30.0, 0.0, 24.0, 24.0), "server");
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(gpu.len(), 2);
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::MsdfGlyph);
        assert_eq!(unpack_kind(gpu[1].panel_and_kind), UiPrimKind::MsdfGlyph);
        assert_eq!(adapted.meta[0].icon, Some("link"));
        assert_eq!(adapted.meta[1].icon, Some("server"));
    }

    #[test]
    fn brand_mark_emits_image_quad() {
        let mut adapted = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut adapted);
            view.push_brand_mark(Rect::new(8.0, 8.0, 28.0, 28.0));
        }
        assert!(adapted.meta[0].brand_mark);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(gpu.len(), 1);
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::ImageQuad);
        assert_eq!(
            gpu[0].payload,
            crate::spatial_lens::brand::brand_mark_payload()
        );
    }

    #[test]
    fn empty_label_placeholder() {
        let mut tree = LayoutTree::default();
        tree.push_label(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            "",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 50.0, 50.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(gpu.len(), 1);
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
    }

    #[test]
    fn view_builder_skips_empty_and_whitespace_labels() {
        let mut adapted = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut adapted);
            view.push_label(
                Rect::new(0.0, 0.0, 100.0, 20.0),
                "",
                Color::rgba(1.0, 1.0, 1.0, 1.0),
                1.0,
            );
            view.push_label(
                Rect::new(0.0, 24.0, 100.0, 20.0),
                "   ",
                Color::rgba(1.0, 1.0, 1.0, 1.0),
                1.0,
            );
            view.push_label_bound(
                42,
                Rect::new(0.0, 48.0, 100.0, 20.0),
                LabelText::Static(""),
                Color::rgba(1.0, 1.0, 1.0, 1.0),
                1.0,
                None,
            );
            view.push_label_bound(
                43,
                Rect::new(0.0, 72.0, 100.0, 20.0),
                LabelText::Static("  \t "),
                Color::rgba(1.0, 1.0, 1.0, 1.0),
                1.0,
                None,
            );
        }
        assert!(adapted.paint.prims.is_empty());
        assert!(adapted.meta.is_empty());
        assert!(adapted.paint.ranges.is_empty());
    }

    #[test]
    fn hits_keep_widget_id_for_s3_layout_tree_path() {
        let tree = sample_tree();
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        assert_eq!(adapted.hits[0].widget, WidgetId::CloseSession);
        assert_eq!(adapted.hits[0].rect, [200.0, 10.0, 24.0, 24.0]);
        // Geometric hit still works on LayoutTree (S3 contract).
        assert_eq!(tree.hit_test(210.0, 20.0), Some(WidgetId::CloseSession));
    }

    #[test]
    fn flip_y_roundtrip_height() {
        let r = [10.0, 20.0, 30.0, 40.0];
        let f = flip_y(r, 200.0);
        assert_eq!(f, [10.0, 140.0, 30.0, 40.0]);
        assert_eq!(flip_y(f, 200.0), r);
    }

    #[test]
    fn append_layout_rebases_keys_but_keeps_hits() {
        let tree = sample_tree();
        let mut a = AdaptedLayout::default();
        let mut b = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut a);
        adapt_layout_tree(&tree, &mut b);
        append_adapted_layout(&mut a, &b);
        assert_eq!(a.paint.prims.len(), 6);
        assert_eq!(a.meta.len(), 6);
        assert_eq!(a.hits.len(), 2);
        assert_eq!(a.paint.prims[0].key, NodeKey::new(0));
        assert_eq!(a.paint.prims[3].key, NodeKey::new(3));
        assert_eq!(a.hits[1].widget, WidgetId::CloseSession);
    }

    #[test]
    fn snap_adapted_layout_rounds_paint_clip_and_hit() {
        let mut adapted = AdaptedLayout::default();
        adapted.paint.prims.push(PaintPrim {
            key: NodeKey::new(1),
            kind: PaintKind::Rect,
            rect: [10.4, 20.6, 30.2, 40.8],
            color: TEXT,
            radius_dp: 0.0,
            border_dp: 0.0,
            interactive_control: false,
            base_color: TEXT,
        });
        adapted.paint.extras.push(alchemy_ui_core::PaintExtra::None);
        adapted.paint.ranges.push(PrimRange {
            key: NodeKey::new(1),
            start: 0,
            count: 1,
        });
        adapted.meta.push(DrawMeta {
            clip: Some([1.2, 2.7, 30.1, 40.6]),
            ..Default::default()
        });
        adapted.hits.push(AdaptedHit {
            widget: WidgetId::TabHome,
            rect: [10.4, 20.6, 30.2, 40.8],
        });
        snap_adapted_layout_pixels(&mut adapted);
        assert_eq!(adapted.paint.prims[0].rect, [10.0, 21.0, 31.0, 40.0]);
        assert_eq!(adapted.meta[0].clip, Some([1.0, 3.0, 30.0, 40.0]));
        assert_eq!(adapted.hits[0].rect, [10.0, 21.0, 31.0, 40.0]);
    }

    #[test]
    fn invisible_transparent_rect_is_skipped_and_flat_rect_uses_flat_kind() {
        let mut adapted = AdaptedLayout::default();
        {
            let mut view = AdaptedViewBuilder::new(&mut adapted);
            // Fully transparent hit-only pad: must emit 0 GPU quads (#574).
            view.push_rect(
                Rect::new(0.0, 0.0, 40.0, 40.0),
                Color::rgba(0.0, 0.0, 0.0, 0.0),
            );
            // Flat opaque rect (no radius/border): must emit FlatRect (#574).
            view.push_rect(
                Rect::new(50.0, 0.0, 40.0, 40.0),
                Color::rgba(0.2, 0.3, 0.4, 1.0),
            );
            // Rounded card: must stay RoundedBox.
            view.push_rect_styled(
                Rect::new(100.0, 0.0, 80.0, 40.0),
                Color::rgba(0.1, 0.1, 0.1, 0.9),
                Some(crate::spatial_lens::glass::card_payload()),
                Some(crate::spatial_lens::glass::SHELL_BORDER.packed()),
            );
        }
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(&adapted, 400.0, 200.0, 0, &mut gpu, &mut spans, None);
        assert_eq!(spans.len(), 3, "spans stay 1:1 with adapted prims");
        assert_eq!(
            spans[0].count, 0,
            "invisible transparent rect emits 0 GPU prims"
        );
        assert_eq!(spans[1].count, 1);
        assert_eq!(spans[2].count, 1);
        assert_eq!(gpu.len(), 2);
        assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::FlatRect);
        assert_eq!(unpack_kind(gpu[1].panel_and_kind), UiPrimKind::RoundedBox);
    }
}
