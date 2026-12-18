//! Pose, color, scale queries, wire pose snapshots, and per-tick step / user intent entry points.
//!
//! Guarantees: read-only accessors sample Epoch `curr` without mutating simulation state;
//! [`PhysicsWorld::apply_user_intent`] and `PhysicsWorld::step` preserve finite poses
//! and mark `publish_dirty` when host authority changes.
//! Non-guarantees: network packet encoding or Zenoh publish scheduling.

use super::*;

impl PhysicsWorld {
    /// Snapshot current wire-format pose for `entity_id` (used at Duplicate barrier Ok; S12).
    pub fn wire_entity_pose(&self, entity_id: u32) -> Option<alchemy_protocol::Entity> {
        let handle = self.entity_rows.get(&entity_id)?;
        let idx = handle.row_id as usize;
        if idx >= self.world.curr.len() {
            return None;
        }
        let xf = &self.world.curr.world_transforms[idx];
        let (r, g, b, a) = self.color_for(entity_id);
        Some(alchemy_protocol::Entity {
            id: entity_id,
            x: xf.position[0],
            y: xf.position[1],
            z: xf.position[2],
            r,
            g,
            b,
            a,
            qx: f64::from(xf.rotation[0]),
            qy: f64::from(xf.rotation[1]),
            qz: f64::from(xf.rotation[2]),
            qw: f64::from(xf.rotation[3]),
            sx: f64::from(xf.scale[0]),
            sy: f64::from(xf.scale[1]),
            sz: f64::from(xf.scale[2]),
            holder: ENTITY_HOLDER_NONE,
        })
    }

    pub fn mesh_pose_for(&self, entity_id: u32) -> Option<((f32, f32, f32), [f32; 4])> {
        if !self.meshes.contains(&entity_id) {
            return None;
        }
        let handle = self.entity_rows.get(&entity_id)?;
        Some(self.pose_from_row(handle.row_id))
    }

    /// World pose for an Empty / transform-only node (s-736 hierarchy slots).
    ///
    /// Full-scan Frame publish must not reuse [`Self::mesh_pose_for`] — that gate requires
    /// `meshes` membership and silently drops every Empty (ObjectRoot before Cuboid promote,
    /// `view`/`render` slots, etc.).
    pub fn empty_pose_for(&self, entity_id: u32) -> Option<((f32, f32, f32), [f32; 4])> {
        if !self.empty_nodes.contains(&entity_id) {
            return None;
        }
        let handle = self.entity_rows.get(&entity_id)?;
        Some(self.pose_from_row(handle.row_id))
    }

    pub fn color_for(&self, entity_id: u32) -> (f32, f32, f32, f32) {
        self.colors
            .get(&entity_id)
            .copied()
            .unwrap_or((1.0, 1.0, 1.0, 1.0))
    }

    pub fn scale_for(&self, entity_id: u32) -> [f32; 3] {
        self.scales
            .get(&entity_id)
            .copied()
            .unwrap_or([1.0, 1.0, 1.0])
    }

    pub fn user_root_entity_id(slot: usize) -> u32 {
        USER_ROOT_ENTITY_FIRST + slot as u32
    }

    pub(super) fn entity_index(&self, entity_id: u32) -> Option<usize> {
        self.entity_index_for_grab_diag(entity_id)
    }

    /// Public for host_loop pre-grab promote (s-736); same filter as Grab start.
    pub fn entity_index_for_grab_diag(&self, entity_id: u32) -> Option<usize> {
        self.boxes
            .entity_ids
            .iter()
            .position(|&id| id == entity_id)
            .filter(|&i| self.boxes.grabbable.get(i).copied().unwrap_or(false))
    }

    pub fn loco_mode(&self) -> LocoMode {
        self.loco_mode
    }

    /// One fixed 60Hz XPBD tick + Prev/Curr publish (unit tests; production uses [`Self::step_dt`]).
    #[cfg(test)]
    pub fn step(&mut self) {
        let _ = self.step_dt(DEFAULT_DT as f32);
    }

    pub fn apply_user_intent(&mut self, slot: usize, mx: f32, my: f32, mz: f32, dt: f32) {
        if slot >= self.user_root_slot_count() {
            return;
        }
        let (mx, my, mz) = crate::finite::clamp_move_vector(mx, my, mz);
        let speed = self.move_speed;
        let Some(handle) = self.user_root_rows[slot] else {
            return;
        };
        let idx = handle.row_id as usize;
        let mut xf = self.world.curr.world_transforms[idx];
        let t = xf.position;
        match self.loco_mode {
            LocoMode::Noclip | LocoMode::Fly => {
                xf.position = [
                    t[0] + (mx * speed * dt) as f64,
                    t[1] + (my * speed * dt) as f64,
                    t[2] + (mz * speed * dt) as f64,
                ];
            }
            LocoMode::Walk => {
                xf.position = [
                    t[0] + (mx * speed * dt) as f64,
                    t[1],
                    t[2] + (mz * speed * dt) as f64,
                ];
            }
        }
        // Neutral stick (`overlay.active` stays true) must not defeat idle publish skip.
        let moved = xf.position != t;
        if moved && xf.is_finite() {
            let _ = self.world.curr.set_transform(handle.row_id, xf);
            if idx < self.world.prev.len() {
                self.world.prev.world_transforms[idx] = xf;
            }
            self.publish_dirty = true;
        }
    }

    /// Test helper: teleport a user_root without Intent (pass_held distance setup).
    #[cfg(test)]
    pub fn teleport_user_root(&mut self, slot: usize, t: (f32, f32, f32)) {
        if slot >= self.slot_count {
            return;
        }
        let Some(handle) = self.user_root_rows[slot] else {
            return;
        };
        let idx = handle.row_id as usize;
        let mut xf = self.world.curr.world_transforms[idx];
        xf.position = [t.0 as f64, t.1 as f64, t.2 as f64];
        let _ = self.world.curr.set_transform(handle.row_id, xf);
        if idx < self.world.prev.len() {
            self.world.prev.world_transforms[idx] = xf;
        }
        self.queue_teleport_row(handle.row_id);
        self.publish_dirty = true;
    }

    pub fn moving_pose(&self) -> ((f32, f32, f32), [f32; 4]) {
        let Some(id) = self.meshes.first().copied() else {
            return ((0.0, 5.0, 0.0), [0.0, 0.0, 0.0, 1.0]);
        };
        self.mesh_pose_for(id)
            .unwrap_or(((0.0, 5.0, 0.0), [0.0, 0.0, 0.0, 1.0]))
    }

    pub fn user_root_pose(&self, slot: usize) -> ((f32, f32, f32), [f32; 4]) {
        let fallback = (
            if slot < USER_ROOT_SLOTS_MAX {
                self.user_root_spawns[slot]
            } else {
                (0.0, 1.6, 6.0)
            },
            [0.0, 0.0, 0.0, 1.0],
        );
        if slot >= self.slot_count {
            return fallback;
        }
        self.user_root_rows[slot]
            .map(|h| self.pose_from_row(h.row_id))
            .unwrap_or(fallback)
    }

    pub fn box_pose(&self, index: usize) -> ((f32, f32, f32), [f32; 4]) {
        let he = self.boxes.half_extents.get(index).copied().unwrap_or(0.25);
        let Some(&id) = self.boxes.entity_ids.get(index) else {
            return ((0.0, he, 0.0), [0.0, 0.0, 0.0, 1.0]);
        };
        self.entity_rows
            .get(&id)
            .map(|h| self.pose_from_row(h.row_id))
            .unwrap_or(((0.0, he, 0.0), [0.0, 0.0, 0.0, 1.0]))
    }

    fn pose_from_row(&self, row_id: u32) -> ((f32, f32, f32), [f32; 4]) {
        let idx = row_id as usize;
        let xf = &self.world.curr.world_transforms[idx];
        (
            (
                xf.position[0] as f32,
                xf.position[1] as f32,
                xf.position[2] as f32,
            ),
            xf.rotation,
        )
    }

    pub fn moving_translation(&self) -> (f32, f32, f32) {
        self.moving_pose().0
    }

    pub fn user_root_translation(&self, slot: usize) -> (f32, f32, f32) {
        self.user_root_pose(slot).0
    }

    #[cfg(test)]
    pub fn row_dynamics_for_test(&self, entity_id: u32) -> Option<(bool, f64)> {
        let &handle = self.entity_rows.get(&entity_id)?;
        let row = handle.row_id as usize;
        if row >= self.world.curr.len() {
            return None;
        }
        Some((
            self.world.curr.readiness[row].is_ready(ReadinessMask::DYNAMIC),
            self.world.curr.world_transforms[row].inv_mass,
        ))
    }

    #[cfg(test)]
    pub fn row_dynamics_params_for_test(&self, entity_id: u32) -> Option<(f32, f32)> {
        let &handle = self.entity_rows.get(&entity_id)?;
        let row = handle.row_id as usize;
        if row >= self.world.curr.len() {
            return None;
        }
        Some((
            self.world.curr.gravity_scale[row],
            self.world.curr.linear_damping[row],
        ))
    }

    #[cfg(test)]
    pub fn last_tick_hot_grows_for_test(&self) -> u32 {
        let outer = self.world.hot_grows.tick_grows();
        match self.backend {
            SimBackendKind::EpochXpbd => outer,
            SimBackendKind::MvccXpbd => outer.saturating_add(
                self.mvcc
                    .as_ref()
                    .map_or(0, |m| m.adapter.last_tick_hot_grows()),
            ),
        }
    }
}
