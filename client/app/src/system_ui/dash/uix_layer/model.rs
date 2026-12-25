//! Dash UIX layer model (`DashLayer` / `DashHit`), composition, and Desktop pixel snapping.
//!
//! Guarantees:
//! - `paint.prims` and `meta` remain strictly index-aligned (`paint.prims.len() == meta.len()`).
//! - `append_dash_layer` rebases paint keys so combined layers have unique `NodeKey`s.
//! - `snap_dash_layer_pixels` aligns paint rects, clip rects, and hit rects together.
//!
//! Non-guarantees:
//! - GPU primitive expansion (performed via `paint::pack_slices_to_gpu` inside `dash_panel`).

use alchemy_ui_core::{NodeKey, PaintExtra, PaintList, PrimRange};

use super::super::super::layout::{Rect, WidgetId};
use super::super::super::paint::{snap_xywh_pixels, DrawMeta};

/// Interactive hit target in Dash canvas xywh coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct DashHit {
    pub widget: WidgetId,
    pub rect: [f32; 4],
}

/// Logical paint + hit layer produced by Dash views before `UixEngine` sync and GPU packing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DashLayer {
    pub paint: PaintList,
    /// Parallel to `paint.prims` (same length, same order).
    pub meta: Vec<DrawMeta>,
    pub hits: Vec<DashHit>,
}

impl DashLayer {
    pub fn clear(&mut self) {
        self.paint.clear();
        self.meta.clear();
        self.hits.clear();
    }
}

/// Append `src` into `dst`, rebasing paint keys so the combined layer stays unique.
pub fn append_dash_layer(dst: &mut DashLayer, src: &DashLayer) {
    debug_assert_eq!(
        src.paint.prims.len(),
        src.meta.len(),
        "DashLayer paint/meta length mismatch on append"
    );
    let key_base = dst.paint.prims.len() as u32;
    let prim_start = dst.paint.prims.len() as u32;
    for (idx, (prim, meta)) in src.paint.prims.iter().zip(&src.meta).enumerate() {
        let mut prim = prim.clone();
        prim.key = NodeKey::new(prim.key.0 + key_base);
        dst.paint.prims.push(prim);
        dst.paint.extras.push(
            src.paint
                .extras
                .get(idx)
                .cloned()
                .unwrap_or(PaintExtra::None),
        );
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

/// Align paint rects, clips, and hit rects to integer canvas pixels for Desktop.
pub fn snap_dash_layer_pixels(layer: &mut DashLayer) {
    for prim in &mut layer.paint.prims {
        snap_xywh_pixels(&mut prim.rect);
    }
    for meta in &mut layer.meta {
        if let Some(clip) = meta.clip.as_mut() {
            snap_xywh_pixels(clip);
        }
    }
    for hit in &mut layer.hits {
        snap_xywh_pixels(&mut hit.rect);
    }
}
