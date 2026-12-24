//! `mvcc_xpbd` page bridge: sheet<->page sync, wire dirty accumulation / extract.

use super::*;

pub(super) fn pose_from_delta_record(
    world: &PhysicsWorld,
    page: &HotPhysicsPage,
    rec: &EntityDeltaRecord,
) -> Pose {
    let (qx, qy, qz, qw) = unpack_quaternion_smallest_three(rec.packed_quat);
    let scale = world.scale_for(rec.entity_id);
    let (r, g, b, a) = world.color_for(rec.entity_id);
    let local = rec.local_hint as usize;
    let holder = if local < ENTITIES_PER_PAGE {
        let slot = page.holder_at(local);
        if slot == NO_HOLDER {
            ENTITY_HOLDER_NONE
        } else {
            entity_holder_from_slot(slot)
        }
    } else {
        ENTITY_HOLDER_NONE
    };
    Pose {
        x: f64::from(rec.pos_xyz[0]),
        y: f64::from(rec.pos_xyz[1]),
        z: f64::from(rec.pos_xyz[2]),
        qx: f64::from(qx),
        qy: f64::from(qy),
        qz: f64::from(qz),
        qw: f64::from(qw),
        sx: f64::from(scale[0]),
        sy: f64::from(scale[1]),
        sz: f64::from(scale[2]),
        r,
        g,
        b,
        a,
        holder,
    }
}

/// Copy live Epoch rows into a HotPhysicsPage for [`PageXpbdAdapter`].
///
/// `delta_scale` is typically `1 / substeps` so page Prev rebuild matches the
/// epoch handoff (`curr - delta/substeps`) and avoids ×substeps velocity blow-up.
///
/// `holder_by_row[local]` is the Grab owner slot (`NO_HOLDER` if free) — must match
/// host `grabs[]` (not hard-coded 0) so later `Entity.holder` wire stays honest.
///
/// **Near-origin only (x00ad):** `cell_origin` is forced to 0; world f64 is cast to
/// local f32. Far-from-origin scenes need Directory cell origins (post–dirty).
pub(super) fn sync_sheet_to_page(
    sheet: &EpochSheet,
    page: &mut HotPhysicsPage,
    adapter: &mut PageXpbdAdapter,
    delta_scale: f32,
    holder_by_row: &[u8; ENTITIES_PER_PAGE],
) {
    page.cell_origin_x = 0.0;
    page.cell_origin_y = 0.0;
    page.cell_origin_z = 0.0;
    let n = sheet.len().min(ENTITIES_PER_PAGE);
    for (idx, &holder) in holder_by_row.iter().enumerate() {
        if idx >= n {
            page.set_active(idx, false);
            page.clear_holder(idx);
            continue;
        }
        let mask = sheet.readiness[idx];
        if mask.contains(ReadinessMask::TOMBSTONE) || !mask.contains(ReadinessMask::ALLOCATED) {
            page.set_active(idx, false);
            page.clear_holder(idx);
            continue;
        }
        let xf = &sheet.world_transforms[idx];
        if !xf.is_finite() {
            page.quarantine_slot(idx);
            continue;
        }
        let lx = xf.position[0] as f32;
        let ly = xf.position[1] as f32;
        let lz = xf.position[2] as f32;
        let dx = xf.frame_delta_xyz[0] * delta_scale;
        let dy = xf.frame_delta_xyz[1] * delta_scale;
        let dz = xf.frame_delta_xyz[2] * delta_scale;
        let gs = sheet
            .gravity_scale
            .get(idx)
            .copied()
            .unwrap_or(alchemy_shared_sim::RIGID_BODY_DEFAULT_GRAVITY_SCALE);
        let ld = sheet
            .linear_damping
            .get(idx)
            .copied()
            .unwrap_or(alchemy_shared_sim::RIGID_BODY_DEFAULT_LINEAR_DAMPING);
        if !(lx.is_finite()
            && ly.is_finite()
            && lz.is_finite()
            && dx.is_finite()
            && dy.is_finite()
            && dz.is_finite()
            && gs.is_finite()
            && (alchemy_shared_sim::RIGID_BODY_GRAVITY_SCALE_MIN
                ..=alchemy_shared_sim::RIGID_BODY_GRAVITY_SCALE_MAX)
                .contains(&gs)
            && ld.is_finite()
            && (alchemy_shared_sim::RIGID_BODY_LINEAR_DAMPING_MIN
                ..=alchemy_shared_sim::RIGID_BODY_LINEAR_DAMPING_MAX)
                .contains(&ld))
        {
            page.quarantine_slot(idx);
            continue;
        }
        page.set_active(idx, true);
        page.soa.pos_x[idx] = lx;
        page.soa.pos_y[idx] = ly;
        page.soa.pos_z[idx] = lz;
        page.soa.delta_x[idx] = dx;
        page.soa.delta_y[idx] = dy;
        page.soa.delta_z[idx] = dz;
        page.soa.inv_mass[idx] = xf.inv_mass as f32;
        page.soa.damping[idx] = ld;
        page.gravity_scale[idx] = gs;
        page.soa.rot_x[idx] = xf.rotation[0];
        page.soa.rot_y[idx] = xf.rotation[1];
        page.soa.rot_z[idx] = xf.rotation[2];
        page.soa.rot_w[idx] = xf.rotation[3];
        page.set_sleeping(idx, mask.contains(ReadinessMask::SLEEPING));
        if holder != NO_HOLDER {
            let _ = page.set_holder(idx, holder, 0);
        } else {
            page.clear_holder(idx);
        }
        adapter.colliders.set(idx, sheet.colliders[idx]);
    }
}

/// Write page local poses back into Epoch Curr (f64 = cell_origin + local).
///
/// Marks sheet dirty when pose/rot actually change so Arena Carry-Over sync
/// (`sync_dirty_sheet_to_arena_work`) and sheet→wire absorb see mvcc motion.
/// Wire OR still primarily uses page dirty; sheet dirty is additive.
///
/// **Cost:** moving entities stay in the Arena dirty window every publish while
/// they keep changing — intentional for Carry-Over correctness (dense `write_*`
/// on movers; stationary rows stay out of the window once motion stops).
pub(super) fn sync_page_poses_to_sheet(page: &HotPhysicsPage, sheet: &mut EpochSheet) {
    let ox = page.cell_origin_x;
    let oy = page.cell_origin_y;
    let oz = page.cell_origin_z;
    let n = sheet.len().min(ENTITIES_PER_PAGE);
    for idx in 0..n {
        if !page.is_active(idx) {
            continue;
        }
        let lx = page.soa.pos_x[idx];
        let ly = page.soa.pos_y[idx];
        let lz = page.soa.pos_z[idx];
        if !(lx.is_finite() && ly.is_finite() && lz.is_finite()) {
            continue;
        }
        let new_pos = [ox + f64::from(lx), oy + f64::from(ly), oz + f64::from(lz)];
        let new_rot = [
            page.soa.rot_x[idx],
            page.soa.rot_y[idx],
            page.soa.rot_z[idx],
            page.soa.rot_w[idx],
        ];
        let xf = &mut sheet.world_transforms[idx];
        let pose_changed = xf.position != new_pos || xf.rotation != new_rot;
        xf.position = new_pos;
        xf.rotation = new_rot;
        // Poses only for all rows. SLEEPING write-back is DYNAMIC-only — kinematic
        // user_roots must never pick up SLEEPING from the page adapter face.
        let mut mask = sheet.readiness[idx];
        if mask.is_ready(ReadinessMask::DYNAMIC) {
            if page.is_sleeping(idx) {
                mask = mask.with_bits(ReadinessMask::SLEEPING);
            } else {
                mask = mask.without_bits(ReadinessMask::SLEEPING);
            }
            sheet.readiness[idx] = mask;
        }
        if pose_changed {
            sheet.mark_dirty(idx as u32);
        }
    }
}

impl PhysicsWorld {
    /// Sync Epoch → page, XPBD+contacts+grabs on page, copy poses back (x00ad bridge).
    pub(super) fn step_mvcc_page(&mut self, grab_targets: &[(u32, [f64; 3])], dt: f64) {
        let sub = self.world.substeps.max(1) as f32;
        let inv_sub = 1.0 / sub;
        // `grabs[]` is SSoT for page holder (not sheet GRABBED bit alone).
        let mut holders = [NO_HOLDER; ENTITIES_PER_PAGE];
        for slot in 0..self.slot_count {
            let Some(g) = self.grabs[slot] else {
                continue;
            };
            let held_id = self.boxes.entity_ids[g.index];
            let Some(handle) = self.entity_rows.get(&held_id) else {
                continue;
            };
            let row = handle.row_id as usize;
            if row < ENTITIES_PER_PAGE {
                holders[row] = slot as u8;
            }
        }
        let mvcc = self
            .mvcc
            .as_mut()
            .expect("mvcc_xpbd requires HostMvccState (constructed in from_entries_with_backend)");
        mvcc.adapter.bounds = self.scene_bounds;
        mvcc.adapter.set_gravity(self.world.gravity);
        mvcc.adapter.set_substeps(self.world.substeps);
        sync_sheet_to_page(
            &self.world.curr,
            &mut mvcc.page,
            &mut mvcc.adapter,
            inv_sub,
            &holders,
        );
        mvcc.adapter
            .step_page_with_grabs(&mut mvcc.page, grab_targets, dt);
        sync_page_poses_to_sheet(&mvcc.page, &mut self.world.curr);
        // push_page left dirty bits for this phys tick — OR into wire acc before sheet clear.
        mvcc.wire_dirty
            .absorb(WIRE_DIRTY_PAGE_SLOT, &mvcc.page)
            .expect("x00b1: wire dirty slot 0 in range for capacity-1 accumulator");
    }

    /// Mirror Step 2/3 dirty sheet poses (`RigidBody`, hierarchy children, Inspector edits)
    /// onto the MVCC page so 30Hz wire dirty poses emit the latest position and rotation (s-790).
    pub(super) fn sync_rigid_body_rows_to_mvcc_page(&mut self) {
        let Some(mvcc) = self.mvcc.as_mut() else {
            return;
        };
        let ox = mvcc.page.cell_origin_x;
        let oy = mvcc.page.cell_origin_y;
        let oz = mvcc.page.cell_origin_z;
        for row in self.world.curr.iter_dirty_rows() {
            let idx = row as usize;
            if idx >= ENTITIES_PER_PAGE
                || idx >= self.world.curr.world_transforms.len()
                || idx >= self.world.curr.readiness.len()
            {
                continue;
            }
            let mask = self.world.curr.readiness[idx];
            if !mvcc.page.is_active(idx)
                || !mask.is_ready(ReadinessMask::ALLOCATED)
                || mask.contains(ReadinessMask::GRABBED)
            {
                continue;
            }
            let xf = &self.world.curr.world_transforms[idx];
            let lx = (xf.position[0] - ox) as f32;
            let ly = (xf.position[1] - oy) as f32;
            let lz = (xf.position[2] - oz) as f32;
            if !(lx.is_finite()
                && ly.is_finite()
                && lz.is_finite()
                && xf.rotation.iter().all(|v| v.is_finite()))
            {
                continue;
            }
            mvcc.page.soa.pos_x[idx] = lx;
            mvcc.page.soa.pos_y[idx] = ly;
            mvcc.page.soa.pos_z[idx] = lz;
            mvcc.page.soa.rot_x[idx] = xf.rotation[0];
            mvcc.page.soa.rot_y[idx] = xf.rotation[1];
            mvcc.page.soa.rot_z[idx] = xf.rotation[2];
            mvcc.page.soa.rot_w[idx] = xf.rotation[3];
            mvcc.page.mark_dirty(idx);
        }
    }

    /// OR host-sheet dirty rows (Intent / ground / sanitize) onto the page, then absorb (x00b1).
    pub(super) fn absorb_sheet_dirty_into_wire(&mut self) {
        let Some(mvcc) = self.mvcc.as_mut() else {
            return;
        };
        for row in self.world.curr.iter_dirty_rows() {
            let idx = row as usize;
            if idx < ENTITIES_PER_PAGE {
                mvcc.page.mark_dirty(idx);
            }
        }
        mvcc.wire_dirty
            .absorb(WIRE_DIRTY_PAGE_SLOT, &mvcc.page)
            .expect("x00b1: wire dirty slot 0 in range for capacity-1 accumulator");
    }

    /// Populate `mvcc.entity_of[local]` via `self.wire_to_local` reverse lookup (O(1) per row,
    /// zero allocations; fail-closed on unmapped/reserved/inconsistent slots · s-1123).
    pub(super) fn sync_wire_entity_of(&mut self) {
        let Some(mvcc) = self.mvcc.as_mut() else {
            return;
        };
        mvcc.entity_of.fill(0);
        let n = self.world.curr.len().min(ENTITIES_PER_PAGE);
        for local in 0..n {
            let local_id = local as alchemy_shared_sim::LocalSlotId;
            let Some(wire) = self.wire_to_local.wire_of(local_id) else {
                continue;
            };
            if self.wire_to_local.wire_to_local(wire) != Some(local_id) {
                continue;
            }
            if let Some(entity_id) = alchemy_shared_sim::entity_id_from_wire(wire) {
                mvcc.entity_of[local] = entity_id;
            }
        }
    }

    /// Fill `out` with dirty poses and **detach** only the emitted bits (x00b1 in-flight).
    ///
    /// Returns the detached mask (restore on empty/fail publish; discard on success).
    /// `occupied` filters user_root IDs to Presence-occupied slots (match full-scan wire set).
    pub fn fill_wire_dirty_poses(
        &mut self,
        occupied: &[Option<String>],
        slot_count: usize,
        out: &mut Vec<(u32, Pose)>,
    ) -> Option<[u64; alchemy_shared_sim::sim_pages::BITMASK_WORDS]> {
        out.clear();
        self.mvcc.as_ref()?;
        self.sync_wire_entity_of();
        let records = {
            let mvcc = self.mvcc.as_mut().expect("mvcc");
            let acc_mask = *mvcc.wire_dirty.slot_mask(WIRE_DIRTY_PAGE_SLOT)?;
            extract_dirty_records_into(
                &mvcc.page,
                &mvcc.entity_of,
                &acc_mask,
                &mut mvcc.delta_scratch,
            );
            std::mem::take(&mut mvcc.delta_scratch)
        };

        let mut sent = [0u64; alchemy_shared_sim::sim_pages::BITMASK_WORDS];
        for rec in &records {
            if rec.entity_id == 0 {
                continue;
            }
            if let Some(slot) = user_root_slot_of(rec.entity_id) {
                let occupied_here =
                    slot < slot_count && occupied.get(slot).and_then(|s| s.as_ref()).is_some();
                if !occupied_here {
                    // Bit stays in acc (not detached). Sticky until occupied again or a
                    // future mowing path (reclaim / catchup); not cleared here.
                    continue;
                }
            }
            let local = rec.local_hint as usize;
            if local < ENTITIES_PER_PAGE {
                sent[local / 64] |= 1u64 << (local % 64);
            }
            let page = &self.mvcc.as_ref().expect("mvcc").page;
            out.push((rec.entity_id, pose_from_delta_record(self, page, rec)));
        }

        let mvcc = self.mvcc.as_mut().expect("mvcc");
        mvcc.delta_scratch = records;
        if sent.iter().any(|w| *w != 0) {
            mvcc.wire_dirty
                .detach_bits(WIRE_DIRTY_PAGE_SLOT, &sent)
                .expect("x00b1: wire dirty slot 0 in range for capacity-1 accumulator");
            Some(sent)
        } else {
            None
        }
    }

    /// OR in-flight masks back after empty / failed publish (x00b1).
    pub fn restore_wire_dirty_inflight_bits(
        &mut self,
        masks: impl IntoIterator<Item = [u64; alchemy_shared_sim::sim_pages::BITMASK_WORDS]>,
    ) {
        let Some(mvcc) = self.mvcc.as_mut() else {
            return;
        };
        for mask in masks {
            mvcc.wire_dirty
                .restore_bits(WIRE_DIRTY_PAGE_SLOT, &mask)
                .expect("x00b1: wire dirty slot 0 in range for capacity-1 accumulator");
        }
    }

    /// Whether this world uses the dirty wire path (`mvcc_xpbd`).
    pub fn uses_wire_dirty(&self) -> bool {
        self.mvcc.is_some()
    }

    #[cfg(test)]
    pub fn wire_dirty_active_count_for_test(&self) -> u32 {
        let Some(mvcc) = self.mvcc.as_ref() else {
            return 0;
        };
        let Some(mask) = mvcc.wire_dirty.slot_mask(WIRE_DIRTY_PAGE_SLOT) else {
            return 0;
        };
        mask.iter().map(|w| w.count_ones()).sum()
    }

    #[cfg(test)]
    pub fn clear_all_wire_dirty_for_test(&mut self) {
        if let Some(mvcc) = self.mvcc.as_mut() {
            mvcc.wire_dirty.clear_after_publish();
        }
    }

    #[cfg(test)]
    pub fn wire_dirty_mask_for_test(
        &self,
    ) -> Option<[u64; alchemy_shared_sim::sim_pages::BITMASK_WORDS]> {
        self.mvcc
            .as_ref()?
            .wire_dirty
            .slot_mask(WIRE_DIRTY_PAGE_SLOT)
            .copied()
    }

    /// Test-only: quarantine check on the MVCC page face.
    ///
    /// **Not** production Ingress — the next [`Self::step_dt`] re-syncs from Epoch and
    /// overwrites page writes. Page-first Intent lands with dirty / `sim_state` work.
    #[cfg(test)]
    pub fn try_ingest_mvcc_kinematic_for_test(
        &mut self,
        local_idx: usize,
        pose: KinematicPoseF32,
    ) -> bool {
        let Some(mvcc) = self.mvcc.as_mut() else {
            return false;
        };
        mvcc.page.try_set_kinematic_pose(local_idx, pose)
    }

    #[cfg(test)]
    pub fn mvcc_page(&self) -> Option<&HotPhysicsPage> {
        self.mvcc.as_ref().map(|m| m.page.as_ref())
    }
}
