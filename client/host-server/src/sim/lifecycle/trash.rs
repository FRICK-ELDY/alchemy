//! Logical Trash backup, eviction, and restore operations on [`PhysicsWorld`].

use super::super::*;

impl PhysicsWorld {
    /// Snapshot physics state into `trashed_backups` and remove `entity_id` for Trash delete (S13).
    pub fn despawn_entity_to_trash(&mut self, entity_id: u32) -> bool {
        let backup = self.capture_trashed_backup(entity_id);
        let removed = self.despawn_mesh_entity(entity_id);
        if removed {
            if let Some(entry) = backup {
                self.trashed_backups.insert(entity_id, entry);
            }
        }
        removed
    }

    fn capture_trashed_backup(&self, entity_id: u32) -> Option<TrashedPhysicsEntry> {
        let handle = self.entity_rows.get(&entity_id)?;
        let idx = handle.row_id as usize;
        if idx >= self.world.curr.world_transforms.len() {
            return None;
        }
        let xf = self.world.curr.world_transforms[idx];
        let kind = if self.meshes.contains(&entity_id) {
            TrashedBodyKind::Mesh
        } else if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
            let collider = self.world.curr.colliders[idx];
            let dynamic = self.world.curr.readiness[idx].is_ready(ReadinessMask::DYNAMIC);
            TrashedBodyKind::Box {
                half_extent: self.boxes.half_extents[pos],
                grabbable: self.boxes.grabbable[pos],
                dynamic,
                inv_mass: xf.inv_mass,
                gravity_scale: self.world.curr.gravity_scale[idx],
                linear_damping: self.world.curr.linear_damping[idx],
                collider,
                component_projected: self.component_projected_boxes.contains(&entity_id),
                rigid_body_driven: self.rigid_body_rows.contains(&handle.row_id),
            }
        } else if self.empty_nodes.contains(&entity_id) {
            TrashedBodyKind::Empty
        } else {
            return None;
        };
        Some(TrashedPhysicsEntry {
            pos: xf.position,
            rot: xf.rotation,
            scale: self.scale_for(entity_id),
            color: self.color_for(entity_id),
            flags: self.scene_flags.get(&entity_id).copied().unwrap_or(0),
            component_authored: self.component_authored_entities.contains(&entity_id),
            kind,
        })
    }

    /// Evict Trash physics backup when Trash GC hard-removes `entity_id` (S13).
    pub fn drop_trashed_backup(&mut self, entity_id: u32) {
        self.trashed_backups.remove(&entity_id);
    }

    /// Restore a logically trashed entity's physics body and parent link (Despawn Undo · S13).
    pub fn restore_trashed_entity(
        &mut self,
        entity_id: u32,
        restore_parent: u32,
    ) -> Result<(), &'static str> {
        if self.entity_rows.contains_key(&entity_id)
            || self.meshes.contains(&entity_id)
            || self.boxes.entity_ids.contains(&entity_id)
            || self.empty_nodes.contains(&entity_id)
        {
            return Err("restore target already live in physics");
        }
        self.can_bind_wire_entity(entity_id)?;
        if restore_parent != 0 && !self.entity_rows.contains_key(&restore_parent) {
            return Err("restore parent missing in physics");
        }
        let Some(backup) = self.trashed_backups.remove(&entity_id) else {
            return Err("trashed physics backup missing");
        };
        let handle = match backup.kind {
            TrashedBodyKind::Mesh => {
                let h = alloc_dynamic_sphere(
                    &mut self.world,
                    backup.pos,
                    backup.rot,
                    backup.scale,
                    entity_id,
                    PHYS_BALL_RADIUS,
                    true,
                );
                self.meshes.push(entity_id);
                h
            }
            TrashedBodyKind::Box {
                half_extent,
                grabbable,
                dynamic,
                inv_mass,
                gravity_scale,
                linear_damping,
                collider,
                component_projected,
                rigid_body_driven,
            } => {
                let h = self.world.curr.alloc_row();
                let restored_inv_mass = if dynamic && inv_mass.is_finite() && inv_mass > 0.0 {
                    inv_mass
                } else {
                    0.0
                };
                let xf = xf_at(backup.pos, backup.rot, backup.scale, restored_inv_mass);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                let _ =
                    self.world
                        .curr
                        .set_dynamics_params(h.row_id, gravity_scale, linear_damping);
                self.world.curr.colliders[h.row_id as usize] = collider;
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if dynamic && restored_inv_mass > 0.0 {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                }
                self.world.curr.readiness[h.row_id as usize] = mask;
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.boxes.entity_ids.push(entity_id);
                self.boxes.grabbable.push(grabbable);
                self.boxes.half_extents.push(half_extent);
                if component_projected {
                    self.component_projected_boxes.insert(entity_id);
                }
                if rigid_body_driven {
                    self.rigid_body_rows.insert(h.row_id);
                }
                h
            }
            TrashedBodyKind::Empty => {
                let h = self.world.curr.alloc_row();
                let xf = xf_at(backup.pos, backup.rot, backup.scale, 0.0);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape::default();
                self.world.curr.readiness[h.row_id as usize] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.owner_scope[h.row_id as usize] = entity_id;
                self.empty_nodes.insert(entity_id);
                h
            }
        };
        xpbd::sync_prev_capacity(&mut self.world);
        let row = handle.row_id as usize;
        if row < self.world.prev.len() {
            self.world.prev.world_transforms[row] = self.world.curr.world_transforms[row];
        }
        self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
        self.colors.insert(entity_id, backup.color);
        self.scene_flags.insert(entity_id, backup.flags);
        self.scales.insert(entity_id, backup.scale);
        if backup.component_authored {
            self.component_authored_entities.insert(entity_id);
        }
        if self.register_entity_row(entity_id, handle).is_err() {
            let _ = self.world.curr.tombstone(handle);
            if let Some(pos) = self.meshes.iter().position(|&id| id == entity_id) {
                self.meshes.remove(pos);
            }
            if let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
                self.boxes.entity_ids.remove(pos);
                self.boxes.grabbable.remove(pos);
                self.boxes.half_extents.remove(pos);
            }
            self.empty_nodes.remove(&entity_id);
            self.component_projected_boxes.remove(&entity_id);
            self.component_authored_entities.remove(&entity_id);
            self.rigid_body_rows.remove(&handle.row_id);
            self.colors.remove(&entity_id);
            self.scene_flags.remove(&entity_id);
            self.scales.remove(&entity_id);
            self.trashed_backups.insert(entity_id, backup);
            return Err("wire_to_local bind failed");
        }
        self.ensure_topo_len();
        if row < self.local_transforms.len() {
            self.local_transforms[row] = self.world.curr.world_transforms[row];
        }
        if restore_parent != 0 {
            if let Err(err) = self.queue_live_reparent(entity_id, restore_parent) {
                let _ = self.despawn_mesh_entity(entity_id);
                self.trashed_backups.insert(entity_id, backup);
                return Err(err);
            }
        }
        self.publish_dirty = true;
        Ok(())
    }
}
