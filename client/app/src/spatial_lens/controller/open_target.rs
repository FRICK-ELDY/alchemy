//! Target-focused Open Inspector entrypoint on [`SpatialLensController`] for Dev Tool (s-701).
//!
//! Guarantees:
//! - Opens the existing Spatial Lens (or keeps it open if already visible) targeting
//!   `target_entity` (`Some(eid)` selects that entity; `None` falls back to Root / unselected).
//! - Preserves view-only fail-closed gating when connected without `OPERATE_INSPECTOR`.
//! - Emits `SpawnSharedInspector` (recording `pending_selected_entity_on_bind` to emit
//!   `SetComponentField(SCENE_INSPECTOR_SELECTED_ENTITY)` once the new Slot binds) or updates an
//!   existing bound shared `SceneInspector` Slot via `InspectorAction`.
//!
//! Non-guarantees:
//! - Closing an already-open Lens (use `toggle_shared` for toggle behavior).

use std::time::Instant;

use glam::{Mat4, Vec3};

use crate::scene::SharedState;
use crate::spatial_lens::extract::SharedSpawnPending;
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::spatial_lens::shared_slot::{
    can_operate_shared_inspector, can_spawn_shared_inspector, list_live_scene_inspector_slots,
    resolve_scene_inspector_slot_pose, MAX_SHARED_INSPECTOR_SLOTS,
};
use crate::world_hit::Ray;

use super::session::{SpatialLensCommand, SpatialLensController};
use super::shared_slot::{compute_world_spawn_pose, SHARED_SPAWN_PENDING_TIMEOUT};

impl SpatialLensController {
    /// Open (or retarget if already open) the Spatial Lens for `target_entity` (`None` = Root · s-701).
    #[allow(clippy::too_many_arguments)]
    pub fn open_for_target(
        &mut self,
        target_entity: Option<u32>,
        eye: Vec3,
        look: Vec3,
        pick_ray: Option<Ray>,
        distance_m: f32,
        space_transform: Mat4,
        shared: &SharedState,
        frame: &FrameViewPair,
    ) -> (bool, Vec<SpatialLensCommand>) {
        let can_operate = can_operate_shared_inspector(shared);
        if can_spawn_shared_inspector(shared) && !can_operate {
            self.state.read_only = true;
            return (self.state.visible, Vec::new());
        }

        let mut cmds = Vec::new();
        let target_live =
            target_entity.filter(|&eid| frame.scene.is_empty() || frame.scene.is_live(eid));

        let apply_selection = |ctrl: &mut Self, target: Option<u32>| {
            if let Some(eid) = target {
                ctrl.state.select_entity(eid, &shared.epoch);
            } else {
                ctrl.state.clear_selection(&shared.epoch);
            }
        };

        if self.state.visible {
            apply_selection(self, target_live);
            if self.state.shared_slot_entity_id.is_none()
                && matches!(
                    self.state.shared_spawn_pending,
                    SharedSpawnPending::AwaitingBind(_)
                )
            {
                self.pending_selected_entity_on_bind = target_live;
            }
            if let Some(act) = self.state.shared_inspector_ref_action(
                frame,
                alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                target_live,
            ) {
                cmds.push(SpatialLensCommand::Action(act));
            }
            self.fresh_pack = false;
            return (true, cmds);
        }

        self.closing_slot_entity_ids
            .retain(|&eid| frame.scene.is_live(eid));
        if let Some(closing_eid) = self.state.closing_slot_entity_id {
            if !frame.scene.is_live(closing_eid) {
                self.state.closing_slot_entity_id = None;
            }
        }
        self.state.reset_panel_dimensions();
        apply_selection(self, target_live);
        self.open_in_front(eye, look, pick_ray, distance_m, shared, frame);

        if !can_spawn_shared_inspector(shared) {
            self.state.shared_slot_entity_id = None;
            self.state.shared_spawn_pending = SharedSpawnPending::None;
            self.state.closing_slot_entity_id = None;
            self.closing_slot_entity_ids.clear();
            self.state.read_only = !can_operate;
            return (true, cmds);
        }

        let live_ids = list_live_scene_inspector_slots(
            &frame.scene,
            &self.closing_slot_entity_ids,
            MAX_SHARED_INSPECTOR_SLOTS,
        );
        if let Some(&existing) = live_ids.first() {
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
            if let Some(act) = self.state.shared_inspector_ref_action(
                frame,
                alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                target_live,
            ) {
                cmds.push(SpatialLensCommand::Action(act));
            }
            return (true, cmds);
        }

        match self.state.shared_spawn_pending {
            SharedSpawnPending::AwaitingBind(started_at)
            | SharedSpawnPending::CancelOnBind(started_at)
                if started_at.elapsed() < SHARED_SPAWN_PENDING_TIMEOUT =>
            {
                self.state.shared_spawn_pending = SharedSpawnPending::AwaitingBind(started_at);
                self.pending_selected_entity_on_bind = target_live;
                return (true, cmds);
            }
            SharedSpawnPending::AwaitingBind(_) | SharedSpawnPending::CancelOnBind(_) => {
                self.state.shared_spawn_pending = SharedSpawnPending::None;
                self.pending_selected_entity_on_bind = None;
            }
            SharedSpawnPending::None => {}
        }

        let Some((pos_world, rot_world)) =
            compute_world_spawn_pose(eye, look, distance_m, space_transform)
        else {
            return (true, cmds);
        };
        self.state.shared_spawn_pending = SharedSpawnPending::AwaitingBind(Instant::now());
        self.pending_selected_entity_on_bind = target_live;
        cmds.push(SpatialLensCommand::SpawnSharedInspector {
            pos: pos_world,
            rot: rot_world,
            width_m: self.state.width_m,
            height_m: self.state.height_m,
            res_x: self.state.width_px,
            res_y: self.state.height_px,
        });
        (true, cmds)
    }
}
