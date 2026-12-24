//! Per-frame Spatial Lens packing, ray picking, stickiness, click, and POS/scalar scrub tick.
//!
//! Guarantees: press-time `expected_hash` preservation for 2D POS scrubs, throttled volatile
//! scrub overlays (≤ 30 Hz), and identical click/scrub semantics across Desktop and OpenXR.
//! Non-guarantees: transport dispatch or 3D Gizmo drag handling (see `gizmo`).

use std::time::{Duration, Instant};

use crate::scene::SharedState;
use crate::spatial_lens::extract::{
    decode_inspector_pos_binding, inspector_pos_axis, inspector_secondary_axis, row_id_for_entity,
    scrub_selected_entity, world_pos_xyz, InspectorScalarScrub, InspectorScrub,
    INSPECTOR_SCRUB_M_PER_PX, INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX,
};
use crate::spatial_lens::frame_view::FrameViewPair;
use crate::spatial_lens::hit::pick_panel;
use crate::spatial_lens::inspector_edit::expected_hash_for_axis;
use crate::spatial_lens::laser::InteractionLaserConfig;
use crate::sync::pending_local_ops::PendingPose;
use crate::world_hit::Ray;

use super::session::{SpatialLensCommand, SpatialLensController, SpatialLensPointerInput};

/// Minimum interval between volatile POS scrub puts (≤ 30 Hz · x012a).
const SCRUB_PUT_MIN: Duration = Duration::from_nanos(1_000_000_000 / 30);

impl SpatialLensController {
    /// Run one frame of Spatial Lens packing, ray picking, stickiness, click & scrub handling
    /// in world space (`space_transform = Mat4::IDENTITY`).
    pub fn tick(
        &mut self,
        input: SpatialLensPointerInput,
        shared: &SharedState,
        frame: &FrameViewPair,
        laser_cfg: &InteractionLaserConfig,
    ) -> Vec<SpatialLensCommand> {
        self.tick_with_space(input, glam::Mat4::IDENTITY, shared, frame, laser_cfg)
    }

    /// Run one frame of Spatial Lens shared-Slot pose sync, packing, ray picking, stickiness,
    /// click & scrub handling in `space_transform` (`Mat4::IDENTITY` on Desktop; `floor_model` on XR · s-886).
    pub fn tick_with_space(
        &mut self,
        input: SpatialLensPointerInput,
        space_transform: glam::Mat4,
        shared: &SharedState,
        frame: &FrameViewPair,
        laser_cfg: &InteractionLaserConfig,
    ) -> Vec<SpatialLensCommand> {
        let sync_cmd = self.sync_shared_slot_from_scene(shared, frame, space_transform);
        let mut commands = self.tick_without_slot_sync(input, shared, frame, laser_cfg);
        if let Some(cmd) = sync_cmd {
            commands.insert(0, cmd);
        }
        commands
    }

    /// Run one frame of Spatial Lens packing, ray picking, stickiness, click & scrub handling
    /// assuming [`Self::sync_shared_slot_from_scene`] has already been called for this frame (s-886).
    pub fn tick_without_slot_sync(
        &mut self,
        input: SpatialLensPointerInput,
        shared: &SharedState,
        frame: &FrameViewPair,
        laser_cfg: &InteractionLaserConfig,
    ) -> Vec<SpatialLensCommand> {
        let mut commands = Vec::new();
        let actor_id = shared.local_actor_id();
        self.state.set_local_actor_id(actor_id);
        for extra in &mut self.extra_slots {
            extra.set_local_actor_id(actor_id);
        }
        if !self.state.visible {
            if let Some(prev) = self.state.scrub.take() {
                shared.pending_local.clear(prev.entity_id);
            }
            self.state.soft_lease = None;
            self.held_ref = None;
            self.headers.clear();
            self.prims.clear();
            self.panel_owners.clear();
            self.state.hovered_binding = 0;
            self.state.last_hover_detached_code = false;
            self.hit_t = None;
            self.last_tick = None;
            self.fresh_pack = false;
            self.primary_was_down = false;
            return commands;
        }

        let now = Instant::now();
        let dt = self
            .last_tick
            .map(|t| now.duration_since(t).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(1.0 / 240.0, 0.05);
        self.last_tick = Some(now);

        if let Some(eid) = scrub_selected_entity(&mut self.state, frame) {
            shared.pending_local.clear(eid);
        }
        for extra in &mut self.extra_slots {
            if let Some(eid) = scrub_selected_entity(extra, frame) {
                shared.pending_local.clear(eid);
            }
        }
        crate::sync::epoch_view::scrub_xray_row(&shared.epoch);
        // Intentional: while Lens holds a live selection, it owns Tape X-Ray
        // (Settings Hierarchy click also writes xray_row; Lens wins each tick when selected).
        if let Some(eid) = self.state.selected_entity_id {
            if let Some(row) = row_id_for_entity(&shared.epoch, eid) {
                shared.epoch.set_xray_row(Some(row));
            }
        }
        self.refresh_soft_lease_chrome(shared);

        if let Some(ray) = input.ray {
            let dir = [ray.dir.x, ray.dir.y, ray.dir.z];
            if input.ray_already_smoothed {
                self.laser.snap_direction(dir);
            } else {
                let _ = self.laser.update_smoothed_direction(dir, laser_cfg, dt);
            }
        }

        // Pack unless `open_in_front` already packed this frame. Hover fill uses prior
        // `hovered_binding` (1-frame lag by design — avoids a second hierarchy walk).
        let skip_pack = self.fresh_pack
            && self.extra_slots.is_empty()
            && !self.state.formula_text.is_detached_visible()
            && !self.state.shader_text.is_detached_visible();
        self.fresh_pack = false;
        if !skip_pack {
            self.state.refresh_lod(input.eye_pos);
            for extra in &mut self.extra_slots {
                extra.refresh_lod(input.eye_pos);
            }
            self.pack_all_panels(shared, frame, None);
        }

        let hit = input.ray.and_then(|ray| {
            let pick_ray = if input.ray_already_smoothed {
                ray
            } else {
                let smooth_dir = self.smoothed_dir();
                let dir = if smooth_dir.length_squared() > 1e-6 {
                    smooth_dir
                } else {
                    ray.dir
                };
                Ray {
                    origin: ray.origin,
                    dir,
                }
            };
            pick_panel(pick_ray, &self.headers, &self.prims)
        });
        // Multi-panel focus routing (s-887 / s-1061): distinguish Detached Code Editor panels
        // from extra shared SceneInspector slots via `panel_owners`.
        let scrub_active = self.state.scrub.is_some() || self.state.scalar_scrub.is_some();
        let hit_owner = hit
            .as_ref()
            .and_then(|h| self.panel_owners.get(h.panel_index as usize).copied());
        if !scrub_active {
            if let Some(super::session::PanelOwner::ExtraInspector(extra_idx)) = hit_owner {
                if extra_idx < self.extra_slots.len() {
                    self.state.hovered_binding = 0;
                    self.state.last_hover_uv = None;
                    self.state.last_hover_detached_code = false;
                    std::mem::swap(&mut self.state, &mut self.extra_slots[extra_idx]);
                    // Keep controller-wide spawn pending tracking on `self.state`.
                    std::mem::swap(
                        &mut self.state.shared_spawn_pending,
                        &mut self.extra_slots[extra_idx].shared_spawn_pending,
                    );
                    self.refresh_soft_lease_chrome(shared);
                }
            }
        }
        self.state.last_hover_detached_code = matches!(
            hit_owner,
            Some(super::session::PanelOwner::DetachedCodeEditor)
        );
        self.hit_t = hit.as_ref().map(|h| h.t);
        let hit_for_active = hit.filter(|h| !scrub_active || h.panel_index == 0);
        let (raw_uv, hovered, rect) = match hit_for_active {
            Some(h) => (h.uv_px, h.binding_id, h.rect_px),
            None => ([0.0, 0.0], 0, [0.0; 4]),
        };
        let (_sticky_uv, binding) = self.laser.apply_stickiness_and_press_lock(
            raw_uv,
            hovered,
            rect,
            input.trigger_analog,
            laser_cfg,
            dt,
        );
        self.state.hovered_binding = if self.state.read_only { 0 } else { binding };
        self.state.last_hover_uv = hit_for_active.as_ref().map(|h| h.uv_px);

        // Scrub UV is independent of stickiness/press-lock: panel hit → live UV;
        // miss while primary held → last-good UV (never miss sentinel `[0,0]`).
        let panel_hit = hit_for_active.as_ref().map(|h| (h.uv_px, h.binding_id));
        if self.state.read_only {
            self.primary_was_down = input.primary_down;
            if let Some(prev) = self.state.scrub.take() {
                shared.pending_local.clear(prev.entity_id);
            }
            self.held_ref = None;
            self.state.reset_transient_ui();
        } else {
            self.tick_interaction(
                input.primary_down,
                input.active_grab_entity,
                shared,
                frame,
                panel_hit,
                &mut commands,
            );
        }
        if !self.state.visible {
            if let Some(closing_eid) = self.state.closing_slot_entity_id {
                self.record_closing_slot(closing_eid);
            }
            if !self.extra_slots.is_empty() {
                self.promote_next_extra_or_close(shared);
                self.pack_all_panels(shared, frame, None);
            } else {
                if let Some(prev) = self.state.scrub.take() {
                    shared.pending_local.clear(prev.entity_id);
                }
                self.headers.clear();
                self.prims.clear();
                self.panel_owners.clear();
                self.state.hovered_binding = 0;
                self.state.last_hover_detached_code = false;
                self.hit_t = None;
                self.fresh_pack = false;
            }
        }
        commands
    }

    fn tick_interaction(
        &mut self,
        primary_down: bool,
        active_grab_entity: Option<u32>,
        shared: &SharedState,
        frame: &FrameViewPair,
        panel_hit: Option<([f32; 2], u32)>,
        commands: &mut Vec<SpatialLensCommand>,
    ) {
        let rising = primary_down && !self.primary_was_down;
        self.primary_was_down = primary_down;

        // Click outside the Lens: leave Name / Formula code typing and close the Attach popup (I-1 / S13 / s-1061).
        if rising && panel_hit.is_none() {
            if let Some(act) = self.state.finish_name_edit() {
                commands.push(SpatialLensCommand::Action(act));
            }
            self.state.formula_text.end_edit();
            self.state.shader_text.end_edit();
            self.state.close_attach_browser();
        }

        // S7: discrete UI clicks (Home / Clear / Hierarchy / Name / Attach / Component Header / Enum)
        // and horizontal scalar scrub (Component Float fields; drag updates draft, release commits).
        if primary_down {
            if self.state.scalar_scrub.is_none() && self.state.scrub.is_none() && rising {
                if let Some((uv, binding)) = panel_hit {
                    let pending = shared
                        .pending_edits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    let (consumed, action) = self.state.handle_click_with_held_ref(
                        binding,
                        frame,
                        &pending,
                        &shared.epoch,
                        self.held_ref,
                    );
                    if let Some(act) = action {
                        commands.push(SpatialLensCommand::Action(act));
                    }
                    if consumed {
                        return;
                    }
                    if let Some(base_value) =
                        self.state
                            .scalar_value_for_binding(binding, frame, &pending, &shared.epoch)
                    {
                        self.state.scalar_scrub = Some(InspectorScalarScrub {
                            field_binding: binding,
                            start_u: uv[0],
                            base_value,
                        });
                        return;
                    }
                }
            }
            if let Some(s) = self.state.scalar_scrub {
                if let Some((uv, _)) = panel_hit {
                    let pending = shared
                        .pending_edits
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let du_px = uv[0] - s.start_u;
                    self.state.apply_scalar_drag_for_binding(
                        s.field_binding,
                        frame,
                        &pending,
                        s.base_value,
                        s.start_u,
                        du_px,
                    );
                }
                return;
            }
        } else if self.state.scalar_scrub.is_some() {
            if let Some(act) = self.state.finish_scalar_drag(&shared.epoch) {
                commands.push(SpatialLensCommand::Action(act));
            }
        }

        if primary_down {
            if self.state.scrub.is_none() && rising {
                let Some((uv, binding)) = panel_hit else {
                    return;
                };
                if decode_inspector_pos_binding(binding).is_none() {
                    return;
                }
                let Some(entity_id) = self.state.selected_entity_id else {
                    return;
                };
                if inspector_pos_axis(binding).is_none() {
                    return;
                }
                let Some(row) = row_id_for_entity(&shared.epoch, entity_id) else {
                    return;
                };
                let Some(base_xyz) = world_pos_xyz(&shared.epoch, row) else {
                    return;
                };
                let mut expected_hash = [[0u8; 32]; 3];
                for (i, &v) in base_xyz.iter().enumerate() {
                    expected_hash[i] = expected_hash_for_axis(v);
                }
                self.state.scrub = Some(InspectorScrub {
                    field_binding: binding,
                    row,
                    entity_id,
                    start_uv: uv,
                    last_uv: uv,
                    base_xyz,
                    draft_xyz: base_xyz,
                    dirty: [false; 3],
                    expected_hash,
                });
            }

            let preview = {
                let Some(scrub) = self.state.scrub.as_mut() else {
                    return;
                };
                let Some(primary) = inspector_pos_axis(scrub.field_binding) else {
                    return;
                };
                let secondary = inspector_secondary_axis(primary);
                let uv = match panel_hit {
                    Some((uv, _)) => {
                        scrub.last_uv = uv;
                        uv
                    }
                    None => scrub.last_uv,
                };
                let du = (uv[0] - scrub.start_uv[0]) as f64;
                let dv = (uv[1] - scrub.start_uv[1]) as f64;
                // Dirty vs press-time base (Commit absolute). Preview blends Curr for
                // non-dirty axes so physics drift follows until release (x00f2 / x00f4).
                scrub.dirty = [false; 3];
                let mut primary_v = scrub.base_xyz[primary] + du * INSPECTOR_SCRUB_M_PER_PX;
                if !primary_v.is_finite() {
                    primary_v = scrub.base_xyz[primary];
                }
                if (primary_v - scrub.base_xyz[primary]).abs() > f64::EPSILON {
                    scrub.dirty[primary] = true;
                    scrub.draft_xyz[primary] = primary_v;
                } else {
                    scrub.draft_xyz[primary] = scrub.base_xyz[primary];
                }
                let secondary_v = scrub.base_xyz[secondary] + dv * INSPECTOR_SCRUB_M_PER_PX;
                if secondary_v.is_finite()
                    && dv.abs() >= INSPECTOR_SCRUB_SECONDARY_DEADZONE_PX
                    && (secondary_v - scrub.base_xyz[secondary]).abs() > f64::EPSILON
                {
                    scrub.dirty[secondary] = true;
                    scrub.draft_xyz[secondary] = secondary_v;
                } else {
                    scrub.draft_xyz[secondary] = scrub.base_xyz[secondary];
                }
                // Third axis stays at base for Commit; Curr overlay happens below.
                let third = 3 - primary - secondary;
                scrub.dirty[third] = false;
                scrub.draft_xyz[third] = scrub.base_xyz[third];
                (scrub.entity_id, scrub.row, scrub.draft_xyz, scrub.dirty)
            };
            let (entity_id, row, draft_xyz, dirty) = preview;
            // Non-finite / missing Curr → drop scrub (no stale Commit on release).
            let Some(curr) = world_pos_xyz(&shared.epoch, row) else {
                self.state.scrub = None;
                shared.pending_local.clear(entity_id);
                return;
            };
            // Preview: Curr for clean axes, draft for dirty (f32 PendingPose; Commit f64).
            let mut pose = PendingPose::xyz(curr[0] as f32, curr[1] as f32, curr[2] as f32);
            if dirty[0] {
                pose.x = draft_xyz[0] as f32;
            }
            if dirty[1] {
                pose.y = draft_xyz[1] as f32;
            }
            if dirty[2] {
                pose.z = draft_xyz[2] as f32;
            }
            shared.pending_local.push_pose(entity_id, pose);

            // x012a: net volatile scrub (other peers via host Frame overlay). Grab hold
            // on this entity skips put (Grab SSoT). Throttle ≤ Intent Hz.
            let grab_blocks = active_grab_entity == Some(entity_id);
            let due = self
                .last_scrub_put
                .is_none_or(|t| t.elapsed() >= SCRUB_PUT_MIN);
            if dirty.iter().any(|&d| d) && !grab_blocks && due {
                let preview_xyz = [
                    if dirty[0] { draft_xyz[0] } else { curr[0] },
                    if dirty[1] { draft_xyz[1] } else { curr[1] },
                    if dirty[2] { draft_xyz[2] } else { curr[2] },
                ];
                if let Some(ref scrub) = self.state.scrub {
                    self.last_scrub_put = Some(Instant::now());
                    commands.push(SpatialLensCommand::VolatilePosScrub {
                        scrub: scrub.clone(),
                        preview_xyz,
                    });
                }
            }
            return;
        }

        // Release: keep press-time `expected_hash` (computed from authoritative `base_xyz`
        // before volatile `ScrubOverlay` modified incoming Frame poses · x012a).
        // Refreshing from `shared.epoch` here would hash the overlaid preview pose instead
        // of host `world.curr`, causing `prepare_pos_queue` to reject every scrub as stale.
        let Some(scrub) = self.state.scrub.take() else {
            return;
        };
        self.last_scrub_put = None;
        shared.pending_local.clear(scrub.entity_id);
        if scrub.dirty.iter().any(|&d| d) {
            commands.push(SpatialLensCommand::CommitPosScrub(scrub));
        }
    }
}
