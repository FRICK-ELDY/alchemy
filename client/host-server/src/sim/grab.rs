//! Per-slot Grab: apply / release, pass / place held, Grab target collection.

use super::*;

impl PhysicsWorld {
    #[allow(dead_code)]
    pub fn pass_held(&mut self, from_slot: usize, to_slot: usize) -> bool {
        if from_slot >= self.slot_count || to_slot >= self.slot_count || from_slot == to_slot {
            return false;
        }
        let Some(g) = self.grabs[from_slot] else {
            return false;
        };
        if self.grabs[to_slot].is_some() {
            return false;
        }
        let (fx, fy, fz) = self.user_root_translation(from_slot);
        let (tx, ty, tz) = self.user_root_translation(to_slot);
        if !crate::finite::within_grab_start_distance((fx, fy, fz), (tx, ty, tz)) {
            return false;
        }
        let held_id = self.boxes.entity_ids[g.index];
        let holder_to = Self::user_root_entity_id(to_slot);
        let (bx, by, bz) = self.box_pose(g.index).0;
        let raw = [bx - tx, by - ty, bz - tz];
        let (ox, oy, oz) = crate::finite::clamp_hold_offset(raw[0], raw[1], raw[2]);
        let new_g = ActiveGrab {
            index: g.index,
            offset: [ox, oy, oz],
        };
        if self.slots.attach_held(holder_to, held_id).is_err() {
            return false;
        }
        self.grabs[from_slot] = None;
        self.grab_aims[to_slot] = [tx, ty, tz];
        self.grabs[to_slot] = Some(new_g);
        self.set_grabbed_bit(held_id, true, Some(to_slot as u8));
        true
    }

    #[allow(dead_code)]
    pub fn place_held(&mut self, slot: usize) -> bool {
        if slot >= self.slot_count || self.grabs[slot].is_none() {
            return false;
        }
        self.release_grab(slot);
        true
    }

    pub(super) fn box_held_by_other(&self, slot: usize, box_index: usize) -> bool {
        self.grabs[..self.slot_count]
            .iter()
            .enumerate()
            .any(|(s, g)| s != slot && g.map(|ag| ag.index == box_index).unwrap_or(false))
    }

    #[cfg(test)]
    pub fn apply_grab(
        &mut self,
        slot: usize,
        want_grab: bool,
        entity_id: u32,
        aim: (f32, f32, f32),
    ) {
        self.apply_grab_with_rot(slot, want_grab, entity_id, aim, [0.0; 4]);
    }

    #[cfg(test)]
    pub fn apply_grab_with_rot(
        &mut self,
        slot: usize,
        want_grab: bool,
        entity_id: u32,
        aim: (f32, f32, f32),
        grab_rot: [f32; 4],
    ) {
        self.apply_grab_with_rot_gated(slot, want_grab, entity_id, aim, grab_rot, true);
    }

    /// Apply per-slot Grab input with an external SoftLease start gate (`allow_start` · S14).
    ///
    /// When `allow_start` is `false`, starting a **new** grab is refused while already-held grabs
    /// continue updating normally and releases (`!want_grab`) always take effect.
    pub fn apply_grab_with_rot_gated(
        &mut self,
        slot: usize,
        want_grab: bool,
        entity_id: u32,
        aim: (f32, f32, f32),
        grab_rot: [f32; 4],
        allow_start: bool,
    ) {
        if slot >= self.user_root_slot_count() {
            return;
        }
        if !want_grab {
            self.release_grab(slot);
            return;
        }
        let (ux, uy, uz) = self.user_root_translation(slot);
        let (ax, ay, az) = crate::finite::clamp_hold_aim((ux, uy, uz), aim);
        self.grab_aims[slot] = [ax, ay, az];
        if let Some(active) = self.grabs[slot] {
            self.apply_held_grab_rotation(active.index, grab_rot);
            return;
        }
        if !allow_start {
            log::warn!(
                "grab start refused: slot={slot} entity={entity_id} SoftLease/allow_start=false"
            );
            return;
        }
        let Some(index) = self.entity_index(entity_id) else {
            let in_boxes = self.boxes.entity_ids.contains(&entity_id);
            let is_empty = self.empty_nodes.contains(&entity_id);
            log::warn!(
                "grab start refused: slot={slot} entity={entity_id} not grabbable Cuboid \
                 (in_boxes={in_boxes} empty={is_empty} boxes={})",
                self.boxes.entity_ids.len()
            );
            return;
        };
        if self.box_held_by_other(slot, index) {
            log::warn!("grab start refused: slot={slot} entity={entity_id} held by another slot");
            return;
        }
        let (tx, ty, tz) = self.box_pose(index).0;
        if !crate::finite::within_grab_start_distance((ux, uy, uz), (tx, ty, tz)) {
            log::warn!(
                "grab start refused: slot={slot} entity={entity_id} too far \
                 user=({ux:.2},{uy:.2},{uz:.2}) box=({tx:.2},{ty:.2},{tz:.2})"
            );
            return;
        }
        let raw = [tx - ax, ty - ay, tz - az];
        let (ox, oy, oz) = crate::finite::clamp_hold_offset(raw[0], raw[1], raw[2]);
        let held_id = self.boxes.entity_ids[index];
        let holder = Self::user_root_entity_id(slot);
        if self.slots.attach_held(holder, held_id).is_err() {
            log::warn!(
                "grab start refused: slot={slot} entity={held_id} SlotGraph attach_held failed"
            );
            return;
        }
        self.grabs[slot] = Some(ActiveGrab {
            index,
            offset: [ox, oy, oz],
        });
        self.set_grabbed_bit(held_id, true, Some(slot as u8));
        self.apply_held_grab_rotation(index, grab_rot);
    }

    fn apply_held_grab_rotation(&mut self, box_index: usize, grab_rot: [f32; 4]) {
        let Some(q) = crate::finite::sanitize_grab_rotation(grab_rot) else {
            return;
        };
        let Some(&held_id) = self.boxes.entity_ids.get(box_index) else {
            return;
        };
        let Some(handle) = self.entity_rows.get(&held_id).copied() else {
            return;
        };
        let idx = handle.row_id as usize;
        if let Some(xf) = self.world.curr.world_transforms.get_mut(idx) {
            if xf.rotation != q {
                xf.rotation = q;
                self.world.curr.mark_dirty(handle.row_id);
                self.publish_dirty = true;
            }
        }
    }

    pub(super) fn set_grabbed_bit(&mut self, held_id: u32, grabbed: bool, holder_slot: Option<u8>) {
        let Some(handle) = self.entity_rows.get(&held_id).copied() else {
            return;
        };
        let idx = handle.row_id as usize;
        let mask = self.world.curr.readiness[idx];
        self.world.curr.readiness[idx] = if grabbed {
            mask.with_bits(ReadinessMask::GRABBED)
                .without_bits(ReadinessMask::SLEEPING)
        } else {
            mask.without_bits(ReadinessMask::GRABBED)
        };
        // s-1122: single holder_slot authority on SimArena (durable + STATE_IS_GRABBED bit).
        if grabbed {
            if let Some(slot) = holder_slot {
                self.arena.set_holder(handle.row_id, slot);
            }
        } else {
            self.arena.clear_holder(handle.row_id);
        }
    }

    /// Release only the active grab held by `slot` without resetting the user root pose (S14).
    pub fn release_grab_for_slot(&mut self, slot: usize) {
        if slot < self.grabs.len() {
            self.release_grab(slot);
        }
    }

    /// True if `entity_id` is in a grabbed subtree (self or any ancestor grabbed) OR
    /// has any live descendant currently grabbed by any slot (S14).
    ///
    /// Zero-allocation `O(depth + slots * depth)` check used by `ScrubOverlayTable` so
    /// peer `…/scrub` POS/ROT cannot overwrite a grabbed subtree (parent or descendant).
    /// SCALE-only scrub may still apply while grabbed (Desktop Shift+wheel preview · s-696).
    pub fn is_grabbed_or_has_grabbed_relative(&self, entity_id: u32) -> bool {
        if self.is_in_grabbed_subtree(entity_id) {
            return true;
        }
        // Check whether any currently grabbed entity has `entity_id` as an ancestor.
        for slot in 0..self.slot_count {
            let Some(grabbed_id) = self.grab_entity_id(slot) else {
                continue;
            };
            let Some(handle) = self.entity_rows.get(&grabbed_id).copied() else {
                continue;
            };
            let mut row = handle.row_id as usize;
            for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
                let Some(&parent_row) = self.topo.parent_of.get(row) else {
                    break;
                };
                if parent_row == u32::MAX || parent_row as usize == row {
                    break;
                }
                row = parent_row as usize;
                if self.world.curr.owner_scope.get(row).copied() == Some(entity_id) {
                    return true;
                }
            }
        }
        false
    }

    /// True if `entity_id` or any of its live ancestors in `topo` is currently grabbed by any slot (S14).
    ///
    /// Zero-allocation `O(depth)` check.
    pub fn is_in_grabbed_subtree(&self, entity_id: u32) -> bool {
        let Some(handle) = self.entity_rows.get(&entity_id).copied() else {
            return false;
        };
        let mut row = handle.row_id as usize;
        for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
            let Some(&eid) = self.world.curr.owner_scope.get(row) else {
                break;
            };
            if (0..self.slot_count).any(|slot| self.grab_entity_id(slot) == Some(eid)) {
                return true;
            }
            let Some(&parent_row) = self.topo.parent_of.get(row) else {
                break;
            };
            if parent_row == u32::MAX || parent_row as usize == row {
                break;
            }
            row = parent_row as usize;
        }
        false
    }

    pub(super) fn release_grab(&mut self, slot: usize) {
        let Some(g) = self.grabs[slot].take() else {
            return;
        };
        let held_id = self.boxes.entity_ids[g.index];
        self.slots.clear_held(held_id);
        self.set_grabbed_bit(held_id, false, None);
        self.clear_logic_base_pose(held_id);
        if let Some(handle) = self.entity_rows.get(&held_id).copied() {
            let idx = handle.row_id as usize;
            // Drop from rest (no throw impulse — non-guarantee).
            self.world.curr.world_transforms[idx].frame_delta_xyz = [0.0, 0.0, 0.0];
        }
        // Align with Intent/spawn/`release_slot`: mask/delta change is outside XPBD displace.
        self.publish_dirty = true;
    }

    pub fn release_slot(&mut self, slot: usize) {
        if slot >= self.user_root_slot_count() {
            return;
        }
        self.release_grab(slot);
        let (sx, sy, sz) = self.user_root_spawns[slot];
        let rot = self.user_root_quats[slot];
        let Some(handle) = self.user_root_rows[slot] else {
            return;
        };
        let scale = self.scale_for(Self::user_root_entity_id(slot));
        let xf = xf_at([sx as f64, sy as f64, sz as f64], rot, scale, 0.0);
        let _ = self.world.curr.set_transform(handle.row_id, xf);
        let idx = handle.row_id as usize;
        if idx < self.world.prev.len() {
            self.world.prev.world_transforms[idx] = xf;
        }
        self.publish_dirty = true;
    }

    pub fn grab_entity_id(&self, slot: usize) -> Option<u32> {
        if slot >= self.slot_count {
            return None;
        }
        self.grabs[slot].map(|ag| self.boxes.entity_ids[ag.index])
    }

    /// Box SoA index held by `slot`, if any (wire holder fill · x00af).
    pub fn grabbed_box_index(&self, slot: usize) -> Option<usize> {
        if slot >= self.slot_count {
            return None;
        }
        self.grabs[slot].map(|ag| ag.index)
    }

    pub(super) fn has_active_grab(&self) -> bool {
        self.grabs[..self.slot_count].iter().any(|g| g.is_some())
    }

    pub(super) fn collect_grab_targets_into(&mut self) {
        self.grab_targets_scratch.clear();
        for slot in 0..self.slot_count {
            let Some(g) = self.grabs[slot] else {
                continue;
            };
            let held_id = self.boxes.entity_ids[g.index];
            let Some(handle) = self.entity_rows.get(&held_id) else {
                continue;
            };
            let aim = self.grab_aims[slot];
            let before = self.grab_targets_scratch.capacity();
            self.grab_targets_scratch.push((
                handle.row_id,
                [
                    (aim[0] + g.offset[0]) as f64,
                    (aim[1] + g.offset[1]) as f64,
                    (aim[2] + g.offset[2]) as f64,
                ],
            ));
            if self.grab_targets_scratch.capacity() > before {
                self.world.hot_grows.record_grow();
            }
        }
    }
}
