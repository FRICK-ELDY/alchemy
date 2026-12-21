//! Shared room `SceneInspector` Slot lifecycle & multi-Slot sync on [`SpatialLensController`]
//! (s-886 / s-887).
//!
//! Guarantees:
//! - Room-wide live `SceneInspector` Slots (up to [`MAX_SHARED_INSPECTOR_SLOTS`]) are bound
//!   deterministically (`EntityId` ascending) with independent per-Slot [`SpatialLensState`],
//!   isolating volatile UI state (hover, scrub drafts, filter text, inline edits, scroll).
//! - Each bound Slot syncs `RootEntity` and `SelectedEntity` from `SceneStore` +
//!   `PendingEditOverlay` every frame so remote peer changes reflect immediately.
//! - Permission gate ([`can_operate_shared_inspector`]) enforces view-only mode fail-closed
//!   when connected without `OPERATE_INSPECTOR` (suppressing Spawn/Despawn and edits).
//! - Closing a shared Slot emits `DespawnSharedInspector` and tracks `closing_slot_entity_ids`
//!   to prevent RTT re-binding flicker; if other shared Slots remain, one promotes cleanly.
//!
//! Non-guarantees:
//! - Concurrent same-field edit consensus beyond existing SoftLease / CAS contracts.

use std::time::{Duration, Instant};

use alchemy_client_core::pending_edits::PendingEditOverlay;
use glam::{Mat4, Quat, Vec3};

use crate::scene::SharedState;
use crate::spatial_lens::extract::{SharedSpawnPending, SpatialLensState};
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::spatial_lens::shared_slot::{
    can_operate_shared_inspector, can_spawn_shared_inspector, compute_spawn_pose_in_front_of_ray,
    list_live_scene_inspector_slots, read_scene_inspector_refs, resolve_scene_inspector_cid,
    resolve_scene_inspector_slot_pose, ResolvedInspectorSlotPose, MAX_SHARED_INSPECTOR_SLOTS,
};
use crate::world_hit::Ray;

use super::session::{SpatialLensCommand, SpatialLensController};

/// Fail-safe expiry for an in-flight `SpawnSharedInspector` RTT so a lost or failed
/// publish cannot soft-lock future inspector toggles (s-886).
pub(super) const SHARED_SPAWN_PENDING_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn compute_world_spawn_pose(
    eye: Vec3,
    look: Vec3,
    distance_m: f32,
    space_transform: Mat4,
) -> Option<(Vec3, Quat)> {
    let det = space_transform.determinant();
    if !det.is_finite() || det.abs() <= 1e-8 {
        return None;
    }
    let (pos_space, rot_space) = compute_spawn_pose_in_front_of_ray(eye, look, distance_m);
    let world_mat =
        space_transform.inverse() * Mat4::from_rotation_translation(rot_space, pos_space);
    if !world_mat.is_finite() {
        return None;
    }
    let (_, rot_world, pos_world) = world_mat.to_scale_rotation_translation();
    if !pos_world.is_finite() {
        return None;
    }
    let rot_world = if rot_world.is_finite() && rot_world.length_squared() > 1e-8 {
        rot_world.normalize()
    } else {
        rot_space
    };
    Some((pos_world, rot_world))
}

fn apply_resolved_slot_pose_to(slot: &mut SpatialLensState, resolved: ResolvedInspectorSlotPose) {
    slot.world_matrix = resolved.world_matrix;
    slot.width_m = resolved.width_m;
    slot.height_m = resolved.height_m;
    slot.width_px = resolved.width_px;
    slot.height_px = resolved.height_px;
}

fn sync_slot_refs_and_mode(
    slot: &mut SpatialLensState,
    shared: &SharedState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    read_only: bool,
) {
    slot.read_only = read_only;
    if read_only {
        if let Some(prev) = slot.scrub.take() {
            shared.pending_local.clear(prev.entity_id);
        }
        slot.reset_transient_ui();
    }
    let Some(slot_eid) = slot.shared_slot_entity_id else {
        return;
    };
    let Some(cid) = resolve_scene_inspector_cid(&frame.scene, slot_eid) else {
        return;
    };
    let (root_eid, selected_eid) = read_scene_inspector_refs(&frame.scene, pending, slot_eid, cid);
    slot.set_root_entity_id(root_eid);
    if root_eid.is_some() {
        slot.hierarchy_root_open = true;
    }
    if slot.selected_entity_id != selected_eid {
        slot.selected_entity_id = selected_eid;
        slot.multi_selected.clear();
        if selected_eid.is_some() {
            slot.hierarchy_root_open = true;
        }
        // Clear stale volatile edits aimed at a different entity without disturbing
        // unrelated local state (e.g. hierarchy search filter or scroll).
        if let Some(prev) = slot.scrub.as_ref() {
            if Some(prev.entity_id) != selected_eid {
                if let Some(dropped) = slot.scrub.take() {
                    shared.pending_local.clear(dropped.entity_id);
                }
            }
        }
        slot.scalar_scrub = None;
        slot.draft = None;
        slot.name_editing = false;
        slot.close_attach_browser();
    }
}

impl SpatialLensController {
    /// Clear any in-flight `SpawnSharedInspector` pending latch after a local publish failure
    /// so subsequent toggles can retry immediately without waiting for timeout (s-886).
    #[inline]
    pub fn clear_pending_shared_spawn(&mut self) {
        self.state.shared_spawn_pending = SharedSpawnPending::None;
        self.pending_selected_entity_on_bind = None;
    }

    pub(super) fn record_closing_slot(&mut self, entity_id: u32) {
        self.state.closing_slot_entity_id = Some(entity_id);
        if !self.closing_slot_entity_ids.contains(&entity_id) {
            self.closing_slot_entity_ids.push(entity_id);
        }
    }

    pub(super) fn promote_next_extra_or_close(&mut self, shared: &SharedState) {
        if !self.extra_slots.is_empty() {
            let next = self.extra_slots.remove(0);
            if let Some(prev) = self.state.scrub.take() {
                shared.pending_local.clear(prev.entity_id);
            }
            self.state = next;
            self.state.visible = true;
            self.primary_was_down = false;
            self.last_scrub_put = None;
            self.fresh_pack = false;
        } else {
            self.close(shared);
        }
    }

    /// Spawn an additional shared `SceneInspector` Slot in front of `(eye, look)` (s-887).
    ///
    /// Fail-closed returns `None` when offline, view-only (`!can_operate_shared_inspector`),
    /// at [`MAX_SHARED_INSPECTOR_SLOTS`], or when the pose transform is degenerate.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_additional_shared(
        &mut self,
        eye: Vec3,
        look: Vec3,
        distance_m: f32,
        space_transform: Mat4,
        shared: &SharedState,
    ) -> Option<SpatialLensCommand> {
        if !can_spawn_shared_inspector(shared) || !can_operate_shared_inspector(shared) {
            return None;
        }
        if self.visible_panel_count() >= MAX_SHARED_INSPECTOR_SLOTS {
            return None;
        }
        let (pos_world, rot_world) =
            compute_world_spawn_pose(eye, look, distance_m, space_transform)?;
        Some(SpatialLensCommand::SpawnSharedInspector {
            pos: pos_world,
            rot: rot_world,
            width_m: crate::spatial_lens::extract::DEFAULT_PANEL_WIDTH_M,
            height_m: crate::spatial_lens::extract::DEFAULT_PANEL_HEIGHT_M,
            res_x: crate::spatial_lens::extract::DEFAULT_PANEL_WIDTH_PX,
            res_y: crate::spatial_lens::extract::DEFAULT_PANEL_HEIGHT_PX,
        })
    }

    /// Toggle visibility with shared `SceneInspector` Slot Spawn/Despawn command emission (s-886 / s-887).
    ///
    /// When connected with `OPERATE_INSPECTOR`, opening spawns a shared `SceneInspector` Slot
    /// in world space (unless a live Slot already exists) and closing emits `DespawnSharedInspector`
    /// for the active panel (promoting any remaining shared panel). When connected without
    /// `OPERATE_INSPECTOR`, fail-closed suppresses Spawn/Despawn (view-only). When offline,
    /// preserves the local SpatialLens fallback.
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
        let can_operate = can_operate_shared_inspector(shared);
        if can_spawn_shared_inspector(shared) && !can_operate {
            self.state.read_only = true;
            return (self.state.visible, None);
        }
        if self.state.visible {
            let cmd = match self.state.shared_slot_entity_id.take() {
                Some(entity_id) => {
                    self.record_closing_slot(entity_id);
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
            self.promote_next_extra_or_close(shared);
            return (self.state.visible, cmd);
        }
        self.closing_slot_entity_ids
            .retain(|&eid| frame.scene.is_live(eid));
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
            self.closing_slot_entity_ids.clear();
            self.state.read_only = !can_operate;
            return (true, None);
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
        let Some((pos_world, rot_world)) =
            compute_world_spawn_pose(eye, look, distance_m, space_transform)
        else {
            return (true, None);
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

    /// Synchronize all live room `SceneInspector` Slots, poses, `RootEntity` / `SelectedEntity`
    /// refs, and permission-gate read-only mode from `SceneStore` (s-886 / s-887).
    ///
    /// Returns `Some(DespawnSharedInspector)` when a locally cancelled in-flight Spawn arrives
    /// after the user already closed the panel, or `Some(SpatialLensCommand::Action(..))` to
    /// apply a deferred Dev Tool `SCENE_INSPECTOR_SELECTED_ENTITY` selection right after a newly
    /// spawned shared Slot binds (s-886 / s-701).
    pub fn sync_shared_slot_from_scene(
        &mut self,
        shared: &SharedState,
        frame: &FrameViewPair,
        space_transform: Mat4,
    ) -> Option<SpatialLensCommand> {
        let read_only = !can_operate_shared_inspector(shared);
        if !can_spawn_shared_inspector(shared) {
            self.state.shared_spawn_pending = SharedSpawnPending::None;
            self.pending_selected_entity_on_bind = None;
        } else if let SharedSpawnPending::AwaitingBind(started_at)
        | SharedSpawnPending::CancelOnBind(started_at) = self.state.shared_spawn_pending
        {
            if started_at.elapsed() >= SHARED_SPAWN_PENDING_TIMEOUT {
                self.state.shared_spawn_pending = SharedSpawnPending::None;
                self.pending_selected_entity_on_bind = None;
            }
        }
        if let Some(closing_eid) = self.state.closing_slot_entity_id {
            if frame.scene.is_live(closing_eid) {
                if !self.closing_slot_entity_ids.contains(&closing_eid) {
                    self.closing_slot_entity_ids.push(closing_eid);
                }
            } else {
                self.state.closing_slot_entity_id = None;
            }
        }
        self.closing_slot_entity_ids
            .retain(|&eid| frame.scene.is_live(eid));

        let live_ids = list_live_scene_inspector_slots(
            &frame.scene,
            &self.closing_slot_entity_ids,
            MAX_SHARED_INSPECTOR_SLOTS,
        );

        // Cancel-on-bind race: user closed while local Spawn was in flight.
        if self.state.shared_slot_entity_id.is_none()
            && self.extra_slots.is_empty()
            && matches!(
                self.state.shared_spawn_pending,
                SharedSpawnPending::CancelOnBind(_)
            )
        {
            if let Some(&found) = live_ids.first() {
                self.state.shared_spawn_pending = SharedSpawnPending::None;
                if !read_only {
                    self.record_closing_slot(found);
                    return Some(SpatialLensCommand::DespawnSharedInspector { entity_id: found });
                }
            }
        }

        // Remove despawned extra Slots first so promotion only sees live Slots.
        self.extra_slots.retain(|slot| {
            slot.shared_slot_entity_id
                .is_some_and(|eid| live_ids.contains(&eid))
        });

        // If the active bound Slot vanished externally, promote the next live Slot or close.
        if let Some(bound_eid) = self.state.shared_slot_entity_id {
            if !live_ids.contains(&bound_eid) {
                self.state.shared_slot_entity_id = None;
                self.state.shared_spawn_pending = SharedSpawnPending::None;
                self.promote_next_extra_or_close(shared);
            }
        }

        // Pass 1 (unlocked): resolve display poses and bind any newly discovered live Slots.
        // Kept outside `pending_edits` lock because `resolve_scene_inspector_slot_pose` reads
        // `pending_edits` internally.
        let mut newly_bound_primary = false;
        for &eid in &live_ids {
            if self.state.shared_slot_entity_id == Some(eid) {
                if let Some(resolved) = resolve_scene_inspector_slot_pose(
                    &frame.scene,
                    shared,
                    frame.display.as_deref(),
                    eid,
                    space_transform,
                ) {
                    self.apply_resolved_slot_pose(resolved);
                }
                continue;
            }
            if let Some(extra) = self
                .extra_slots
                .iter_mut()
                .find(|s| s.shared_slot_entity_id == Some(eid))
            {
                if let Some(resolved) = resolve_scene_inspector_slot_pose(
                    &frame.scene,
                    shared,
                    frame.display.as_deref(),
                    eid,
                    space_transform,
                ) {
                    apply_resolved_slot_pose_to(extra, resolved);
                    self.fresh_pack = false;
                }
                continue;
            }
            // Newly discovered live Slot: wait until a valid pose is available to avoid flashing.
            let Some(resolved) = resolve_scene_inspector_slot_pose(
                &frame.scene,
                shared,
                frame.display.as_deref(),
                eid,
                space_transform,
            ) else {
                continue;
            };
            if self.state.shared_slot_entity_id.is_none() {
                self.state.shared_slot_entity_id = Some(eid);
                self.state.shared_spawn_pending = SharedSpawnPending::None;
                self.state.visible = true;
                self.apply_resolved_slot_pose(resolved);
                newly_bound_primary = true;
            } else {
                let mut new_slot = SpatialLensState::default();
                new_slot.visible = true;
                new_slot.shared_slot_entity_id = Some(eid);
                new_slot.read_only = read_only;
                new_slot.set_local_actor_id(shared.local_actor_id());
                apply_resolved_slot_pose_to(&mut new_slot, resolved);
                self.extra_slots.push(new_slot);
                self.fresh_pack = false;
            }
        }

        // Pass 2 (single lock, zero clone): sync `RootEntity` / `SelectedEntity` and `read_only`.
        {
            let pending = shared
                .pending_edits
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if self.state.shared_slot_entity_id.is_some() {
                sync_slot_refs_and_mode(&mut self.state, shared, frame, &pending, read_only);
            }
            for extra in &mut self.extra_slots {
                sync_slot_refs_and_mode(extra, shared, frame, &pending, read_only);
            }
        }

        // Offline local fallback panel also respects `read_only` (false when disconnected).
        if self.state.shared_slot_entity_id.is_none() {
            self.state.read_only = read_only;
        }
        // Apply deferred Dev Tool target selection after newly spawned shared Slot binds (s-701).
        if newly_bound_primary {
            if let Some(target) = self.pending_selected_entity_on_bind.take() {
                if !read_only && frame.scene.is_live(target) {
                    self.state.select_entity(target, &shared.epoch);
                    if let Some(act) = self.state.shared_inspector_ref_action(
                        frame,
                        alchemy_protocol::edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
                        Some(target),
                    ) {
                        return Some(SpatialLensCommand::Action(act));
                    }
                }
            }
        }
        None
    }

    #[inline]
    pub(super) fn apply_resolved_slot_pose(&mut self, resolved: ResolvedInspectorSlotPose) {
        apply_resolved_slot_pose_to(&mut self.state, resolved);
        self.fresh_pack = false;
    }
}
