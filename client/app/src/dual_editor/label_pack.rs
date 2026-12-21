//! 3D MSDF label glyph emission for Unpacked `FormulaNode` cards (s-913).
//!
//! Guarantees:
//! - Uses the shared `spatial_lens::msdf::layout_ascii_glyphs` Tier-1 MSDF atlas layout.
//! - Sanitizes non-ASCII bytes to `'?'` and caps instances at [`MAX_LABEL_GLYPH_INSTANCES`].
//!
//! Non-guarantees:
//! - Tier-2 CJK glyph shaping.

#![forbid(unsafe_code)]

use glam::Vec3;

use crate::spatial_lens::msdf::{layout_ascii_glyphs, LayoutAscii};

use super::colors::{warning_badge_label, warning_color_rgba, LABEL_SUB_RGBA, LABEL_TEXT_RGBA};
use super::extract::ExtractedNode;
use super::instances::{GpuLabelGlyphInstance, MAX_LABEL_GLYPH_INSTANCES};
use super::pose::{port_world_pos, NodeWorldPose, CARD_HEIGHT_M, CARD_WIDTH_M};

const MAX_TITLE_CHARS: usize = 18;
const MAX_SUB_CHARS: usize = 18;
/// Reference pixel size passed to `layout_ascii_glyphs` (avoids its `size_px.max(1.0)` clamp)
/// before scaling glyph coordinates into card-local meters.
const LAYOUT_REF_PX: f32 = 100.0;

pub(super) fn pack_node_labels(
    node: &ExtractedNode,
    scratch: &mut String,
    out: &mut Vec<GpuLabelGlyphInstance>,
) {
    let s = node.pose.scale;
    let right = (node.pose.rot * Vec3::X).normalize_or_zero();
    let up = (node.pose.rot * Vec3::Y).normalize_or_zero();
    if right.length_squared() < 1e-6 || up.length_squared() < 1e-6 {
        return;
    }

    // Line 1 (header): node name or op name.
    scratch.clear();
    let raw_title = if node.name.is_empty() {
        node.op.as_str()
    } else {
        node.name.as_str()
    };
    sanitize_ascii_into(raw_title, MAX_TITLE_CHARS, scratch);
    emit_label_line(
        node.pose,
        right,
        up,
        -CARD_WIDTH_M * 0.44 * s,
        CARD_HEIGHT_M * 0.27 * s,
        0.022 * s,
        LABEL_TEXT_RGBA,
        scratch,
        out,
    );

    // Line 2 (body): Op + ValueType summary (or warning tag) without temp String alloc.
    scratch.clear();
    if let Some(tag) = warning_badge_label(node.warnings) {
        sanitize_ascii_into(tag, MAX_SUB_CHARS, scratch);
    } else {
        sanitize_ascii_into(node.op.as_str(), MAX_SUB_CHARS, scratch);
        let rem = MAX_SUB_CHARS.saturating_sub(scratch.len());
        sanitize_ascii_into(" : ", rem, scratch);
        let rem = MAX_SUB_CHARS.saturating_sub(scratch.len());
        sanitize_ascii_into(node.value_type.as_str(), rem, scratch);
    }
    let sub_color = warning_color_rgba(node.warnings).unwrap_or(LABEL_SUB_RGBA);
    emit_label_line(
        node.pose,
        right,
        up,
        -CARD_WIDTH_M * 0.42 * s,
        -CARD_HEIGHT_M * 0.06 * s,
        0.017 * s,
        sub_color,
        scratch,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_label_line(
    pose: NodeWorldPose,
    right: Vec3,
    up: Vec3,
    origin_x_m: f32,
    origin_y_m: f32,
    size_m: f32,
    color_rgba: u32,
    text: &str,
    out: &mut Vec<GpuLabelGlyphInstance>,
) {
    if text.is_empty() {
        return;
    }
    let laid = layout_ascii_glyphs(
        text,
        LayoutAscii {
            origin_x: 0.0,
            origin_y: 0.0,
            size_px: LAYOUT_REF_PX,
            tracking: 0.85,
        },
    );
    let px_to_m = size_m / LAYOUT_REF_PX;
    let z_offset = 0.004 * pose.scale;
    for g in laid {
        if out.len() >= MAX_LABEL_GLYPH_INSTANCES {
            break;
        }
        let w_m = g.w * px_to_m;
        let h_m = g.h * px_to_m;
        if w_m <= 0.0 || h_m <= 0.0 {
            continue;
        }
        let local_x = origin_x_m + (g.x + g.w * 0.5) * px_to_m;
        let local_y = origin_y_m + (g.y + g.h * 0.5) * px_to_m;
        let world_center = port_world_pos(pose, Vec3::new(local_x, local_y, z_offset));
        out.push(GpuLabelGlyphInstance {
            world_pos_pad: [world_center.x, world_center.y, world_center.z, 0.0],
            right_width: [right.x, right.y, right.z, w_m],
            up_height: [up.x, up.y, up.z, h_m],
            uv_rect: g.uv,
            color_rgba,
            _pad0: 0,
            _pad1: 0,
            _pad2: 0,
        });
    }
}

fn sanitize_ascii_into(src: &str, max_chars: usize, out: &mut String) {
    for ch in src.chars().take(max_chars) {
        if ch.is_ascii() && (0x20..=0x7e).contains(&(ch as u32)) {
            out.push(ch);
        } else {
            out.push('?');
        }
    }
}
