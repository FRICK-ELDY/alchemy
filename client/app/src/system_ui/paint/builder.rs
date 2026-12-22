//! Host-side [`AdaptedViewBuilder`] and test [`LayoutTree`] adapter.

use alchemy_ui_core::{NodeKey, PaintKind, PaintPrim, PrimRange};

use crate::spatial_lens::glass::TEXT;

use super::super::layout::{Color, Rect, WidgetId};
#[cfg(test)]
use super::super::layout::{DrawCmd, LayoutTree};
use super::model::{
    rect_xywh, to_ui_color, AdaptedHit, AdaptedLayout, DirectNumberRun, DrawMeta, LabelRun,
    LabelText,
};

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

    /// Dynamic catalog thumbnail quad sampled from `@binding(8)` `thumbnail_atlas` (s-992).
    pub fn push_thumbnail(&mut self, rect: Rect, uv: [f32; 4]) {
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
            thumbnail_uv: Some(uv),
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
