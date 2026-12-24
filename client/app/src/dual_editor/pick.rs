//! Lightweight 3D ray picking for Unpacked `FormulaNode` cards and ports (s-914).
//!
//! Guarantees:
//! - Uses pure geometric ray-sphere (ports) and ray-plane-quad (node card body) intersection
//!   with zero physics `BoxCollider` / `RigidBody` dependency.
//! - Port dots take priority over the owning card body when both are pierced by the same ray.
//! - Packed graphs (`FORMULA_ROOT_UNPACKED == false`) and `visible == false` yield 0 targets (`None`).
//! - Non-finite rays or poses fail closed (`None`).
//!
//! Non-guarantees:
//! - Occlusion against world physics meshes (handled by caller surface arbitration).

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::{FormulaInputPort, FormulaOutputPort};
use alchemy_shared_sim::shader_ast::ShaderInputPort;
use alchemy_shared_sim::{ComponentId, EntityId, SceneStore};
use glam::Vec3;

use super::colors::DualNodeDomain;
use super::extract::{extract_unpacked_graph_with_override, ExtractedDualGraph, ExtractedNode};
use super::pose::{
    data_input_port_local, data_output_port_local, impulse_input_port_local,
    impulse_output_port_local_slot, port_world_pos, PoseSource, CARD_HEIGHT_M, CARD_WIDTH_M,
    PORT_DOT_RADIUS_M,
};
use crate::world_hit::Ray;

/// Generous pick radius multiplier around visible port dots for comfortable VR/Desktop aiming.
const PORT_PICK_RADIUS_SCALE: f32 = 2.0;
/// Tube pick radius around 3D Bezier wires for comfortable `FluxTool` laser cutting (s-1060).
const WIRE_PICK_RADIUS_M: f32 = 0.035;
/// Polyline subdivision count per cubic Bezier wire during ray picking (s-1060).
const WIRE_PICK_SEGMENTS: usize = 12;
/// Maximum pick distance in meters.
const MAX_PICK_DIST_M: f32 = 16.0;
/// Minimum ray-plane denominator to avoid grazing NaN/inf hits.
const PLANE_DENOM_EPS: f32 = 1e-5;

/// Pickable port identifier on an Unpacked `FormulaNode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DualEditorPort {
    DataIn(u8),
    DataOut,
    ImpulseIn,
    ImpulseOut,
    /// Secondary Impulse output port (`slot 1`: `If` False / `Sequence` Then; s-1057).
    ImpulseOutAlt,
}

impl DualEditorPort {
    #[inline]
    pub const fn as_output(self) -> Option<FormulaOutputPort> {
        match self {
            Self::DataOut => Some(FormulaOutputPort::DataOut),
            Self::ImpulseOut => Some(FormulaOutputPort::ImpulseOut),
            Self::ImpulseOutAlt => Some(FormulaOutputPort::ImpulseOutAlt),
            Self::DataIn(_) | Self::ImpulseIn => None,
        }
    }

    #[inline]
    pub const fn as_input(self) -> Option<FormulaInputPort> {
        match self {
            Self::DataIn(slot) => Some(FormulaInputPort::DataIn(slot)),
            Self::ImpulseIn => Some(FormulaInputPort::ImpulseIn),
            Self::DataOut | Self::ImpulseOut | Self::ImpulseOutAlt => None,
        }
    }

    #[inline]
    pub const fn as_shader_input(self) -> Option<ShaderInputPort> {
        match self {
            Self::DataIn(slot) => Some(ShaderInputPort::DataIn(slot)),
            Self::DataOut | Self::ImpulseIn | Self::ImpulseOut | Self::ImpulseOutAlt => None,
        }
    }
}

/// Result of ray-picking an Unpacked spatial node card or one of its ports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DualEditorHit {
    pub domain: DualNodeDomain,
    pub component_id: ComponentId,
    pub owner_entity_id: EntityId,
    pub root_entity_id: EntityId,
    pub kind: DualEditorHitKind,
    pub t: f32,
    pub world_point: Vec3,
}

/// Sub-target hit on a `FormulaNode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DualEditorHitKind {
    NodeBody,
    Port(DualEditorPort),
}

/// Pick the closest Unpacked `FormulaNode` port or card body intersected by `ray`.
///
/// Returns `None` immediately when `visible == false`, `ray` is non-finite, or no Unpacked
/// `FormulaRoot` exists in `store`.
pub fn pick_dual_editor(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    ray: Ray,
    visible: bool,
    drag_override: Option<(EntityId, Vec3)>,
) -> Option<DualEditorHit> {
    if !visible || !ray_is_valid(ray) {
        return None;
    }
    let (_, extracted) = extract_unpacked_graph_with_override(store, pose_source, drag_override);
    pick_in_extracted(&extracted, ray)
}

/// Pick the closest port or card body inside an already-extracted Unpacked graph.
pub fn pick_in_extracted(extracted: &ExtractedDualGraph, ray: Ray) -> Option<DualEditorHit> {
    if extracted.nodes.is_empty() || !ray_is_valid(ray) {
        return None;
    }
    // Normalize direction once so both sphere and plane hits return exact metric distance `t`.
    let ray = Ray {
        origin: ray.origin,
        dir: ray.dir.normalize_or_zero(),
    };
    if !ray_is_valid(ray) {
        return None;
    }
    let mut best_port: Option<DualEditorHit> = None;
    let mut best_body: Option<DualEditorHit> = None;

    for node in &extracted.nodes {
        if let Some(port_hit) = pick_node_ports(node, ray) {
            if best_port.is_none_or(|cur| port_hit.t < cur.t) {
                best_port = Some(port_hit);
            }
        }
        if let Some(body_hit) = pick_node_body(node, ray) {
            if best_body.is_none_or(|cur| body_hit.t < cur.t) {
                best_body = Some(body_hit);
            }
        }
    }

    // Prefer a port hit when it is on or in front of the nearest card body (within a small margin
    // so ports sitting on the card rim always win over the card itself).
    match (best_port, best_body) {
        (Some(p), Some(b)) if p.t <= b.t + 0.04 => Some(p),
        (Some(p), None) => Some(p),
        (_, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn pick_node_ports(node: &ExtractedNode, ray: Ray) -> Option<DualEditorHit> {
    let layout = node.port_layout;
    let s = node.pose.scale;
    let radius = PORT_DOT_RADIUS_M * PORT_PICK_RADIUS_SCALE * s;
    let mut best: Option<DualEditorHit> = None;

    let mut test_port = |port: DualEditorPort, local: Vec3| {
        let center = port_world_pos(node.pose, local);
        if let Some(t) = ray_sphere_hit(ray, center, radius) {
            if best.is_none_or(|cur| t < cur.t) {
                best = Some(DualEditorHit {
                    domain: node.domain,
                    component_id: node.component_id,
                    owner_entity_id: node.owner_entity_id,
                    root_entity_id: node.root_entity_id,
                    kind: DualEditorHitKind::Port(port),
                    t,
                    world_point: ray.origin + ray.dir * t,
                });
            }
        }
    };

    for slot in 0..layout.data_inputs {
        test_port(
            DualEditorPort::DataIn(slot),
            data_input_port_local(slot, layout.data_inputs, s),
        );
    }
    if layout.has_impulse_in {
        test_port(DualEditorPort::ImpulseIn, impulse_input_port_local(s));
    }
    if layout.has_data_out {
        test_port(DualEditorPort::DataOut, data_output_port_local(s));
    }
    for slot in 0..layout.impulse_outputs {
        let port = if slot == 0 {
            DualEditorPort::ImpulseOut
        } else {
            DualEditorPort::ImpulseOutAlt
        };
        test_port(
            port,
            impulse_output_port_local_slot(slot, layout.impulse_outputs, s),
        );
    }

    best
}

fn pick_node_body(node: &ExtractedNode, ray: Ray) -> Option<DualEditorHit> {
    let s = node.pose.scale;
    let right = (node.pose.rot * Vec3::X).normalize_or_zero();
    let up = (node.pose.rot * Vec3::Y).normalize_or_zero();
    let normal = right.cross(up).normalize_or_zero();
    if normal.length_squared() < 1e-6 {
        return None;
    }
    let denom = ray.dir.dot(normal);
    if denom.abs() < PLANE_DENOM_EPS {
        return None;
    }
    let t = (node.pose.pos - ray.origin).dot(normal) / denom;
    if !t.is_finite() || t <= 0.0 || t > MAX_PICK_DIST_M {
        return None;
    }
    let hit_pt = ray.origin + ray.dir * t;
    let rel = hit_pt - node.pose.pos;
    let lx = rel.dot(right);
    let ly = rel.dot(up);
    let half_w = CARD_WIDTH_M * 0.5 * s;
    let half_h = CARD_HEIGHT_M * 0.5 * s;
    if lx.abs() <= half_w && ly.abs() <= half_h {
        Some(DualEditorHit {
            domain: node.domain,
            component_id: node.component_id,
            owner_entity_id: node.owner_entity_id,
            root_entity_id: node.root_entity_id,
            kind: DualEditorHitKind::NodeBody,
            t,
            world_point: hit_pt,
        })
    } else {
        None
    }
}

fn ray_sphere_hit(ray: Ray, center: Vec3, radius: f32) -> Option<f32> {
    if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
        return None;
    }
    let oc = ray.origin - center;
    let b = oc.dot(ray.dir);
    let c = oc.length_squared() - radius * radius;
    let disc = b * b - c;
    if !disc.is_finite() || disc < 0.0 {
        return None;
    }
    let sqrt_d = disc.sqrt();
    let t0 = -b - sqrt_d;
    let t = if t0 > 0.0 { t0 } else { -b + sqrt_d };
    if t.is_finite() && t > 0.0 && t <= MAX_PICK_DIST_M {
        Some(t)
    } else {
        None
    }
}

#[inline]
fn ray_is_valid(ray: Ray) -> bool {
    ray.origin.is_finite() && ray.dir.is_finite() && ray.dir.length_squared() > 1e-6
}

/// Result of ray-picking a 3D Bezier wire connecting two Unpacked node ports (s-1060, s-1052).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DualEditorWireHit {
    pub domain: DualNodeDomain,
    pub src_component_id: ComponentId,
    pub dst_component_id: ComponentId,
    pub dst_owner_entity_id: EntityId,
    pub dst_root_entity_id: EntityId,
    pub dst_port: FormulaInputPort,
    pub lane: crate::dual_editor::colors::WireLane,
    pub t: f32,
    pub world_point: Vec3,
}

/// Pick the closest 3D cubic Bezier wire intersected by `ray` (fail-closed on hidden/Packed/NaN).
pub fn pick_dual_editor_wire(
    store: &SceneStore,
    pose_source: PoseSource<'_>,
    ray: Ray,
    visible: bool,
    drag_override: Option<(EntityId, Vec3)>,
) -> Option<DualEditorWireHit> {
    if !visible || !ray_is_valid(ray) {
        return None;
    }
    let (_, extracted) = extract_unpacked_graph_with_override(store, pose_source, drag_override);
    pick_wire_in_extracted(&extracted, ray)
}

/// Pick the closest 3D cubic Bezier wire inside an already-extracted Unpacked graph (s-1060).
pub fn pick_wire_in_extracted(
    extracted: &ExtractedDualGraph,
    ray: Ray,
) -> Option<DualEditorWireHit> {
    if extracted.wires.is_empty() || !ray_is_valid(ray) {
        return None;
    }
    let ray = Ray {
        origin: ray.origin,
        dir: ray.dir.normalize_or_zero(),
    };
    if !ray_is_valid(ray) {
        return None;
    }
    let max_dist_sq = WIRE_PICK_RADIUS_M * WIRE_PICK_RADIUS_M;
    let mut best: Option<DualEditorWireHit> = None;

    for wire in &extracted.wires {
        if wire.src_component_id == 0 || wire.dst_component_id == 0 {
            continue;
        }
        if !wire.p0.is_finite()
            || !wire.p1.is_finite()
            || !wire.p2.is_finite()
            || !wire.p3.is_finite()
        {
            continue;
        }
        let Some((t, world_point)) =
            ray_cubic_bezier_hit(ray, wire.p0, wire.p1, wire.p2, wire.p3, max_dist_sq)
        else {
            continue;
        };
        if best.is_some_and(|cur| t >= cur.t) {
            continue;
        }
        let Some(dst_node) = extracted
            .nodes
            .iter()
            .find(|n| n.component_id == wire.dst_component_id)
        else {
            continue;
        };
        best = Some(DualEditorWireHit {
            domain: wire.domain,
            src_component_id: wire.src_component_id,
            dst_component_id: wire.dst_component_id,
            dst_owner_entity_id: dst_node.owner_entity_id,
            dst_root_entity_id: dst_node.root_entity_id,
            dst_port: wire.dst_port,
            lane: wire.lane,
            t,
            world_point,
        });
    }
    best
}

#[inline]
fn eval_cubic_bezier(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u: f32) -> Vec3 {
    let inv = 1.0 - u;
    let inv2 = inv * inv;
    let u2 = u * u;
    p0 * (inv2 * inv) + p1 * (3.0 * inv2 * u) + p2 * (3.0 * inv * u2) + p3 * (u2 * u)
}

fn ray_cubic_bezier_hit(
    ray: Ray,
    p0: Vec3,
    p1: Vec3,
    p2: Vec3,
    p3: Vec3,
    max_dist_sq: f32,
) -> Option<(f32, Vec3)> {
    let mut best: Option<(f32, Vec3)> = None;
    let mut a = p0;
    for i in 1..=WIRE_PICK_SEGMENTS {
        let u = (i as f32) / (WIRE_PICK_SEGMENTS as f32);
        let b = eval_cubic_bezier(p0, p1, p2, p3, u);
        if let Some((t, pt)) = ray_segment_hit(ray, a, b, max_dist_sq) {
            if best.is_none_or(|(cur_t, _)| t < cur_t) {
                best = Some((t, pt));
            }
        }
        a = b;
    }
    best
}

/// Closest approach between unit-direction `ray` (`t in (0, MAX_PICK_DIST_M]`) and segment `[a, b]`.
fn ray_segment_hit(ray: Ray, a: Vec3, b: Vec3, max_dist_sq: f32) -> Option<(f32, Vec3)> {
    let seg = b - a;
    let seg_len_sq = seg.length_squared();
    let w0 = ray.origin - a;
    let b_dot = ray.dir.dot(seg);
    let d_dot = ray.dir.dot(w0);
    let e_dot = seg.dot(w0);
    let denom = seg_len_sq - b_dot * b_dot;

    let (t, s) = if seg_len_sq < 1e-8 || denom.abs() < 1e-6 {
        let s_clamped = if seg_len_sq < 1e-8 {
            0.0
        } else {
            (e_dot / seg_len_sq).clamp(0.0, 1.0)
        };
        let t_val = ((a + seg * s_clamped) - ray.origin).dot(ray.dir);
        (t_val, s_clamped)
    } else {
        let s_raw = (e_dot - b_dot * d_dot) / denom;
        let s_clamped = s_raw.clamp(0.0, 1.0);
        let t_val = ((a + seg * s_clamped) - ray.origin).dot(ray.dir);
        (t_val, s_clamped)
    };

    if !t.is_finite() || t <= 0.0 || t > MAX_PICK_DIST_M {
        return None;
    }
    let ray_pt = ray.origin + ray.dir * t;
    let seg_pt = a + seg * s;
    let dist_sq = (ray_pt - seg_pt).length_squared();
    if dist_sq.is_finite() && dist_sq <= max_dist_sq {
        Some((t, seg_pt))
    } else {
        None
    }
}
