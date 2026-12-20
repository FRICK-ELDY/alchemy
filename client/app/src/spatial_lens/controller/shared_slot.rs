//! Shared room `SceneInspector` Slot lifecycle methods on [`SpatialLensController`] (s-886).
//!
//! Guarantees:
//! - Opening while connected emits `SpawnSharedInspector` (world-space pose via
//!   `space_transform.inverse()`) unless a live `SceneInspector` Slot already exists.
//! - Closing emits `DespawnSharedInspector` and marks `closing_slot_entity_id` to prevent
//!   RTT re-binding flicker.
//! - Per-frame `sync_shared_slot_from_scene` binds live room `SceneInspector` Slots, tracks
//!   live Grab/DisplayFrame transforms with zero lag, and closes immediately on external Despawn.
//!
//! Non-guarantees:
//! - Multi-panel management or permission gates (see s-887).

use std::time::{Duration, Instant};

use glam::{Mat4, Vec3};

use crate::scene::SharedState;
use crate::spatial_lens::extract::SharedSpawnPending;
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::spatial_lens::shared_slot::{
    can_spawn_shared_inspector, compute_spawn_pose_in_front_of_ray, find_live_scene_inspector_slot,
    resolve_scene_inspector_slot_pose, ResolvedInspectorSlotPose,
};
use crate::world_hit::Ray;

use super::session::{SpatialLensCommand, SpatialLensController};

/// Fail-safe expiry for an in-flight `SpawnSharedInspector` RTT so a lost or failed
/// publish cannot soft-lock future inspector toggles (s-886).
const SHARED_SPAWN_PENDING_TIMEOUT: Duration = Duration::from_secs(10);

impl SpatialLensController {
    /// Clear any in-flight `SpawnSharedInspector` pending latch after a local publish failure
    /// so subsequent toggles can retry immediately without waiting for timeout (s-886).
    #[inline]
    pub fn clear_pending_shared_spawn(&mut self) {
        self.state.shared_spawn_pending = SharedSpawnPending::None;
    }

    /// Toggle visibility with shared `SceneInspector` Slot Spawn/Despawn command emission (s-886).
    ///
    /// When connected to a room (`can_spawn_shared_inspector`), opening spawns a shared
    /// `SceneInspector` Slot in world space (derived via `space_transform.inverse()`) and closing
    /// emits `DespawnSharedInspector`. When offline, preserves the local SpatialLens fallback.
    #[allow(clippy::too_many_arguments)]
    pub fn toggle_shared(
        &mut self,
        eye: Vec3,
        look: Vec3,
        pick_ray: Option<Ray>,
        distance_m: f32,
        space_transform: Mat4,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) -> (bool, Option<SpatialLensCommand>) {
        if self.state.visible {
            let cmd = match self.state.shared_slot_entity_id.take() {
                Some(entity_id) => {
                    self.state.closing_slot_entity_id = Some(entity_id);
                    self.state.shared_spawn_pending = SharedSpawnPending::None;
                    Some(SpatialLensCommand::DespawnSharedInspector { entity_id })
                }
                None => {
                    if let SharedSpawnPending::AwaitingBind(started_at) =
                        self.state.shared_spawn_pending
                    {
                        self.state.shared_spawn_pending =
                            SharedSpawnPending::CancelOnBind(started_at);
                    }
                    None
                }
            };
            self.close(shared);
            return (false, cmd);
        }
        if let Some(closing_eid) = self.state.closing_slot_entity_id {
            if !frame.scene.is_live(closing_eid) {
                self.state.closing_slot_entity_id = None;
            }
        }
        self.state.reset_panel_dimensions();
        self.open_in_front(eye, look, pick_ray, distance_m, shared, frame);
        if !can_spawn_shared_inspector(shared) {
            self.state.shared_slot_entity_id = None;
            self.state.shared_spawn_pending = SharedSpawnPending::None;
            self.state.closing_slot_entity_id = None;
            return (true, None);
        }
        if let Some(existing) =
            find_live_scene_inspector_slot(&frame.scene, None, self.state.closing_slot_entity_id)
        {
            self.state.shared_slot_entity_id = Some(existing);
            self.state.shared_spawn_pending = SharedSpawnPending::None;
            if let Some(resolved) = resolve_scene_inspector_slot_pose(
                &frame.scene,
                shared,
                frame.display.as_deref(),
                existing,
                space_transform,
            ) {
                self.apply_resolved_slot_pose(resolved);
            }
            return (true, None);
        }
        match self.state.shared_spawn_pending {
            SharedSpawnPending::AwaitingBind(started_at)
            | SharedSpawnPending::CancelOnBind(started_at)
                if started_at.elapsed() < SHARED_SPAWN_PENDING_TIMEOUT =>
            {
                self.state.shared_spawn_pending = SharedSpawnPending::AwaitingBind(started_at);
                return (true, None);
            }
            SharedSpawnPending::AwaitingBind(_) | SharedSpawnPending::CancelOnBind(_) => {
                self.state.shared_spawn_pending = SharedSpawnPending::None;
            }
            SharedSpawnPending::None => {}
        }
        let det = space_transform.determinant();
        if !det.is_finite() || det.abs() <= 1e-8 {
            return (true, None);
        }
        let (pos_space, rot_space) = compute_spawn_pose_in_front_of_ray(eye, look, distance_m);
        let world_mat =
            space_transform.inverse() * Mat4::from_rotation_translation(rot_space, pos_space);
        if !world_mat.is_finite() {
            return (true, None);
        }
        let (_, rot_world, pos_world) = world_mat.to_scale_rotation_translation();
        if !pos_world.is_finite() {
            return (true, None);
        }
        let rot_world = if rot_world.is_finite() && rot_world.length_squared() > 1e-8 {
            rot_world.normalize()
        } else {
            rot_space
        };
        self.state.shared_spawn_pending = SharedSpawnPending::AwaitingBind(Instant::now());
        (
            true,
            Some(SpatialLensCommand::SpawnSharedInspector {
                pos: pos_world,
                rot: rot_world,
                width_m: self.state.width_m,
                height_m: self.state.height_m,
                res_x: self.state.width_px,
                res_y: self.state.height_px,
            }),
        )
    }

    /// Synchronize local `SpatialLensState` binding and world/stage pose from room `SceneStore`
    /// `SceneInspector` Slots (s-886).
    ///
    /// Returns `Some(DespawnSharedInspector)` when a locally cancelled in-flight Spawn arrives
    /// after the user already closed the panel, suppressing re-appearance and cleaning up the Slot.
    pub fn sync_shared_slot_from_scene(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
        space_transform: Mat4,
    ) -> Option<SpatialLensCommand> {
        if !can_spawn_shared_inspector(shared) {
            self.state.shared_spawn_pending = SharedSpawnPending::None;
        } else if let SharedSpawnPending::AwaitingBind(started_at)
        | SharedSpawnPending::CancelOnBind(started_at) = self.state.shared_spawn_pending
        {
            if started_at.elapsed() >= SHARED_SPAWN_PENDING_TIMEOUT {
                self.state.shared_spawn_pending = SharedSpawnPending::None;
            }
        }
        if let Some(closing_eid) = self.state.closing_slot_entity_id {
            if !frame.scene.is_live(closing_eid) {
                self.state.closing_slot_entity_id = None;
            }
        }
        if let Some(bound_eid) = self.state.shared_slot_entity_id {
            if find_live_scene_inspector_slot(
                &frame.scene,
                Some(bound_eid),
                self.state.closing_slot_entity_id,
            ) == Some(bound_eid)
            {
                if let Some(resolved) = resolve_scene_inspector_slot_pose(
                    &frame.scene,
                    shared,
                    frame.display.as_deref(),
                    bound_eid,
                    space_transform,
                ) {
                    self.apply_resolved_slot_pose(resolved);
                }
            } else {
                self.state.shared_slot_entity_id = None;
                self.state.shared_spawn_pending = SharedSpawnPending::None;
                self.close(shared);
            }
            return None;
        }
        if let Some(found) =
            find_live_scene_inspector_slot(&frame.scene, None, self.state.closing_slot_entity_id)
        {
            if matches!(
                self.state.shared_spawn_pending,
                SharedSpawnPending::CancelOnBind(_)
            ) {
                self.state.shared_spawn_pending = SharedSpawnPending::None;
                self.state.closing_slot_entity_id = Some(found);
                return Some(SpatialLensCommand::DespawnSharedInspector { entity_id: found });
            }
            let resolved = resolve_scene_inspector_slot_pose(
                &frame.scene,
                shared,
                frame.display.as_deref(),
                found,
                space_transform,
            )?;
            self.state.shared_slot_entity_id = Some(found);
            self.state.shared_spawn_pending = SharedSpawnPending::None;
            self.state.visible = true;
            self.apply_resolved_slot_pose(resolved);
        }
        None
    }

    #[inline]
    fn apply_resolved_slot_pose(&mut self, resolved: ResolvedInspectorSlotPose) {
        self.state.world_matrix = resolved.world_matrix;
        self.state.width_m = resolved.width_m;
        self.state.height_m = resolved.height_m;
        self.state.width_px = resolved.width_px;
        self.state.height_px = resolved.height_px;
        self.fresh_pack = false;
    }
}
