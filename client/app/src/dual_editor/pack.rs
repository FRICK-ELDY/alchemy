//! Dirty-gated 3-pass instance packer for Unpacked `FormulaNode` cards, non-coplanar
//! 3D Bezier wire ribbons, and shared Tier-1 MSDF labels (s-913).
//!
//! Guarantees:
//! - Packed graphs (`FORMULA_ROOT_UNPACKED == false`) and `visible == false` emit 0 instances
//!   across all 3 buffers (0 draw calls).
//! - Steady frames with unchanged graph (`logic_mutation_rev`, `store.len()`) and unchanged
//!   node 3D transforms skip repacking (`PackReport::repacked == false`) and keep `gpu_generation`
//!   constant so GPU buffer uploads are skipped too.
//! - Reuses internal `Vec` storage across frames and strictly caps instances by
//!   `MAX_*_INSTANCES` (derived from `MAX_LOGIC_NODES_PER_TICK`).
//!
//! Non-guarantees:
//! - Non-ASCII (Tier-2 CJK) glyph shaping on 3D node cards (falls back to ASCII sanitization).

#![forbid(unsafe_code)]

use alchemy_shared_sim::SceneStore;
use glam::Vec3;

use super::colors::{
    op_port_layout, value_type_accent_rgba, value_type_color_rgba, warning_color_rgba, WireLane,
    CARD_BG_RGBA, CARD_BORDER_NORMAL_RGBA, FEEDBACK_COLOR_RGBA, IMPULSE_ACCENT_RGBA,
    IMPULSE_COLOR_RGBA, LABEL_TEXT_RGBA,
};
use super::extract::{extract_unpacked_graph, ExtractedDualGraph, ExtractedNode, ExtractedWire};
use super::instances::{
    GpuLabelGlyphInstance, GpuNodeCardInstance, GpuWireInstance, CARD_KIND_BODY,
    CARD_KIND_PORT_DOT, CARD_KIND_WARNING_BADGE, MAX_NODE_CARD_INSTANCES, MAX_WIRE_INSTANCES,
    WIRE_FLAG_FEEDBACK, WIRE_FLAG_IMPULSE, WIRE_FLAG_WARNING, WIRE_SEGMENTS,
};
use super::label_pack::pack_node_labels;
use super::pose::{
    data_input_port_local, data_output_port_local, impulse_input_port_local,
    impulse_output_port_local, port_world_pos, PoseSource, CARD_HEIGHT_M, CARD_WIDTH_M,
    PORT_DOT_RADIUS_M,
};

/// Card corner radius (meters).
const CARD_CORNER_RADIUS_M: f32 = 0.014;
/// Wire ribbon half-width for Dataflow vs Impulse (meters).
const DATAFLOW_WIRE_HALF_WIDTH_M: f32 = 0.0055;
const IMPULSE_WIRE_HALF_WIDTH_M: f32 = 0.0075;

/// Outcome of one [`DualEditorPacker::sync`] call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PackReport {
    /// True when instance buffers were repacked (dirty graph, dirty transforms, or toggle change).
    pub repacked: bool,
    pub card_instances: usize,
    pub wire_instances: usize,
    pub label_instances: usize,
}

#[cfg(test)]
impl PackReport {
    /// Total number of non-empty instanced draw calls required (0..=3).
    #[inline]
    pub const fn draw_call_count(self) -> usize {
        (self.card_instances > 0) as usize
            + (self.wire_instances > 0) as usize
            + (self.label_instances > 0) as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirtySignature {
    visible: bool,
    logic_mutation_rev: u64,
    store_len: usize,
    pose_hash: u64,
    node_count: usize,
    wire_count: usize,
}

/// CPU-side 3-pass instance packer with dirty-skip gating.
#[derive(Debug)]
pub struct DualEditorPacker {
    visible: bool,
    last_sig: Option<DirtySignature>,
    gpu_generation: u64,
    cards: Vec<GpuNodeCardInstance>,
    wires: Vec<GpuWireInstance>,
    labels: Vec<GpuLabelGlyphInstance>,
    /// Scratch buffer for ASCII label sanitization (avoids per-node String alloc).
    label_scratch: String,
}

impl Default for DualEditorPacker {
    fn default() -> Self {
        Self::new()
    }
}

impl DualEditorPacker {
    pub fn new() -> Self {
        Self {
            visible: true,
            last_sig: None,
            gpu_generation: 0,
            cards: Vec::new(),
            wires: Vec::new(),
            labels: Vec::new(),
            label_scratch: String::with_capacity(32),
        }
    }

    /// Client-local spatial node visibility toggle (default: `true`).
    #[cfg(test)]
    #[inline]
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Enable or disable spatial node rendering. Setting `false` guarantees 0 instances / 0 draws.
    #[cfg(test)]
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if !visible {
                self.clear_instances();
            }
            self.last_sig = None;
        }
    }

    /// Monotonic generation bumped only when GPU buffers actually need re-upload.
    #[inline]
    pub fn gpu_generation(&self) -> u64 {
        self.gpu_generation
    }

    #[inline]
    pub fn cards(&self) -> &[GpuNodeCardInstance] {
        &self.cards
    }

    #[inline]
    pub fn wires(&self) -> &[GpuWireInstance] {
        &self.wires
    }

    #[inline]
    pub fn labels(&self) -> &[GpuLabelGlyphInstance] {
        &self.labels
    }

    /// True when all 3 instance buffers are empty (0 draw calls).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty() && self.wires.is_empty() && self.labels.is_empty()
    }

    /// Number of non-empty draw calls (0..=3).
    #[cfg(test)]
    #[inline]
    pub fn draw_call_count(&self) -> usize {
        (!self.cards.is_empty()) as usize
            + (!self.wires.is_empty()) as usize
            + (!self.labels.is_empty()) as usize
    }

    /// Sync instance buffers from `store` and `pose_source`, skipping repacking on clean frames.
    pub fn sync(&mut self, store: &SceneStore, pose_source: PoseSource<'_>) -> PackReport {
        if !self.visible {
            let had_data = !self.is_empty();
            if had_data {
                self.clear_instances();
            }
            let sig = DirtySignature {
                visible: false,
                logic_mutation_rev: store.logic_mutation_rev(),
                store_len: store.len(),
                pose_hash: 0,
                node_count: 0,
                wire_count: 0,
            };
            self.last_sig = Some(sig);
            return PackReport {
                repacked: had_data,
                card_instances: 0,
                wire_instances: 0,
                label_instances: 0,
            };
        }

        // Fast O(1) zero-alloc path when no Unpacked nodes exist and the scene logic graph
        // has not mutated since the previous frame (Packed worlds / regular worlds).
        if let Some(prev) = self.last_sig {
            if prev.visible
                && prev.node_count == 0
                && prev.logic_mutation_rev == store.logic_mutation_rev()
                && prev.store_len == store.len()
            {
                return PackReport {
                    repacked: false,
                    card_instances: 0,
                    wire_instances: 0,
                    label_instances: 0,
                };
            }
        }

        let extracted = extract_unpacked_graph(store, pose_source);
        let sig = compute_dirty_sig(true, store, &extracted);
        if self.last_sig == Some(sig) {
            return PackReport {
                repacked: false,
                card_instances: self.cards.len(),
                wire_instances: self.wires.len(),
                label_instances: self.labels.len(),
            };
        }

        self.cards.clear();
        self.wires.clear();
        self.labels.clear();

        for node in &extracted.nodes {
            self.pack_node_card_and_ports(node);
            pack_node_labels(node, &mut self.label_scratch, &mut self.labels);
        }
        for wire in &extracted.wires {
            self.pack_wire(wire);
        }

        self.last_sig = Some(sig);
        self.gpu_generation = self.gpu_generation.wrapping_add(1);

        PackReport {
            repacked: true,
            card_instances: self.cards.len(),
            wire_instances: self.wires.len(),
            label_instances: self.labels.len(),
        }
    }

    fn clear_instances(&mut self) {
        self.cards.clear();
        self.wires.clear();
        self.labels.clear();
        self.gpu_generation = self.gpu_generation.wrapping_add(1);
    }

    fn pack_node_card_and_ports(&mut self, node: &ExtractedNode) {
        let s = node.pose.scale;
        let right = (node.pose.rot * Vec3::X).normalize_or_zero();
        let up = (node.pose.rot * Vec3::Y).normalize_or_zero();
        if right.length_squared() < 1e-6 || up.length_squared() < 1e-6 {
            return;
        }
        let type_color = value_type_color_rgba(node.value_type);
        let warn_color = warning_color_rgba(node.warnings);
        let border_rgba = warn_color.unwrap_or(CARD_BORDER_NORMAL_RGBA);
        let header_rgba = warn_color.unwrap_or(type_color);

        // 1. Main card body.
        if self.cards.len() < MAX_NODE_CARD_INSTANCES {
            self.cards.push(GpuNodeCardInstance {
                world_pos_radius: [
                    node.pose.pos.x,
                    node.pose.pos.y,
                    node.pose.pos.z,
                    CARD_CORNER_RADIUS_M * s,
                ],
                right_width: [right.x, right.y, right.z, CARD_WIDTH_M * s],
                up_height: [up.x, up.y, up.z, CARD_HEIGHT_M * s],
                color_rgba: CARD_BG_RGBA,
                border_rgba,
                kind_flags: CARD_KIND_BODY,
                header_rgba,
            });
        }

        // 2. Port dots.
        let layout = op_port_layout(node.op);
        let dot_diam = PORT_DOT_RADIUS_M * 2.0 * s;
        for slot in 0..layout.data_inputs {
            let p = port_world_pos(
                node.pose,
                data_input_port_local(slot, layout.data_inputs, s),
            );
            self.push_port_dot(p, right, up, dot_diam, s, type_color, LABEL_TEXT_RGBA);
        }
        if layout.has_impulse_in {
            let p = port_world_pos(node.pose, impulse_input_port_local(s));
            self.push_port_dot(
                p,
                right,
                up,
                dot_diam,
                s,
                IMPULSE_COLOR_RGBA,
                IMPULSE_ACCENT_RGBA,
            );
        }
        if layout.has_data_out {
            let p = port_world_pos(node.pose, data_output_port_local(s));
            self.push_port_dot(p, right, up, dot_diam, s, type_color, LABEL_TEXT_RGBA);
        }
        if layout.has_impulse_out {
            let p = port_world_pos(node.pose, impulse_output_port_local(s));
            self.push_port_dot(
                p,
                right,
                up,
                dot_diam,
                s,
                IMPULSE_COLOR_RGBA,
                IMPULSE_ACCENT_RGBA,
            );
        }

        // 3. Warning indicator badge in top-right corner when warnings are active.
        if let Some(wc) = warn_color {
            if self.cards.len() < MAX_NODE_CARD_INSTANCES {
                let badge_local =
                    Vec3::new(CARD_WIDTH_M * 0.30 * s, CARD_HEIGHT_M * 0.34 * s, 0.003 * s);
                let p = port_world_pos(node.pose, badge_local);
                self.cards.push(GpuNodeCardInstance {
                    world_pos_radius: [p.x, p.y, p.z, 0.006 * s],
                    right_width: [right.x, right.y, right.z, 0.088 * s],
                    up_height: [up.x, up.y, up.z, 0.024 * s],
                    color_rgba: wc,
                    border_rgba: LABEL_TEXT_RGBA,
                    kind_flags: CARD_KIND_WARNING_BADGE,
                    header_rgba: 0,
                });
            }
        }
    }

    fn pack_wire(&mut self, wire: &ExtractedWire) {
        if self.wires.len() >= MAX_WIRE_INSTANCES {
            return;
        }
        let (color_rgba, accent_rgba, half_width, lane_f, mut flags) = match wire.lane {
            WireLane::Dataflow => (
                value_type_color_rgba(wire.value_type),
                value_type_accent_rgba(wire.value_type),
                DATAFLOW_WIRE_HALF_WIDTH_M,
                0.0,
                0u32,
            ),
            WireLane::Impulse => (
                IMPULSE_COLOR_RGBA,
                IMPULSE_ACCENT_RGBA,
                IMPULSE_WIRE_HALF_WIDTH_M,
                1.0,
                WIRE_FLAG_IMPULSE,
            ),
            WireLane::Feedback => (
                FEEDBACK_COLOR_RGBA,
                IMPULSE_ACCENT_RGBA,
                IMPULSE_WIRE_HALF_WIDTH_M,
                1.0,
                WIRE_FLAG_IMPULSE | WIRE_FLAG_FEEDBACK,
            ),
        };
        if wire.warning {
            flags |= WIRE_FLAG_WARNING;
        }
        self.wires.push(GpuWireInstance {
            p0_width: [wire.p0.x, wire.p0.y, wire.p0.z, half_width],
            p1_lane: [wire.p1.x, wire.p1.y, wire.p1.z, lane_f],
            p2_warn: [
                wire.p2.x,
                wire.p2.y,
                wire.p2.z,
                if wire.warning { 1.0 } else { 0.0 },
            ],
            p3_pad: [wire.p3.x, wire.p3.y, wire.p3.z, 0.0],
            color_rgba,
            accent_rgba,
            segments: WIRE_SEGMENTS,
            flags,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn push_port_dot(
        &mut self,
        p: Vec3,
        right: Vec3,
        up: Vec3,
        dot_diam: f32,
        scale: f32,
        color_rgba: u32,
        border_rgba: u32,
    ) {
        if self.cards.len() >= MAX_NODE_CARD_INSTANCES {
            return;
        }
        self.cards.push(GpuNodeCardInstance {
            world_pos_radius: [p.x, p.y, p.z, PORT_DOT_RADIUS_M * scale],
            right_width: [right.x, right.y, right.z, dot_diam],
            up_height: [up.x, up.y, up.z, dot_diam],
            color_rgba,
            border_rgba,
            kind_flags: CARD_KIND_PORT_DOT,
            header_rgba: 0,
        });
    }
}

fn compute_dirty_sig(
    visible: bool,
    store: &SceneStore,
    extracted: &ExtractedDualGraph,
) -> DirtySignature {
    // FNV-1a 64-bit hash over all extracted node IDs, warnings, and exact f32 pose bits.
    let mut h: u64 = 0xcbf29ce484222325;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x100000001b3);
    };
    for node in &extracted.nodes {
        mix(&mut h, node.component_id);
        mix(&mut h, u64::from(node.warnings.bits()));
        mix(&mut h, u64::from(node.pose.pos.x.to_bits()));
        mix(&mut h, u64::from(node.pose.pos.y.to_bits()));
        mix(&mut h, u64::from(node.pose.pos.z.to_bits()));
        mix(&mut h, u64::from(node.pose.rot.x.to_bits()));
        mix(&mut h, u64::from(node.pose.rot.y.to_bits()));
        mix(&mut h, u64::from(node.pose.rot.z.to_bits()));
        mix(&mut h, u64::from(node.pose.rot.w.to_bits()));
        mix(&mut h, u64::from(node.pose.scale.to_bits()));
    }
    DirtySignature {
        visible,
        logic_mutation_rev: store.logic_mutation_rev(),
        store_len: store.len(),
        pose_hash: h,
        node_count: extracted.nodes.len(),
        wire_count: extracted.wires.len(),
    }
}
