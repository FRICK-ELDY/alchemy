//! Device-agnostic 3D Gizmo & OpenXR two-hand runtime state machine (S14).

use alchemy_protocol::scrub_dirty;
use glam::Vec3;

use super::drag::{hit_test_gizmo, GizmoDrag};
use super::mesh::{build_gizmo_mesh_into, GizmoMeshData};
use super::snap::{
    gizmo_frame, gizmo_scale_for_distance, GizmoAxis, GizmoCommitEntry, GizmoMode, GizmoSpace,
    GizmoTargetPose, SnapConfig,
};
use super::two_hand::TwoHandManipState;

/// Minimum interval between volatile 3D Gizmo / two-hand `…/scrub` puts (S14).
///
/// `33` ms ≈ 30 Hz (`1000/30` truncated). No `std::time::Instant` in client-core.
pub const GIZMO_SCRUB_PUT_MIN_MS: u64 = 33;

/// Pure command emitted by [`GizmoRuntime`] for the transport layer to dispatch (S14).
#[derive(Clone, Debug, PartialEq)]
pub enum GizmoCommand {
    /// Throttled volatile Transform preview on `…/scrub` while dragging / two-hand holding.
    VolatileScrub {
        entity_id: u32,
        pos: [f64; 3],
        rot: [f64; 4],
        scale: [f64; 3],
        dirty_mask: u32,
    },
    /// Final atomic transform commit on release via `…/edit`.
    Commit(Vec<GizmoCommitEntry>),
}

/// Key identifying whether the cached 3D Gizmo mesh needs rebuilding.
#[derive(Clone, Debug, PartialEq)]
struct GizmoMeshCacheKey {
    origin: [u32; 3],
    orient: [u32; 4],
    mode: GizmoMode,
    scale_bits: u32,
    highlighted: Option<GizmoAxis>,
    secondary_hash: u64,
}

/// Device-agnostic 3D Gizmo & OpenXR two-hand runtime state machine (S14).
#[derive(Debug, Default)]
pub struct GizmoRuntime {
    pub hovered_axis: Option<GizmoAxis>,
    pub drag: Option<GizmoDrag>,
    pub two_hand: Option<TwoHandManipState>,
    primary_was_down: bool,
    two_hand_was_down: bool,
    last_scrub_put_ms: Option<u64>,
    mesh_scratch: std::sync::Arc<GizmoMeshData>,
    secondary_scratch: Vec<Vec3>,
    last_mesh_key: Option<GizmoMeshCacheKey>,
    mesh_gen: u64,
}

impl GizmoRuntime {
    /// True while either a single-pointer Gizmo drag or VR two-hand manipulation is active.
    #[cfg_attr(not(test), allow(dead_code))]
    #[inline]
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some() || self.two_hand.is_some()
    }

    /// True if hovering a Gizmo handle or actively dragging / two-hand manipulating (suppresses world Grab).
    #[inline]
    pub fn captures_pointer(&self) -> bool {
        self.drag.is_some() || self.two_hand.is_some() || self.hovered_axis.is_some()
    }

    /// Cancel any active drag / two-hand manipulation without emitting a Commit.
    pub fn cancel(&mut self) {
        self.drag = None;
        self.two_hand = None;
        self.hovered_axis = None;
    }

    /// Tick single-pointer 3D Gizmo hover / drag / release (Desktop mouse ray or OpenXR laser).
    ///
    /// - `hard_blocked`: Dash / Context Radial / HeldGrab — immediately ends any active drag.
    /// - `hover_blocked`: Lens UI panel hit — blocks starting a new hover/drag without aborting
    ///   an already-active drag if the ray grazes the panel edge.
    #[allow(clippy::too_many_arguments)]
    pub fn tick_pointer(
        &mut self,
        targets: &[GizmoTargetPose],
        mode: GizmoMode,
        space: GizmoSpace,
        snap: SnapConfig,
        camera_world_pos: Vec3,
        world_ray: Option<(Vec3, Vec3)>,
        primary_down: bool,
        hard_blocked: bool,
        hover_blocked: bool,
        now_ms: u64,
    ) -> Vec<GizmoCommand> {
        let primary_rising = primary_down && !self.primary_was_down;
        self.primary_was_down = primary_down;

        if self.two_hand.is_some() {
            self.hovered_axis = None;
            return Vec::new();
        }

        if let Some(drag) = self.drag.as_mut() {
            if !primary_down || hard_blocked {
                let finished = self.drag.take().expect("drag present");
                let entries = finished.finish();
                self.last_scrub_put_ms = None;
                return if entries.is_empty() {
                    Vec::new()
                } else {
                    vec![GizmoCommand::Commit(entries)]
                };
            }
            if let Some((ro, rd)) = world_ray {
                if drag.update(ro, rd, snap) && should_emit_scrub(self.last_scrub_put_ms, now_ms) {
                    self.last_scrub_put_ms = Some(now_ms);
                    let multi = drag.current_targets.len() > 1;
                    return emit_scrub_commands(
                        &drag.current_targets,
                        dirty_mask_for_drag(drag.mode, multi),
                    );
                }
            }
            return Vec::new();
        }

        if hard_blocked || hover_blocked || targets.is_empty() {
            self.hovered_axis = None;
            return Vec::new();
        }
        let Some((ro, rd)) = world_ray else {
            self.hovered_axis = None;
            return Vec::new();
        };
        let Some((pivot, orient)) = gizmo_frame(targets, space) else {
            self.hovered_axis = None;
            return Vec::new();
        };
        let scale = gizmo_scale_for_distance(camera_world_pos, pivot);
        let hit = hit_test_gizmo(ro, rd, pivot, orient, mode, scale);
        self.hovered_axis = hit;
        if primary_rising {
            if let Some(axis) = hit {
                self.drag = GizmoDrag::begin(mode, space, axis, targets.to_vec(), ro, rd, scale);
                self.last_scrub_put_ms = None;
            }
        }
        Vec::new()
    }

    /// Tick OpenXR two-hand direct manipulation (both grips held simultaneously).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_two_hand(
        &mut self,
        targets: &[GizmoTargetPose],
        snap: SnapConfig,
        left_world_pos: Option<Vec3>,
        right_world_pos: Option<Vec3>,
        both_grab_down: bool,
        blocked_by_ui: bool,
        now_ms: u64,
    ) -> Vec<GizmoCommand> {
        let rising = both_grab_down && !self.two_hand_was_down;
        self.two_hand_was_down = both_grab_down;

        if let Some(manip) = self.two_hand.as_mut() {
            if !both_grab_down || blocked_by_ui {
                let finished = self.two_hand.take().expect("two_hand present");
                let entries = finished.finish();
                self.last_scrub_put_ms = None;
                return if entries.is_empty() {
                    Vec::new()
                } else {
                    vec![GizmoCommand::Commit(entries)]
                };
            }
            if let (Some(lp), Some(rp)) = (left_world_pos, right_world_pos) {
                if manip.update(lp, rp, snap) && should_emit_scrub(self.last_scrub_put_ms, now_ms) {
                    self.last_scrub_put_ms = Some(now_ms);
                    return emit_scrub_commands(&manip.current_targets, scrub_dirty::ANY);
                }
            }
            return Vec::new();
        }

        if rising && !blocked_by_ui && !targets.is_empty() {
            if let (Some(lp), Some(rp)) = (left_world_pos, right_world_pos) {
                if let Some(manip) = TwoHandManipState::begin(lp, rp, targets.to_vec()) {
                    // Two-hand manipulation supersedes any single-pointer Gizmo drag.
                    self.drag = None;
                    self.hovered_axis = None;
                    self.two_hand = Some(manip);
                    self.last_scrub_put_ms = None;
                }
            }
        }
        Vec::new()
    }

    /// Build or reuse the cached 3D Gizmo overlay mesh for the current frame (zero-alloc steady path).
    pub fn build_mesh(
        &mut self,
        targets: &[GizmoTargetPose],
        mode: GizmoMode,
        space: GizmoSpace,
        camera_world_pos: Vec3,
    ) -> Option<&GizmoMeshData> {
        let active_targets: &[GizmoTargetPose] = if let Some(d) = self.drag.as_ref() {
            &d.current_targets
        } else if let Some(m) = self.two_hand.as_ref() {
            &m.current_targets
        } else {
            targets
        };
        let (pivot, orient) = gizmo_frame(active_targets, space)?;
        let scale = gizmo_scale_for_distance(camera_world_pos, pivot);
        let highlighted = self.drag.as_ref().map(|d| d.axis).or(self.hovered_axis);

        self.secondary_scratch.clear();
        let mut sec_hash: u64 = 0xcbf2_9ce4_8422_2325;
        if active_targets.len() > 1 {
            for t in active_targets {
                let p = t.pos_vec3();
                self.secondary_scratch.push(p);
                for c in p.to_array() {
                    sec_hash ^= u64::from(c.to_bits());
                    sec_hash = sec_hash.wrapping_mul(0x0100_0000_01b3);
                }
            }
        }
        let key = GizmoMeshCacheKey {
            origin: [pivot.x.to_bits(), pivot.y.to_bits(), pivot.z.to_bits()],
            orient: [
                orient.x.to_bits(),
                orient.y.to_bits(),
                orient.z.to_bits(),
                orient.w.to_bits(),
            ],
            mode,
            scale_bits: scale.to_bits(),
            highlighted,
            secondary_hash: sec_hash,
        };
        if self.last_mesh_key.as_ref() != Some(&key) {
            let mesh_mut = std::sync::Arc::make_mut(&mut self.mesh_scratch);
            build_gizmo_mesh_into(
                mesh_mut,
                pivot,
                orient,
                mode,
                scale,
                highlighted,
                &self.secondary_scratch,
            );
            self.mesh_gen = self.mesh_gen.wrapping_add(1).max(1);
            mesh_mut.generation = self.mesh_gen;
            self.last_mesh_key = Some(key);
        }
        (!self.mesh_scratch.is_empty()).then_some(self.mesh_scratch.as_ref())
    }

    /// Borrow the most recently built Gizmo mesh without copying (Desktop zero-copy · S14).
    #[inline]
    pub fn cached_mesh(&self) -> Option<&GizmoMeshData> {
        (!self.mesh_scratch.is_empty()).then_some(self.mesh_scratch.as_ref())
    }

    /// Share the most recently built Gizmo mesh via cheap `Arc::clone` (OpenXR zero-copy · S14).
    #[inline]
    pub fn cached_mesh_arc(&self) -> Option<std::sync::Arc<GizmoMeshData>> {
        (!self.mesh_scratch.is_empty()).then(|| std::sync::Arc::clone(&self.mesh_scratch))
    }
}

fn should_emit_scrub(last_scrub_put_ms: Option<u64>, now_ms: u64) -> bool {
    last_scrub_put_ms.is_none_or(|prev| now_ms.saturating_sub(prev) >= GIZMO_SCRUB_PUT_MIN_MS)
}

fn dirty_mask_for_drag(mode: GizmoMode, multi: bool) -> u32 {
    const POS_ALL: u32 = scrub_dirty::X | scrub_dirty::Y | scrub_dirty::Z;
    const SCALE_ALL: u32 = scrub_dirty::SCALE_X | scrub_dirty::SCALE_Y | scrub_dirty::SCALE_Z;
    match mode {
        GizmoMode::Translate => POS_ALL,
        GizmoMode::Rotate => {
            if multi {
                POS_ALL | scrub_dirty::ROT
            } else {
                scrub_dirty::ROT
            }
        }
        GizmoMode::Scale => {
            if multi {
                POS_ALL | SCALE_ALL
            } else {
                SCALE_ALL
            }
        }
    }
}

fn emit_scrub_commands(targets: &[GizmoTargetPose], dirty_mask: u32) -> Vec<GizmoCommand> {
    targets
        .iter()
        .filter(|t| t.entity_id != 0)
        .map(|t| GizmoCommand::VolatileScrub {
            entity_id: t.entity_id,
            pos: t.pos,
            rot: [
                t.rot[0] as f64,
                t.rot[1] as f64,
                t.rot[2] as f64,
                t.rot[3] as f64,
            ],
            scale: [t.scale[0] as f64, t.scale[1] as f64, t.scale[2] as f64],
            dirty_mask,
        })
        .collect()
}
