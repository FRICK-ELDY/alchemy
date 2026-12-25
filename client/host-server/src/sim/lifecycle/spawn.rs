//! Single-entity spawn and despawn operations on [`PhysicsWorld`].

use super::super::*;

impl PhysicsWorld {
    /// Spawn a live Empty / Box / Sphere node created via `EditCreateNode` (S13).
    pub fn spawn_created_node(
        &mut self,
        entity_id: u32,
        parent_entity_id: u32,
        pose: [f64; 10],
        flags: u32,
        half_extent: f32,
        primitive_kind: u32,
    ) -> Result<(), &'static str> {
        if entity_id == 0 || alchemy_protocol::scene_entry_is_user_root(entity_id) {
            return Err("invalid created entity id");
        }
        self.can_bind_wire_entity(entity_id)?;
        if self.entity_rows.contains_key(&entity_id)
            || self.meshes.contains(&entity_id)
            || self.boxes.entity_ids.contains(&entity_id)
            || self.empty_nodes.contains(&entity_id)
        {
            return Err("created entity id already exists in physics");
        }
        if parent_entity_id != 0 && !self.entity_rows.contains_key(&parent_entity_id) {
            return Err("parent entity missing in physics");
        }
        if !pose.iter().all(|v| v.is_finite()) || pose[7] <= 0.0 || pose[8] <= 0.0 || pose[9] <= 0.0
        {
            return Err("invalid created node pose");
        }
        let pos = [pose[0], pose[1], pose[2]];
        let rot = [
            pose[3] as f32,
            pose[4] as f32,
            pose[5] as f32,
            pose[6] as f32,
        ];
        let scale = [pose[7] as f32, pose[8] as f32, pose[9] as f32];
        let can_grab = alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(flags);

        let handle =
            if primitive_kind == alchemy_protocol::primitive_kind::EMPTY || half_extent <= 0.0 {
                let h = self.world.curr.alloc_row();
                let xf = xf_at(pos, rot, scale, 0.0);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape::default();
                self.world.curr.readiness[h.row_id as usize] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.empty_nodes.insert(entity_id);
                h
            } else {
                let h = self.world.curr.alloc_row();
                let inv_mass = if can_grab { 1.0 } else { 0.0 };
                let xf = xf_at(pos, rot, scale, inv_mass);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                let shape_type = if primitive_kind == alchemy_protocol::primitive_kind::SPHERE {
                    ColliderShape::SPHERE
                } else {
                    ColliderShape::BOX
                };
                self.world.curr.colliders[h.row_id as usize] = ColliderShape {
                    shape_type,
                    extents: [half_extent, half_extent, half_extent],
                    ..Default::default()
                };
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if can_grab {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                }
                self.world.curr.readiness[h.row_id as usize] = mask;
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.boxes.entity_ids.push(entity_id);
                self.boxes.grabbable.push(can_grab);
                self.boxes.half_extents.push(half_extent);
                h
            };

        xpbd::sync_prev_capacity(&mut self.world);
        let row = handle.row_id as usize;
        if row < self.world.prev.len() {
            self.world.prev.world_transforms[row] = self.world.curr.world_transforms[row];
        }
        self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
        self.colors.insert(entity_id, (0.85, 0.85, 0.9, 1.0));
        self.scene_flags.insert(entity_id, flags);
        self.scales.insert(entity_id, scale);
        if self.register_entity_row(entity_id, handle).is_err() {
            let _ = self.world.curr.tombstone(handle);
            self.empty_nodes.remove(&entity_id);
            if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
                self.boxes.entity_ids.remove(pos);
                self.boxes.grabbable.remove(pos);
                self.boxes.half_extents.remove(pos);
            }
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            return Err("wire_to_local bind failed");
        }
        self.ensure_topo_len();
        if row < self.local_transforms.len() {
            self.local_transforms[row] = self.world.curr.world_transforms[row];
        }
        if parent_entity_id != 0 {
            if let Err(err) = self.queue_live_reparent(entity_id, parent_entity_id) {
                let _ = self.despawn_mesh_entity(entity_id);
                return Err(err);
            }
        }
        // Empty hierarchy slots must hit the dirty wire (s-736 ObjectRoot Frame gap).
        self.world.curr.mark_dirty(handle.row_id);
        self.publish_dirty = true;
        Ok(())
    }

    /// Compensating rollback for a created node if the tick barrier fails (S13).
    pub fn rollback_created_node(&mut self, entity_id: u32) {
        let _ = self.despawn_mesh_entity(entity_id);
    }

    pub fn despawn_mesh_entity(&mut self, entity_id: u32) -> bool {
        let removed = self.despawn_mesh_entity_inner(entity_id);
        if removed {
            self.logic_base_poses.remove(&entity_id);
        }
        removed
    }

    fn despawn_mesh_entity_inner(&mut self, entity_id: u32) -> bool {
        if let Some(pos) = self.meshes.iter().position(|&id| id == entity_id) {
            let Some(handle) = self.unregister_entity_row(entity_id) else {
                self.meshes.remove(pos);
                self.colors.remove(&entity_id);
                self.scales.remove(&entity_id);
                return false;
            };
            if self.world.curr.tombstone(handle).is_err() {
                let _ = self.register_entity_row(entity_id, handle);
                return false;
            }
            self.rigid_body_rows.remove(&handle.row_id);
            self.arena.clear_holder(handle.row_id);
            self.wire_dirty.clear_slot(handle.row_id);
            self.meshes.remove(pos);
            self.component_authored_entities.remove(&entity_id);
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            xpbd::sync_prev_capacity(&mut self.world);
            self.publish_dirty = true;
            return true;
        }
        // S12: also allow despawning cuboid entities (e.g., unsaved Box duplicates).
        if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
            let Some(handle) = self.unregister_entity_row(entity_id) else {
                return false;
            };
            if self.world.curr.tombstone(handle).is_err() {
                let _ = self.register_entity_row(entity_id, handle);
                return false;
            }
            self.rigid_body_rows.remove(&handle.row_id);
            // Detach any active grab referencing this box and clear durable holder_slot / wire_dirty
            // explicitly because `entity_rows` has already removed `entity_id`.
            for slot in 0..self.slot_count {
                if let Some(g) = self.grabs[slot] {
                    if g.index == pos {
                        self.release_grab(slot);
                    }
                }
            }
            self.arena.clear_holder(handle.row_id);
            self.wire_dirty.clear_slot(handle.row_id);
            self.boxes.entity_ids.remove(pos);
            self.boxes.grabbable.remove(pos);
            self.boxes.half_extents.remove(pos);
            self.component_projected_boxes.remove(&entity_id);
            self.component_authored_entities.remove(&entity_id);
            for slot_grab in &mut self.grabs {
                if let Some(g) = slot_grab.as_mut() {
                    if g.index > pos {
                        g.index -= 1;
                    }
                }
            }
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            xpbd::sync_prev_capacity(&mut self.world);
            self.publish_dirty = true;
            return true;
        }
        // S13: also allow despawning empty transform nodes.
        if self.empty_nodes.remove(&entity_id) {
            if let Some(handle) = self.unregister_entity_row(entity_id) {
                self.rigid_body_rows.remove(&handle.row_id);
                self.arena.clear_holder(handle.row_id);
                self.wire_dirty.clear_slot(handle.row_id);
                let _ = self.world.curr.tombstone(handle);
            }
            self.component_authored_entities.remove(&entity_id);
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            xpbd::sync_prev_capacity(&mut self.world);
            self.publish_dirty = true;
            return true;
        }
        false
    }

    pub fn spawn_mesh_entry(&mut self, entry: &SceneEntry) -> bool {
        if classify_scene_entry(entry) != EntityKind::Mesh {
            return false;
        }
        if self.can_bind_wire_entity(entry.entity_id).is_err() {
            return false;
        }
        if self.meshes.contains(&entry.entity_id)
            || self.boxes.entity_ids.contains(&entry.entity_id)
            || self.entity_rows.contains_key(&entry.entity_id)
        {
            return false;
        }
        let handle = alloc_dynamic_sphere(
            &mut self.world,
            [entry.x, entry.y, entry.z],
            entry_quat_xyzw(entry),
            entry_scale_f32(entry),
            entry.entity_id,
            PHYS_BALL_RADIUS,
            true,
        );
        if self.register_entity_row(entry.entity_id, handle).is_err() {
            let _ = self.world.curr.tombstone(handle);
            return false;
        }
        xpbd::sync_prev_capacity(&mut self.world);
        let i = handle.row_id as usize;
        if i < self.world.prev.len() {
            self.world.prev.world_transforms[i] = self.world.curr.world_transforms[i];
        }
        // Spawn at rest — no demo kick (#404; take-out must not inherit host drift).
        self.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
        self.colors
            .insert(entry.entity_id, scene_entry_color_rgba(entry));
        self.scene_flags.insert(entry.entity_id, entry.flags);
        self.scales.insert(entry.entity_id, entry_scale_f32(entry));
        self.meshes.push(entry.entity_id);
        // Grow topo with new roots; do not wipe existing creative parents.
        self.ensure_topo_len();
        // x00eb: no pending_teleport — fresh rows rely on pack ABA (Prev←Curr).
        // Reparent/warp on an existing row still goes through `queue_teleport_row`.
        self.publish_dirty = true;
        true
    }
}
