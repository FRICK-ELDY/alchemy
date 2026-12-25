//! Per-tick [`PhysicsWorld::step_dt`], Verlet frame-delta handoff, ground clamp, and non-finite sanitization.

use super::super::*;
use super::build::support_half_y;

impl PhysicsWorld {
    /// Advance one sim tick.
    ///
    /// Returns `Err` when the FrameBridge reparent barrier fail-closed (physics still stepped).
    ///
    /// Arena Work writers run in fixed order — see the module-level table (Carry-Over →
    /// direct XPBD/RigidSolver/ground/sanitize/Inspector/hierarchy writes → SimPatch →
    /// TELEPORT re-assert → publish/rotate → wire dirty absorb).
    pub fn step_dt(&mut self, dt: f32) -> Result<(), &'static str> {
        let dt = if dt.is_finite() && dt > 0.0 {
            f64::from(dt)
        } else {
            DEFAULT_DT
        };

        let barrier = self.apply_frame_bridge_barrier();

        self.world.hot_grows.begin_tick();
        if self.arena.slot_count() < self.world.curr.len() {
            self.arena.resize(self.world.curr.len());
        }
        self.wire_dirty.ensure_slot_capacity(self.world.curr.len());
        // Step 0: Carry-Over previous Published dirty window into Work before direct writes.
        self.arena.carry_over();
        // Flush any pre-step row mutations (Intent, spawn, release_slot, grab rot, barrier)
        // directly onto Arena Work without calling the retired Sheet->Arena bridge.
        self.flush_dirty_rows_to_arena_work();

        self.collect_grab_targets_into();
        xpbd::sync_prev_capacity(&mut self.world);
        // x0106: reuse tick-start scratch instead of full `curr.clone()`.
        {
            let grows = &mut self.world.hot_grows;
            self.tick_start_scratch
                .clone_columns_from(&self.world.curr, grows);
        }
        // s-790: temporarily mask DYNAMIC and inv_mass on non-grabbed RigidBody rows so
        // XPBD skips double-integration and spurious dirty bits.
        self.paused_rigid_scratch.clear();
        for &row in &self.rigid_body_rows {
            let idx = row as usize;
            if idx < self.world.curr.readiness.len() && idx < self.world.curr.world_transforms.len()
            {
                let m = self.world.curr.readiness[idx];
                if m.contains(ReadinessMask::DYNAMIC) && !m.contains(ReadinessMask::GRABBED) {
                    let saved_inv_mass = self.world.curr.world_transforms[idx].inv_mass;
                    self.world.curr.readiness[idx] = m.without_bits(ReadinessMask::DYNAMIC);
                    self.world.curr.world_transforms[idx].inv_mass = 0.0;
                    self.paused_rigid_scratch.push((row, saved_inv_mass));
                }
            }
        }
        // Host barrier: restore Verlet prev from frame_delta.
        self.apply_frame_delta_to_prev();
        // x00ad: body-body LBVH contacts on (bounds: Some).
        xpbd::step(
            &mut self.world,
            &mut self.topo,
            &[],
            &self.grab_targets_scratch,
            Some(self.scene_bounds),
            dt,
        );
        // Write XPBD-moved rows directly onto Arena Work.
        self.write_changed_rows_from_tick_start_to_arena_work();

        for &(row, saved_inv_mass) in &self.paused_rigid_scratch {
            let idx = row as usize;
            if idx < self.world.curr.readiness.len() && idx < self.world.curr.world_transforms.len()
            {
                self.world.curr.readiness[idx] =
                    self.world.curr.readiness[idx].with_bits(ReadinessMask::DYNAMIC);
                self.world.curr.world_transforms[idx].inv_mass = saved_inv_mass;
            }
        }
        // s-790 Phase B: Ring 2 Step 2 rigid-body solver (AVBD by default; optional `rapier` feature).
        let g = self.world.gravity;
        self.rigid_solver
            .set_gravity([g[0] as f32, g[1] as f32, g[2] as f32]);
        self.rigid_solver.sync_from_sheet(
            &self.tick_start_scratch,
            &self.world.curr,
            &self.rigid_body_rows,
            dt,
        );
        alchemy_shared_sim::rigid_solver::step2_rigid(&mut self.rigid_solver, dt);
        self.rigid_solver.write_back_to_sheet(&mut self.world.curr);
        self.active_row_scratch.clear();
        self.active_row_scratch
            .extend(self.rigid_body_rows.iter().copied());
        for i in 0..self.active_row_scratch.len() {
            let row = self.active_row_scratch[i];
            if self.world.curr.is_row_dirty(row) {
                self.write_row_to_arena_work(row);
            }
        }

        self.resolve_ground_plane();
        self.sanitize_non_finite_dynamics();
        // Re-run sleep against tick-start pose (step's update_sleeping saw Verlet prev).
        self.copy_positions_into_prev_from_tick_start();
        xpbd::update_sleeping(&mut self.world);
        self.rigid_solver
            .sync_sleeping_to_sheet(&mut self.world.curr);
        // x00f2: Inspector POS Commit after XPBD so the scrub value is not gravity-eaten.
        self.apply_pending_inspector_pos();
        // x00ef Step 3: depth-ordered ancestor finalize + dirty invert + compose.
        // frame_delta is written **after** so airborne parent-follow is included;
        // grounded rows still get full delta = 0 (#404 resting contact).
        self.step3_hierarchy_resolve();
        self.write_frame_deltas_from_tick_start();
        // x00f0 Step 1: enabled 0→1 (after delta write so zero sticks; TELEPORT after Carry-Over).
        self.enabled_rising_scratch.clear();
        self.arena
            .take_enabled_rising_edges_into(&mut self.enabled_rising_scratch);
        for &slot in &self.enabled_rising_scratch {
            let i = slot as usize;
            if i < self.world.curr.world_transforms.len() {
                self.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
                if i < self.world.prev.world_transforms.len() {
                    self.world.prev.world_transforms[i].position =
                        self.world.curr.world_transforms[i].position;
                }
                self.world.curr.mark_dirty(slot);
            }
        }
        let enabled_rising_nonempty = !self.enabled_rising_scratch.is_empty();
        // Include `publish_dirty`: Intent/kinematic edits happen before `step_dt`, so
        // start==curr would otherwise skip and leave snapshot consumers on a stale face.
        let moved = self.publish_dirty
            || self.poses_differ_from_tick_start()
            || !self.ground_scratch.is_empty()
            || !self.sanitize_scratch.is_empty()
            || self.has_active_grab()
            || enabled_rising_nonempty;
        if moved || !self.pending_sim_patches.is_empty() {
            // S26 / s-1122: apply remapped Ring 1 -> Ring 2 SimPatches after Carry-Over
            // and direct Work writes so fresh SimPatch writes always win on overlap.
            let sim_patches = std::mem::take(&mut self.pending_sim_patches);
            if !sim_patches.is_empty() {
                self.arena.apply_patches(&sim_patches);
            }
            // After Carry-Over cleared Work TELEPORT: re-assert snap for queued reparents
            // and enabled rising edges (x00eb / x00f0).
            for row in std::mem::take(&mut self.pending_teleport_rows) {
                if (row as usize) < self.arena.slot_count() {
                    self.arena.write_teleport(row, true);
                } else {
                    log::warn!(
                        "pending_teleport_rows row {row} oob after resize (arena={}); drop",
                        self.arena.slot_count()
                    );
                }
            }
            for &slot in &self.enabled_rising_scratch {
                if (slot as usize) < self.arena.slot_count() {
                    self.arena.write_teleport(slot, true);
                }
            }
            // s-1122: publish immutable Arena Prev/Published faces (Arc-recycled) before rotate.
            {
                let grows = &mut self.world.hot_grows;
                self.arena_publish_prev_scratch
                    .clone_columns_from(self.arena.published(), grows);
                self.arena_publish_curr_scratch
                    .clone_columns_from(self.arena.work(), grows);
            }
            let arena_prev_pub = std::mem::take(&mut self.arena_publish_prev_scratch);
            let arena_curr_pub = std::mem::take(&mut self.arena_publish_curr_scratch);
            let arena_misses = self.arena_snapshots.publish_recycling(
                arena_prev_pub,
                arena_curr_pub,
                self.arena.work_epoch(),
                0,
                &mut self.arena_publish_prev_scratch,
                &mut self.arena_publish_curr_scratch,
            );
            // x0106: fill Epoch publish scratches (capacity reuse) then Arc-recycle + single rotate.
            {
                let grows = &mut self.world.hot_grows;
                self.publish_prev_scratch
                    .clone_columns_from(&self.tick_start_scratch, grows);
                self.publish_curr_scratch
                    .clone_columns_from(&self.world.curr, grows);
            }
            stamp_teleport_flags_from_arena_work(&mut self.publish_curr_scratch, &self.arena);
            let prev_pub = std::mem::take(&mut self.publish_prev_scratch);
            let curr_pub = std::mem::take(&mut self.publish_curr_scratch);
            let misses = publish_arena_then_rotate_recycle(
                &mut self.arena,
                &self.snapshots,
                prev_pub,
                curr_pub,
                &mut self.publish_prev_scratch,
                &mut self.publish_curr_scratch,
            );
            self.publish_recycle_misses = self
                .publish_recycle_misses
                .saturating_add(u64::from(misses.saturating_add(arena_misses)));
            // Feed 30Hz wire dirty accumulator from the just-rotated Published dirty window.
            self.wire_dirty.absorb_slots(self.arena.prev_dirty_slots());
            self.publishes = self.publishes.wrapping_add(1);
            self.publish_dirty = false;
        } else {
            // Idle tick: do not rotate Arena faces so Published TELEPORT lifetime is preserved.
            self.arena.clear_this_tick_dirty();
        }
        self.world.curr.clear_dirty();
        self.world.commit_prev_from_curr();
        self.barrier_ticks = self.barrier_ticks.wrapping_add(1);
        barrier
    }

    /// Write one row's current world pose (`f64` -> cell-relative `f32`), rot, and scale
    /// directly onto `SimArena` Work (s-1122).
    pub(in crate::sim) fn write_row_to_arena_work(&mut self, row: u32) {
        let idx = row as usize;
        if idx >= self.world.curr.world_transforms.len() {
            return;
        }
        if idx >= self.arena.slot_count() {
            self.arena.resize(idx + 1);
        }
        let xf = &self.world.curr.world_transforms[idx];
        self.arena.write_world_pos_f64(row, xf.position);
        self.arena.write_rot(
            row,
            xf.rotation[0],
            xf.rotation[1],
            xf.rotation[2],
            xf.rotation[3],
        );
        self.arena
            .write_scale(row, xf.scale[0], xf.scale[1], xf.scale[2]);
    }

    fn flush_dirty_rows_to_arena_work(&mut self) {
        self.dirty_rows_scratch.clear();
        self.dirty_rows_scratch
            .extend(self.world.curr.iter_dirty_rows());
        for i in 0..self.dirty_rows_scratch.len() {
            let row = self.dirty_rows_scratch[i];
            self.write_row_to_arena_work(row);
        }
    }

    fn write_changed_rows_from_tick_start_to_arena_work(&mut self) {
        let n = self.world.curr.len().min(self.tick_start_scratch.len());
        for i in 0..n {
            let a = &self.tick_start_scratch.world_transforms[i];
            let b = &self.world.curr.world_transforms[i];
            if a.position != b.position || a.rotation != b.rotation || a.scale != b.scale {
                self.write_row_to_arena_work(i as u32);
            }
        }
    }

    /// Restore Verlet `prev` from last tick's **frame** displacement.
    ///
    /// `xpbd::step` runs `substeps` Verlet iterations; each uses `(curr - sub_prev)` as the
    /// *substep* step. `frame_delta_xyz` is the full-frame displacement (`end - start`), so we
    /// seed `prev = curr - delta / substeps`. Seeding `curr - delta` makes every substep re-add
    /// the full frame step → exact `× substeps` velocity blow-up per tick (coin → Inf, Frames
    /// dropped, loco appears frozen).
    pub(in crate::sim) fn apply_frame_delta_to_prev(&mut self) {
        let n = self.world.curr.len().min(self.world.prev.len());
        let sub = self.world.substeps.max(1) as f32;
        let inv_sub = 1.0 / sub;
        for i in 0..n {
            let d = self.world.curr.world_transforms[i].frame_delta_xyz;
            let c = self.world.curr.world_transforms[i].position;
            self.world.prev.world_transforms[i].position = [
                c[0] - (d[0] * inv_sub) as f64,
                c[1] - (d[1] * inv_sub) as f64,
                c[2] - (d[2] * inv_sub) as f64,
            ];
        }
    }

    pub(in crate::sim) fn copy_positions_into_prev_from_tick_start(&mut self) {
        let n = self.world.prev.len().min(self.tick_start_scratch.len());
        for i in 0..n {
            self.world.prev.world_transforms[i].position =
                self.tick_start_scratch.world_transforms[i].position;
        }
    }

    pub(in crate::sim) fn poses_differ_from_tick_start(&self) -> bool {
        let n = self.world.curr.len().min(self.tick_start_scratch.len());
        for i in 0..n {
            let a = &self.tick_start_scratch.world_transforms[i].position;
            let b = &self.world.curr.world_transforms[i].position;
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            let dz = a[2] - b[2];
            if dx * dx + dy * dy + dz * dz > 1e-20 {
                return true;
            }
            if self.tick_start_scratch.world_transforms[i].rotation
                != self.world.curr.world_transforms[i].rotation
            {
                return true;
            }
        }
        false
    }

    /// Write Verlet handoff deltas. Grounded rows get **full delta = 0** (resting contact;
    /// floor has no friction, so leftover horizontal Verlet must not persist — #404).
    /// Sanitized rows get **full delta = 0** (must not use `end(origin) - start(pre-explode)`).
    pub(in crate::sim) fn write_frame_deltas_from_tick_start(&mut self) {
        let n = self.world.curr.len().min(self.tick_start_scratch.len());
        for i in 0..n {
            let mask = self.world.curr.readiness[i];
            if mask.contains(ReadinessMask::TOMBSTONE)
                || !mask.is_ready(ReadinessMask::DYNAMIC)
                || mask.contains(ReadinessMask::GRABBED)
                || self.world.curr.world_transforms[i].inv_mass == 0.0
                || self.sanitize_scratch.contains(&(i as u32))
                || self.ground_scratch.contains(&(i as u32))
            {
                self.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
                continue;
            }
            let s = self.tick_start_scratch.world_transforms[i].position;
            let e = self.world.curr.world_transforms[i].position;
            self.world.curr.world_transforms[i].frame_delta_xyz = [
                (e[0] - s[0]) as f32,
                (e[1] - s[1]) as f32,
                (e[2] - s[2]) as f32,
            ];
        }
    }

    /// Freeze non-finite DYNAMIC rows at ground support.
    ///
    /// Marks [`Self::sanitize_scratch`] so [`Self::write_frame_deltas_from_tick_start`] keeps delta at 0
    /// (otherwise `end(origin) - start(pre-explode)` re-fuels the next tick).
    pub(in crate::sim) fn sanitize_non_finite_dynamics(&mut self) {
        self.sanitize_scratch.clear();
        self.active_row_scratch.clear();
        self.active_row_scratch
            .extend(self.world.curr.iter_active_rows());
        for i in 0..self.active_row_scratch.len() {
            let row = self.active_row_scratch[i];
            let idx = row as usize;
            let mask = self.world.curr.readiness[idx];
            if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            let xf = &self.world.curr.world_transforms[idx];
            if xf.is_finite() {
                continue;
            }
            let entity_id = self.world.curr.owner_scope[idx];
            log::warn!(
                "sanitize non-finite DYNAMIC row={row} entity_id={entity_id} pos={:?} delta={:?}",
                xf.position,
                xf.frame_delta_xyz
            );
            let support = support_half_y(&self.world.curr.colliders[idx]);
            let mut fixed = *xf;
            fixed.position = [0.0, GROUND_Y + support, 0.0];
            fixed.frame_delta_xyz = [0.0, 0.0, 0.0];
            if !fixed.rotation.iter().all(|v| v.is_finite()) {
                fixed.rotation = [0.0, 0.0, 0.0, 1.0];
            }
            if !fixed.scale.iter().all(|v| v.is_finite()) || fixed.scale.contains(&0.0) {
                fixed.scale = [1.0, 1.0, 1.0];
            }
            let _ = self.world.curr.set_transform(row, fixed);
            self.write_row_to_arena_work(row);
            self.sanitize_scratch.insert(row);
            self.publish_dirty = true;
        }
    }

    /// Fills [`Self::ground_scratch`] with rows that contacted the ground this tick
    /// (full `frame_delta` → 0 in [`Self::write_frame_deltas_from_tick_start`]; #404).
    pub(in crate::sim) fn resolve_ground_plane(&mut self) {
        self.ground_scratch.clear();
        self.active_row_scratch.clear();
        self.active_row_scratch
            .extend(self.world.curr.iter_active_rows());
        for i in 0..self.active_row_scratch.len() {
            let row = self.active_row_scratch[i];
            // s-790: RigidBody rows use RigidSolver's static ground plane (rotation-aware OBB).
            if self.rigid_body_rows.contains(&row) {
                continue;
            }
            let idx = row as usize;
            let mask = self.world.curr.readiness[idx];
            if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            if self.world.curr.world_transforms[idx].inv_mass == 0.0 {
                continue;
            }
            let support = support_half_y(&self.world.curr.colliders[idx]);
            let min_y = GROUND_Y + support;
            let y = self.world.curr.world_transforms[idx].position[1];
            if y < min_y {
                self.world.curr.world_transforms[idx].position[1] = min_y;
                let pos = self.world.curr.world_transforms[idx].position;
                self.arena.write_world_pos_f64(row, pos);
                self.ground_scratch.insert(row);
                self.world.curr.mark_dirty(row);
            }
        }
    }
}
