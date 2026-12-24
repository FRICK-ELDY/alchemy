//! 3D MSDF label glyph emission for Unpacked `FormulaNode` cards (s-913).
//!
//! Guarantees:
//! - Uses the shared `spatial_lens::msdf::layout_ascii_glyphs` Tier-1 MSDF atlas layout.
//! - Sanitizes non-ASCII bytes to `'?'` and caps instances at [`MAX_LABEL_GLYPH_INSTANCES`].
//!
//! Non-guarantees:
//! - Tier-2 CJK glyph shaping.

#![forbid(unsafe_code)]

use std::fmt::Write as _;

use alchemy_shared_sim::dual_ast::FormulaValue;
use alchemy_shared_sim::SceneStore;
use glam::Vec3;

use crate::spatial_lens::msdf::{layout_ascii_glyphs, LayoutAscii};

use super::colors::{warning_badge_label, warning_color_rgba, LABEL_SUB_RGBA, LABEL_TEXT_RGBA};
use super::extract::{ExtractedDualGraph, ExtractedNode};
use super::instances::{GpuLabelGlyphInstance, MAX_LABEL_GLYPH_INSTANCES};
use super::interact::{DualEditorFeedback, PreviewWire};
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
        node.op_label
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

    // Line 2 (body): Display value, warning tag, or Op + ValueType summary without temp alloc.
    scratch.clear();
    if let Some(tag) = warning_badge_label(node.warnings) {
        sanitize_ascii_into(tag, MAX_SUB_CHARS, scratch);
    } else if node.is_formula_display {
        format_display_value_into(node.display_value, MAX_SUB_CHARS, scratch);
    } else {
        sanitize_ascii_into(node.op_label, MAX_SUB_CHARS, scratch);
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

fn format_display_value_into(val: Option<FormulaValue>, max_chars: usize, out: &mut String) {
    match val {
        None => out.push_str("--"),
        Some(FormulaValue::Bool(b)) => out.push_str(if b { "true" } else { "false" }),
        Some(FormulaValue::I32(i)) => {
            let _ = write!(out, "{i}");
        }
        Some(FormulaValue::F32(f)) => {
            let _ = write!(out, "{f:.2}");
        }
        Some(FormulaValue::Vec3(v)) => {
            let _ = write!(out, "{:.1},{:.1},{:.1}", v[0], v[1], v[2]);
        }
        Some(FormulaValue::Quat(q)) => {
            let _ = write!(out, "q({:.1},{:.1},{:.1})", q[0], q[1], q[2]);
        }
        Some(FormulaValue::EntityRef(e)) => {
            let _ = write!(out, "E#{e}");
        }
        Some(FormulaValue::ComponentRef(c)) => {
            let _ = write!(out, "C#{c}");
        }
    }
    if out.len() > max_chars {
        out.truncate(max_chars);
    }
}

/// Snapshot signature used by [`super::pack::DualEditorPacker`] to skip repacking on clean frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DirtySignature {
    pub visible: bool,
    pub logic_mutation_rev: u64,
    pub shader_mutation_rev: u64,
    pub store_len: usize,
    pub pose_hash: u64,
    pub node_count: usize,
    pub wire_count: usize,
}

/// Compute an FNV-1a 64-bit dirty signature over extracted nodes, `Display` values, and previews.
pub(super) fn compute_dirty_sig(
    visible: bool,
    store: &SceneStore,
    extracted: &ExtractedDualGraph,
    preview_wire: Option<PreviewWire>,
    last_feedback: Option<DualEditorFeedback>,
) -> DirtySignature {
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |h: &mut u64, v: u64| *h = (*h ^ v).wrapping_mul(0x100000001b3);
    let mix_f32s = |h: &mut u64, xs: &[f32]| xs.iter().for_each(|c| mix(h, u64::from(c.to_bits())));
    for node in &extracted.nodes {
        mix(&mut h, node.domain as u64);
        mix(&mut h, node.component_id);
        mix(&mut h, node.value_type.sig_tag());
        mix(&mut h, u64::from(node.warnings.bits()));
        mix_f32s(&mut h, &node.pose.pos.to_array());
        mix_f32s(&mut h, &node.pose.rot.to_array());
        mix(&mut h, u64::from(node.pose.scale.to_bits()));
        mix_display_value(&mut h, node.display_value);
    }
    mix(&mut h, u64::from(preview_wire.is_some()));
    if let Some(pw) = preview_wire {
        mix_f32s(&mut h, &pw.p0.to_array());
        mix_f32s(&mut h, &pw.p3.to_array());
        mix(&mut h, pw.lane as u64);
        mix(&mut h, pw.value_type.sig_tag());
        mix(&mut h, u64::from(pw.warning));
    }
    mix(&mut h, u64::from(last_feedback.is_some()));
    if let Some(fb) = last_feedback {
        mix(&mut h, fb.target_component_id.unwrap_or(0));
        mix_f32s(&mut h, &fb.world_pos.to_array());
    }
    DirtySignature {
        visible,
        logic_mutation_rev: store.logic_mutation_rev(),
        shader_mutation_rev: store.shader_mutation_rev(),
        store_len: store.len(),
        pose_hash: h,
        node_count: extracted.nodes.len(),
        wire_count: extracted.wires.len(),
    }
}

/// Mix a `Display` node's observed value into an FNV-1a dirty signature hash (s-1057).
fn mix_display_value(h: &mut u64, val: Option<FormulaValue>) {
    let mix = |h: &mut u64, v: u64| *h = (*h ^ v).wrapping_mul(0x100000001b3);
    match val {
        None => mix(h, 0),
        Some(FormulaValue::Bool(b)) => {
            mix(h, 1);
            mix(h, u64::from(b));
        }
        Some(FormulaValue::I32(i)) => {
            mix(h, 2);
            mix(h, i as u64);
        }
        Some(FormulaValue::F32(f)) => {
            mix(h, 3);
            mix(h, u64::from(f.to_bits()));
        }
        Some(FormulaValue::Vec3(v)) => {
            mix(h, 4);
            v.iter().for_each(|c| mix(h, u64::from(c.to_bits())));
        }
        Some(FormulaValue::Quat(q)) => {
            mix(h, 5);
            q.iter().for_each(|c| mix(h, u64::from(c.to_bits())));
        }
        Some(FormulaValue::EntityRef(e)) => {
            mix(h, 6);
            mix(h, u64::from(e));
        }
        Some(FormulaValue::ComponentRef(c)) => {
            mix(h, 7);
            mix(h, c);
        }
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
