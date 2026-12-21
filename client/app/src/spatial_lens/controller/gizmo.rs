//! 3D Gizmo and OpenXR two-hand direct manipulation wiring for [`SpatialLensController`] (S14).
//!
//! Guarantees: topmost-selected target collection, monotonic millisecond throttling, and pure
//! [`SpatialLensCommand`] conversion for both Desktop and OpenXR callers.
//! Non-guarantees: transport dispatch or Gizmo geometry rendering.

use std::time::Instant;

use glam::Vec3;

use crate::scene::SharedState;
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::world_hit::Ray;

use super::session::{SpatialLensCommand, SpatialLensController};

/// Process-local monotonic milliseconds for Gizmo scrub throttling.
///
/// `alchemy_client_core` は `std::time::Instant` を使えない（wasm 対応）ため、時刻源はネイティブ側の本ファイルで持つ。
#[inline]
fn gizmo_now_ms() -> u64 {
    static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

impl SpatialLensController {
    /// Collect live topmost world-space TRS targets for all currently selected entities in one pass (S14).
    ///
    /// Filters out selected descendants whose ancestor is already selected so parent World TRS
    /// transforms propagate cleanly without double-moving or chunk-boundary CAS failures, while
    /// preserving the primary selection at index `0` for `GizmoSpace::Local`.
    pub fn collect_selected_gizmo_targets(
        &self,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) -> Vec<alchemy_client_core::gizmo::GizmoTargetPose> {
        let live_ids: Vec<u32> = self
            .state
            .all_selected_entity_ids()
            .into_iter()
            .filter(|&id| frame.scene.is_live(id))
            .collect();
        let topmost =
            crate::spatial_lens::inspector_edit::filter_topmost_selected(&frame.scene, &live_ids);
        crate::spatial_lens::extract::world_trs_for_entities(&shared.epoch, &topmost)
    }

    /// Tick 3D Gizmo hover / drag / release using pre-collected targets and return a borrowed mesh (S14).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_gizmo_with_targets(
        &mut self,
        targets: &[alchemy_client_core::gizmo::GizmoTargetPose],
        camera_world_pos: Vec3,
        world_ray: Option<Ray>,
        primary_down: bool,
        blocked_by_ui: bool,
    ) -> (
        Vec<SpatialLensCommand>,
        Option<&alchemy_client_core::gizmo::GizmoMeshData>,
    ) {
        if !self.state.visible || self.state.read_only {
            self.gizmo.cancel();
            return (Vec::new(), None);
        }
        let ray_tuple = world_ray.map(|r| (r.origin, r.dir));
        let raw_cmds = self.gizmo.tick_pointer(
            targets,
            self.state.gizmo_mode,
            self.state.gizmo_space,
            self.state.gizmo_snap,
            camera_world_pos,
            ray_tuple,
            primary_down,
            blocked_by_ui,
            self.hit_t.is_some(),
            gizmo_now_ms(),
        );
        let cmds = raw_cmds.into_iter().map(map_gizmo_command).collect();
        let mesh = self.gizmo.build_mesh(
            targets,
            self.state.gizmo_mode,
            self.state.gizmo_space,
            camera_world_pos,
        );
        (cmds, mesh)
    }

    /// Tick 3D Gizmo hover / drag / release and build the current-frame 3D Gizmo mesh (S14).
    ///
    /// Shared by both Desktop (mouse ray) and OpenXR (laser ray in world space).
    #[allow(clippy::too_many_arguments)]
    pub fn tick_gizmo(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
        camera_world_pos: Vec3,
        world_ray: Option<Ray>,
        primary_down: bool,
        blocked_by_ui: bool,
    ) -> (
        Vec<SpatialLensCommand>,
        Option<&alchemy_client_core::gizmo::GizmoMeshData>,
    ) {
        if !self.state.visible || self.state.read_only {
            self.gizmo.cancel();
            return (Vec::new(), None);
        }
        let targets = self.collect_selected_gizmo_targets(shared, frame);
        self.tick_gizmo_with_targets(
            &targets,
            camera_world_pos,
            world_ray,
            primary_down,
            blocked_by_ui,
        )
    }

    /// Tick OpenXR two-hand direct manipulation using pre-collected targets (S14).
    pub fn tick_two_hand_with_targets(
        &mut self,
        targets: &[alchemy_client_core::gizmo::GizmoTargetPose],
        left_world_pos: Option<Vec3>,
        right_world_pos: Option<Vec3>,
        both_grab_down: bool,
        blocked_by_ui: bool,
    ) -> Vec<SpatialLensCommand> {
        if !self.state.visible || self.state.read_only {
            return Vec::new();
        }
        self.gizmo
            .tick_two_hand(
                targets,
                self.state.gizmo_snap,
                left_world_pos,
                right_world_pos,
                both_grab_down,
                blocked_by_ui,
                gizmo_now_ms(),
            )
            .into_iter()
            .map(map_gizmo_command)
            .collect()
    }
}

fn map_gizmo_command(cmd: alchemy_client_core::gizmo::GizmoCommand) -> SpatialLensCommand {
    match cmd {
        alchemy_client_core::gizmo::GizmoCommand::VolatileScrub {
            entity_id,
            pos,
            rot,
            scale,
            dirty_mask,
        } => SpatialLensCommand::VolatileTransformScrub {
            entity_id,
            pos,
            rot,
            scale,
            dirty_mask,
        },
        alchemy_client_core::gizmo::GizmoCommand::Commit(entries) => {
            SpatialLensCommand::CommitGizmoEntries(entries)
        }
    }
}
