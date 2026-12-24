//! Subtree duplication and compensating rollback on [`PhysicsWorld`].

use super::super::*;

impl PhysicsWorld {
    /// Clone physics bodies + hierarchy for a live [`alchemy_shared_sim::DuplicatePlan`] (S11).
    ///
    /// Validates every source/target ID and offset up front so failures are fail-closed
    /// without mutating physics state.
    pub fn spawn_duplicate_subtree(
        &mut self,
        plan: &alchemy_shared_sim::DuplicatePlan,
        offset: [f64; 3],
    ) -> Result<(), &'static str> {
        if !offset.iter().all(|v| v.is_finite()) {
            return Err("non-finite duplicate offset");
        }
        if plan.remap.entity_map.is_empty() || plan.nodes.len() != plan.remap.entity_map.len() {
            return Err("empty or mismatched duplicate plan");
        }
        if self
            .wire_to_local
            .len()
            .saturating_add(plan.remap.entity_map.len())
            > self.wire_to_local.max_entries()
        {
            return Err("wire_to_local capacity exceeded");
        }

        let mut new_ids: HashSet<u32> = HashSet::with_capacity(plan.remap.entity_map.len());
        let mut sources: Vec<(u32, u32, bool, Option<usize>)> =
            Vec::with_capacity(plan.remap.entity_map.len());

        for &(old_id, new_id) in &plan.remap.entity_map {
            if old_id == 0
                || new_id == 0
                || alchemy_protocol::scene_entry_is_user_root(old_id)
                || alchemy_protocol::scene_entry_is_user_root(new_id)
            {
                return Err("invalid duplicate entity id");
            }
            self.can_bind_wire_entity(new_id)?;
            if !new_ids.insert(new_id) {
                return Err("duplicate target entity id");
            }
            if self.entity_rows.contains_key(&new_id)
                || self.meshes.contains(&new_id)
                || self.boxes.entity_ids.contains(&new_id)
            {
                return Err("target entity already exists");
            }
            let Some(&old_handle) = self.entity_rows.get(&old_id) else {
                return Err("source entity missing in physics");
            };
            let old_idx = old_handle.row_id as usize;
            if old_idx >= self.world.curr.world_transforms.len() {
                return Err("source row oob");
            }
            let p = self.world.curr.world_transforms[old_idx].position;
            if !(p[0] + offset[0]).is_finite()
                || !(p[1] + offset[1]).is_finite()
                || !(p[2] + offset[2]).is_finite()
            {
                return Err("non-finite duplicate position");
            }
            let is_mesh = self.meshes.contains(&old_id);
            let is_empty = !is_mesh && self.empty_nodes.contains(&old_id);
            let box_idx = if is_mesh || is_empty {
                None
            } else {
                self.boxes.entity_ids.iter().position(|&id| id == old_id)
            };
            if !is_mesh && !is_empty && box_idx.is_none() {
                return Err("source entity is neither mesh, box, nor empty");
            }
            sources.push((old_id, new_id, is_mesh, box_idx));
        }

        for node in &plan.nodes {
            if let Some(parent_id) = node.parent {
                if !self.entity_rows.contains_key(&parent_id) && !new_ids.contains(&parent_id) {
                    return Err("duplicate parent missing in physics");
                }
            }
        }

        // All preconditions verified — materialize rows in deterministic topological order.
        for &(old_id, new_id, is_mesh, box_idx) in &sources {
            let old_handle = self.entity_rows[&old_id];
            let old_xf = self.world.curr.world_transforms[old_handle.row_id as usize];
            let new_pos = [
                old_xf.position[0] + offset[0],
                old_xf.position[1] + offset[1],
                old_xf.position[2] + offset[2],
            ];
            let rot = old_xf.rotation;
            let scale = self.scale_for(old_id);
            let color = self.color_for(old_id);
            let flags = self.scene_flags.get(&old_id).copied().unwrap_or(0);

            let handle = if is_mesh {
                let h = alloc_dynamic_sphere(
                    &mut self.world,
                    new_pos,
                    rot,
                    scale,
                    new_id,
                    PHYS_BALL_RADIUS,
                    true,
                );
                self.meshes.push(new_id);
                h
            } else if let Some(b_idx) = box_idx {
                let he = self.boxes.half_extents[b_idx];
                let can_grab = self.boxes.grabbable[b_idx];
                let old_idx = old_handle.row_id as usize;
                let old_collider = self.world.curr.colliders[old_idx];
                let old_gs = self.world.curr.gravity_scale[old_idx];
                let old_ld = self.world.curr.linear_damping[old_idx];
                let old_dynamic =
                    self.world.curr.readiness[old_idx].is_ready(ReadinessMask::DYNAMIC);
                let cloned_inv_mass =
                    if old_dynamic && old_xf.inv_mass.is_finite() && old_xf.inv_mass > 0.0 {
                        old_xf.inv_mass
                    } else {
                        0.0
                    };
                let h = self.world.curr.alloc_row();
                let xf = xf_at(new_pos, rot, scale, cloned_inv_mass);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                let _ = self
                    .world
                    .curr
                    .set_dynamics_params(h.row_id, old_gs, old_ld);
                self.world.curr.colliders[h.row_id as usize] = old_collider;
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if old_dynamic && cloned_inv_mass > 0.0 {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                }
                self.world.curr.readiness[h.row_id as usize] = mask;
                self.world.curr.owner_scope[h.row_id as usize] = new_id;
                self.boxes.entity_ids.push(new_id);
                self.boxes.grabbable.push(can_grab);
                self.boxes.half_extents.push(he);
                if self.component_projected_boxes.contains(&old_id) {
                    self.component_projected_boxes.insert(new_id);
                }
                if self
                    .entity_rows
                    .get(&old_id)
                    .is_some_and(|old_h| self.rigid_body_rows.contains(&old_h.row_id))
                {
                    self.rigid_body_rows.insert(h.row_id);
                }
                h
            } else {
                let h = self.world.curr.alloc_row();
                let xf = xf_at(new_pos, rot, scale, 0.0);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape::default();
                self.world.curr.readiness[h.row_id as usize] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.owner_scope[h.row_id as usize] = new_id;
                self.empty_nodes.insert(new_id);
                h
            };

            xpbd::sync_prev_capacity(&mut self.world);
            let row = handle.row_id as usize;
            if row < self.world.prev.len() {
                self.world.prev.world_transforms[row] = self.world.curr.world_transforms[row];
            }
            self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
            self.colors.insert(new_id, color);
            self.scene_flags.insert(new_id, flags);
            self.scales.insert(new_id, scale);
            if self.component_authored_entities.contains(&old_id) {
                self.component_authored_entities.insert(new_id);
            }
            if self.register_entity_row(new_id, handle).is_err() {
                let _ = self.world.curr.tombstone(handle);
                self.rollback_duplicate_entities(&plan.remap.entity_map);
                return Err("wire_to_local bind failed");
            }
            self.ensure_topo_len();
            if row < self.local_transforms.len() {
                self.local_transforms[row] = self.world.curr.world_transforms[row];
            }
        }

        let saved_parents_dirty = self.frame_bridge.parents_dirty;
        let saved_pending_parents = self.frame_bridge.pending_parents.clone();
        let saved_teleports = self.pending_teleport_rows.clone();
        for node in &plan.nodes {
            if let Some(parent_id) = node.parent {
                if let Err(err) = self.queue_live_reparent(node.entity_id, parent_id) {
                    self.frame_bridge.parents_dirty = saved_parents_dirty;
                    self.frame_bridge.pending_parents = saved_pending_parents;
                    self.pending_teleport_rows = saved_teleports;
                    self.rollback_duplicate_entities(&plan.remap.entity_map);
                    return Err(err);
                }
            }
        }

        self.publish_dirty = true;
        Ok(())
    }

    /// Compensating rollback for duplicated physics entities if the tick barrier fails (S11).
    pub fn rollback_duplicate_entities(&mut self, entity_map: &[(u32, u32)]) {
        for &(_, new_id) in entity_map.iter().rev() {
            if let Some(pos) = self.meshes.iter().position(|&id| id == new_id) {
                self.meshes.remove(pos);
            }
            if self.boxes.entity_ids.last().copied() == Some(new_id) {
                self.boxes.entity_ids.pop();
                self.boxes.grabbable.pop();
                self.boxes.half_extents.pop();
            } else if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == new_id) {
                self.boxes.entity_ids.remove(pos);
                self.boxes.grabbable.remove(pos);
                self.boxes.half_extents.remove(pos);
                // Keep active grab indices valid if an interior box was ever removed.
                for slot_grab in &mut self.grabs {
                    if let Some(g) = slot_grab.as_mut() {
                        if g.index == pos {
                            *slot_grab = None;
                        } else if g.index > pos {
                            g.index -= 1;
                        }
                    }
                }
            }
            self.empty_nodes.remove(&new_id);
            self.component_projected_boxes.remove(&new_id);
            self.component_authored_entities.remove(&new_id);
            if let Some(handle) = self.unregister_entity_row(new_id) {
                self.rigid_body_rows.remove(&handle.row_id);
                let _ = self.world.curr.tombstone(handle);
            }
            self.colors.remove(&new_id);
            self.scene_flags.remove(&new_id);
            self.scales.remove(&new_id);
        }
        xpbd::sync_prev_capacity(&mut self.world);
        self.publish_dirty = true;
    }
}
