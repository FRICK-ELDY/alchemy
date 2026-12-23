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
use alchemy_shared_sim::{ComponentId, EntityId, SceneStore};
use glam::Vec3;

use super::colors::op_port_layout;
use super::extract::{extract_unpacked_graph_with_override, ExtractedDualGraph, ExtractedNode};
use super::pose::{
    data_input_port_local, data_output_port_local, impulse_input_port_local,
    impulse_output_port_local_slot, port_world_pos, PoseSource, CARD_HEIGHT_M, CARD_WIDTH_M,
    PORT_DOT_RADIUS_M,
};
use crate::world_hit::Ray;

/// Generous pick radius multiplier around visible port dots for comfortable VR/Desktop aiming.
const PORT_PICK_RADIUS_SCALE: f32 = 2.0;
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
}

/// Result of ray-picking an Unpacked spatial node card or one of its ports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DualEditorHit {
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
    let layout = op_port_layout(node.op);
    let s = node.pose.scale;
    let radius = PORT_DOT_RADIUS_M * PORT_PICK_RADIUS_SCALE * s;
    let mut best: Option<DualEditorHit> = None;

    let mut test_port = |port: DualEditorPort, local: Vec3| {
        let center = port_world_pos(node.pose, local);
        if let Some(t) = ray_sphere_hit(ray, center, radius) {
            if best.is_none_or(|cur| t < cur.t) {
                best = Some(DualEditorHit {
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
