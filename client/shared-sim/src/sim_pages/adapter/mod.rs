//! HotPhysicsPage ↔ Epoch/XPBD adapter (Phase 1 DoD; host `mvcc_xpbd` 配線は x00ad).
//!
//! Guarantees: page-path body-body contacts via existing [`crate::xpbd::step`] + LBVH;
//! prev reconstructed from `frame_delta` (`pos - delta`); cell_origin f64 + local f32;
//! **page-face `DYNAMIC` ≡ `inv_mass > 0`** on pull (x00ad).
//! Non-guarantees: zero heap inside XPBD scratch; history is fixed [`crate::sim_pages::SnapshotSlot`]
//! (not a per-commit page `Vec` growth); SIMD/`wide` on this path; preserving a sheet
//! `DYNAMIC` bit when `inv_mass == 0` (needs an explicit page mask later);
//! app 描画本線の page SoA 置換（Epoch 経路並存）; dirty コーデック直結.
//! Scratch [`XpbdWorld`] is fixed-index only (`local_idx == row_id`);
//! do not call [`EpochSheet::alloc_row`] on it.

#![forbid(unsafe_code)]

use crate::spatial::SceneBounds;
use crate::tape::{ColliderShape, EpochSheet, ReadinessMask, WorldTransformf64};
use crate::topology::FlatTopology;
use crate::xpbd::{self, XpbdWorld};

use super::page::{HotPhysicsPage, ENTITIES_PER_PAGE};

/// Side table for colliders (not part of GPU SoA page).
#[derive(Clone, Debug)]
pub struct PageColliderTable {
    shapes: Box<[ColliderShape]>,
}

impl PageColliderTable {
    pub fn new() -> Self {
        Self {
            shapes: vec![ColliderShape::default(); ENTITIES_PER_PAGE].into_boxed_slice(),
        }
    }

    pub fn set(&mut self, local_idx: usize, shape: ColliderShape) {
        if local_idx < ENTITIES_PER_PAGE {
            self.shapes[local_idx] = shape;
        }
    }

    pub fn get(&self, local_idx: usize) -> ColliderShape {
        if local_idx < ENTITIES_PER_PAGE {
            self.shapes[local_idx]
        } else {
            ColliderShape::default()
        }
    }
}

impl Default for PageColliderTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Drives XPBD on a [`HotPhysicsPage`] through a reusable Epoch scratch world.
pub struct PageXpbdAdapter {
    world: XpbdWorld,
    topo: FlatTopology,
    pub colliders: PageColliderTable,
    pub bounds: SceneBounds,
}

impl PageXpbdAdapter {
    pub fn new(bounds: SceneBounds) -> Self {
        Self {
            world: XpbdWorld::new(ENTITIES_PER_PAGE),
            topo: FlatTopology::default(),
            colliders: PageColliderTable::new(),
            bounds,
        }
    }

    /// Match host Epoch gravity (x00ad `mvcc_xpbd` sync).
    pub fn set_gravity(&mut self, gravity: [f64; 3]) {
        self.world.gravity = gravity;
    }

    /// Match host Epoch substep count (x00ad `mvcc_xpbd` sync).
    pub fn set_substeps(&mut self, substeps: u32) {
        self.world.substeps = substeps;
    }

    /// Spawn / refresh a dynamic (or kinematic) entity into the page + collider table.
    pub fn seed_entity(
        &mut self,
        page: &mut HotPhysicsPage,
        local_idx: usize,
        local_pos: [f32; 3],
        inv_mass: f32,
        shape: ColliderShape,
        frame_delta: [f32; 3],
    ) {
        if local_idx >= ENTITIES_PER_PAGE {
            return;
        }
        if !local_pos
            .iter()
            .chain(frame_delta.iter())
            .all(|v| v.is_finite())
            || !inv_mass.is_finite()
        {
            return;
        }
        page.set_active(local_idx, true);
        page.soa.pos_x[local_idx] = local_pos[0];
        page.soa.pos_y[local_idx] = local_pos[1];
        page.soa.pos_z[local_idx] = local_pos[2];
        page.soa.delta_x[local_idx] = frame_delta[0];
        page.soa.delta_y[local_idx] = frame_delta[1];
        page.soa.delta_z[local_idx] = frame_delta[2];
        page.soa.inv_mass[local_idx] = inv_mass;
        page.soa.rot_x[local_idx] = 0.0;
        page.soa.rot_y[local_idx] = 0.0;
        page.soa.rot_z[local_idx] = 0.0;
        page.soa.rot_w[local_idx] = 1.0;
        page.soa.drot_x[local_idx] = 0.0;
        page.soa.drot_y[local_idx] = 0.0;
        page.soa.drot_z[local_idx] = 0.0;
        page.soa.inv_inertia_x[local_idx] = 0.0;
        page.soa.inv_inertia_y[local_idx] = 0.0;
        page.soa.inv_inertia_z[local_idx] = 0.0;
        page.soa.damping[local_idx] = crate::scene_store::RIGID_BODY_DEFAULT_LINEAR_DAMPING;
        page.gravity_scale[local_idx] = crate::scene_store::RIGID_BODY_DEFAULT_GRAVITY_SCALE;
        page.clear_holder(local_idx);
        page.clear_sleeping(local_idx);
        page.mark_dirty(local_idx);
        self.colliders.set(local_idx, shape);
    }

    /// Pull page → Epoch sheets (Curr from pos, Prev from `pos - frame_delta`),
    /// step with contacts, push back.
    ///
    /// Handover / guest restore is the same path: publish `pos` + `delta`, then
    /// `step_page` on a fresh (or any) adapter — `pull_page` rebuilds Prev.
    pub fn step_page(&mut self, page: &mut HotPhysicsPage, dt: f64) {
        self.step_page_with_grabs(page, &[], dt);
    }

    /// Like [`Self::step_page`], but applies Grab distance targets (`row_id`, world aim).
    ///
    /// Host (x00ad) uses this so `mvcc_xpbd` keeps Grab follow while contacts stay on.
    pub fn step_page_with_grabs(
        &mut self,
        page: &mut HotPhysicsPage,
        grab_targets: &[(u32, [f64; 3])],
        dt: f64,
    ) {
        self.world.hot_grows.begin_tick();
        self.pull_page(page);
        xpbd::sync_prev_capacity(&mut self.world);
        xpbd::step(
            &mut self.world,
            &mut self.topo,
            &[],
            grab_targets,
            Some(self.bounds),
            dt,
        );
        self.push_page(page);
        // Intentionally no `commit_prev_from_curr`: next `pull_page` rebuilds Prev
        // from page deltas (avoids full-sheet clone on the page path).
    }

    /// Number of tracked hot-path Vec grows during the most recent `step_page*` call (s-789).
    #[inline]
    pub fn last_tick_hot_grows(&self) -> u32 {
        self.world.hot_grows.tick_grows()
    }

    fn pull_page(&mut self, page: &mut HotPhysicsPage) {
        ensure_sheet_len(&mut self.world.curr, ENTITIES_PER_PAGE);
        ensure_sheet_len(&mut self.world.prev, ENTITIES_PER_PAGE);
        self.world.curr.clear_dirty();
        self.world.prev.clear_dirty();

        let ox = page.cell_origin_x;
        let oy = page.cell_origin_y;
        let oz = page.cell_origin_z;

        for idx in 0..ENTITIES_PER_PAGE {
            let row = idx as u32;
            if !page.is_active(idx) {
                tombstone_fixed(&mut self.world.curr, row);
                tombstone_fixed(&mut self.world.prev, row);
                continue;
            }

            let shape = self.colliders.get(idx);
            let inv_mass = page.soa.inv_mass[idx] as f64;
            let curr_local = [
                page.soa.pos_x[idx],
                page.soa.pos_y[idx],
                page.soa.pos_z[idx],
            ];
            let delta = [
                page.soa.delta_x[idx],
                page.soa.delta_y[idx],
                page.soa.delta_z[idx],
            ];
            let prev_local = [
                curr_local[0] - delta[0],
                curr_local[1] - delta[1],
                curr_local[2] - delta[2],
            ];

            // Page-face contract (x00ad): **DYNAMIC ≡ inv_mass > 0**.
            // Do not stamp DYNAMIC on every active row (that let sensor spheres shove
            // dynamics). Kinematic/static keep COLLIDER only; static BOX still emits
            // contacts via `row_emits_body_contact`. A future sheet row that is
            // DYNAMIC with inv_mass==0 would lose DYNAMIC on this path until the
            // page grows an explicit dynamic mask.
            let mut ready = ReadinessMask(
                ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
            );
            if inv_mass > 0.0 {
                ready = ready.with_bits(ReadinessMask::DYNAMIC);
            }
            if page.is_grabbed(idx) {
                ready = ready.with_bits(ReadinessMask::GRABBED);
            }
            if page.is_sleeping(idx) && inv_mass > 0.0 {
                ready = ready.with_bits(ReadinessMask::SLEEPING);
            }

            let mut curr_xf = WorldTransformf64::identity_at([
                ox + f64::from(curr_local[0]),
                oy + f64::from(curr_local[1]),
                oz + f64::from(curr_local[2]),
            ]);
            curr_xf.inv_mass = inv_mass;
            curr_xf.rotation = [
                page.soa.rot_x[idx],
                page.soa.rot_y[idx],
                page.soa.rot_z[idx],
                page.soa.rot_w[idx],
            ];
            curr_xf.frame_delta_xyz = delta;

            let mut prev_xf = WorldTransformf64::identity_at([
                ox + f64::from(prev_local[0]),
                oy + f64::from(prev_local[1]),
                oz + f64::from(prev_local[2]),
            ]);
            prev_xf.inv_mass = inv_mass;
            prev_xf.rotation = curr_xf.rotation;

            let gravity_scale = page.gravity_scale[idx];
            let linear_damping = page.soa.damping[idx];
            if self
                .world
                .curr
                .write_fixed_slot_with_dynamics(
                    row,
                    ready,
                    curr_xf,
                    shape,
                    gravity_scale,
                    linear_damping,
                )
                .is_err()
                || self
                    .world
                    .prev
                    .write_fixed_slot_with_dynamics(
                        row,
                        ready,
                        prev_xf,
                        shape,
                        gravity_scale,
                        linear_damping,
                    )
                    .is_err()
            {
                // Quarantine: deactivate, scrub SoA NaN/Inf, tombstone sheet rows.
                page.quarantine_slot(idx);
                tombstone_fixed(&mut self.world.curr, row);
                tombstone_fixed(&mut self.world.prev, row);
            }
        }
    }

    fn push_page(&mut self, page: &mut HotPhysicsPage) {
        let ox = page.cell_origin_x;
        let oy = page.cell_origin_y;
        let oz = page.cell_origin_z;
        page.dirty_entity_mask = [0; super::page::BITMASK_WORDS];

        for idx in 0..ENTITIES_PER_PAGE {
            if !page.is_active(idx) {
                continue;
            }
            if idx >= self.world.curr.len() {
                continue;
            }
            let xf = self.world.curr.world_transforms[idx];
            if !xf.is_finite() {
                continue;
            }
            let lx = (xf.position[0] - ox) as f32;
            let ly = (xf.position[1] - oy) as f32;
            let lz = (xf.position[2] - oz) as f32;
            if !(lx.is_finite() && ly.is_finite() && lz.is_finite()) {
                continue;
            }
            page.soa.pos_x[idx] = lx;
            page.soa.pos_y[idx] = ly;
            page.soa.pos_z[idx] = lz;
            page.soa.delta_x[idx] = xf.frame_delta_xyz[0];
            page.soa.delta_y[idx] = xf.frame_delta_xyz[1];
            page.soa.delta_z[idx] = xf.frame_delta_xyz[2];
            page.soa.inv_mass[idx] = xf.inv_mass as f32;
            page.soa.rot_x[idx] = xf.rotation[0];
            page.soa.rot_y[idx] = xf.rotation[1];
            page.soa.rot_z[idx] = xf.rotation[2];
            page.soa.rot_w[idx] = xf.rotation[3];

            let sleeping = self.world.curr.readiness[idx].contains(ReadinessMask::SLEEPING);
            page.set_sleeping(idx, sleeping);
            if row_is_dirty(&self.world.curr, idx as u32) || xf.frame_delta_xyz != [0.0, 0.0, 0.0] {
                page.mark_dirty(idx);
            }
        }
    }
}

fn ensure_sheet_len(sheet: &mut EpochSheet, len: usize) {
    sheet.ensure_len_append(len);
}

fn tombstone_fixed(sheet: &mut EpochSheet, row: u32) {
    let _ = sheet.write_fixed_slot(
        row,
        ReadinessMask(ReadinessMask::TOMBSTONE),
        WorldTransformf64::default(),
        ColliderShape::default(),
    );
}

fn row_is_dirty(sheet: &EpochSheet, row_id: u32) -> bool {
    let wi = (row_id / 64) as usize;
    let bi = row_id % 64;
    sheet
        .dirty_summary_words
        .get(wi)
        .is_some_and(|w| (w & (1u64 << bi)) != 0)
}

/// Bit-exact page fingerprint for determinism tests (soa + origins + all masks).
pub fn page_fingerprint(page: &HotPhysicsPage) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut h = DefaultHasher::new();
    bytemuck::bytes_of(&page.soa).hash(&mut h);
    page.cell_origin_x.to_bits().hash(&mut h);
    page.cell_origin_y.to_bits().hash(&mut h);
    page.cell_origin_z.to_bits().hash(&mut h);
    for w in &page.active_mask {
        w.hash(&mut h);
    }
    for w in &page.dirty_entity_mask {
        w.hash(&mut h);
    }
    for w in page.grabbed_mask_words() {
        w.hash(&mut h);
    }
    for w in &page.sleeping_mask {
        w.hash(&mut h);
    }
    page.holder_slots().hash(&mut h);
    page.holder_since_ticks().hash(&mut h);
    for g in &page.gravity_scale {
        g.to_bits().hash(&mut h);
    }
    h.finish()
}

/// True when two pages match bit-for-bit on SoA + all masks + holders + dynamics params (incl. dirty).
pub fn pages_bit_equal(a: &HotPhysicsPage, b: &HotPhysicsPage) -> bool {
    bytemuck::bytes_of(&a.soa) == bytemuck::bytes_of(&b.soa)
        && a.cell_origin_x.to_bits() == b.cell_origin_x.to_bits()
        && a.cell_origin_y.to_bits() == b.cell_origin_y.to_bits()
        && a.cell_origin_z.to_bits() == b.cell_origin_z.to_bits()
        && a.active_mask == b.active_mask
        && a.dirty_entity_mask == b.dirty_entity_mask
        && a.grabbed_mask_words() == b.grabbed_mask_words()
        && a.sleeping_mask == b.sleeping_mask
        && a.holder_slots() == b.holder_slots()
        && a.holder_since_ticks() == b.holder_since_ticks()
        && a.gravity_scale
            .iter()
            .zip(&b.gravity_scale)
            .all(|(x, y)| x.to_bits() == y.to_bits())
}

#[cfg(test)]
mod tests;
