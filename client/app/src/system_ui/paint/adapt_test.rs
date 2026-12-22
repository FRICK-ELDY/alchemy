//! Test-only [`LayoutTree`] → [`AdaptedLayout`] adapter (extracted from `builder.rs`).

use alchemy_ui_core::{NodeKey, PaintKind, PaintPrim, PrimRange};

use crate::spatial_lens::glass::TEXT;

use super::super::layout::{DrawCmd, LayoutTree};
use super::model::{
    rect_xywh, to_ui_color, AdaptedHit, AdaptedLayout, DrawMeta, LabelRun, LabelText,
};

/// Convert `LayoutTree` → PaintList + index-aligned meta + widget hits. Does not flip Y.
/// Production Dash / Context paths build [`AdaptedLayout`] directly; this remains for tests.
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
