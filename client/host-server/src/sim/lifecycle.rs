//! Entity lifecycle operations on [`PhysicsWorld`]: spawn, despawn, trash/restore, prefab, and duplicate.
//!
//! Guarantees: trash backups, prefab subtree spawns, and duplicate subtree spawns keep
//! `entity_rows`, `SlotGraph`, `CuboidBoxes`, `meshes`, and `empty_nodes` in lockstep
//! and mark `publish_dirty` on mutation.
//! Non-guarantees: SceneStore commit authorization or edit-ledger ACL checks.

use super::*;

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
            let is_sphere = self.world.curr.colliders[idx].shape_type == ColliderShape::SPHERE;
            let dynamic = self.world.curr.readiness[idx].is_ready(ReadinessMask::DYNAMIC);
            TrashedBodyKind::Box {
                half_extent: self.boxes.half_extents[pos],
                grabbable: self.boxes.grabbable[pos],
                dynamic,
                inv_mass: xf.inv_mass,
                gravity_scale: self.world.curr.gravity_scale[idx],
                linear_damping: self.world.curr.linear_damping[idx],
                is_sphere,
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
                is_sphere,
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
                self.world.curr.colliders[h.row_id as usize] = ColliderShape {
                    shape_type: if is_sphere {
                        ColliderShape::SPHERE
                    } else {
                        ColliderShape::BOX
                    },
                    extents: [half_extent, half_extent, half_extent],
                };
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
        self.entity_rows.insert(entity_id, handle);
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
        self.entity_rows.insert(entity_id, handle);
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

    /// Spawn a full subtree Prefab (Empty / Primitive / Mesh nodes + hierarchy) atomically (S13).
    pub fn spawn_prefab_subtree(
        &mut self,
        plan: &alchemy_shared_sim::DuplicatePlan,
        poses: &[(u32, alchemy_shared_sim::PrefabNodeTrs)],
        offset: [f64; 3],
        metas: &[crate::live_edit::PrefabSpawnPhysicsMeta],
    ) -> Result<(), &'static str> {
        if !offset.iter().all(|v| v.is_finite()) {
            return Err("non-finite prefab offset");
        }
        if plan.nodes.is_empty()
            || plan.nodes.len() != poses.len()
            || plan.nodes.len() != metas.len()
        {
            return Err("mismatched prefab plan lengths");
        }
        let mut new_ids: HashSet<u32> = HashSet::with_capacity(plan.nodes.len());
        for node in &plan.nodes {
            if node.entity_id == 0
                || alchemy_protocol::scene_entry_is_user_root(node.entity_id)
                || !new_ids.insert(node.entity_id)
                || self.entity_rows.contains_key(&node.entity_id)
                || self.meshes.contains(&node.entity_id)
                || self.boxes.entity_ids.contains(&node.entity_id)
                || self.empty_nodes.contains(&node.entity_id)
            {
                return Err("invalid or colliding prefab entity id");
            }
        }
        for node in &plan.nodes {
            if let Some(p) = node.parent {
                if !self.entity_rows.contains_key(&p) && !new_ids.contains(&p) {
                    return Err("prefab parent missing in physics");
                }
            }
        }
        let pose_by_new: HashMap<u32, alchemy_shared_sim::PrefabNodeTrs> =
            poses.iter().copied().collect();
        let meta_by_new: HashMap<u32, crate::live_edit::PrefabSpawnPhysicsMeta> =
            metas.iter().map(|&m| (m.entity_id, m)).collect();

        let mut spawned: Vec<u32> = Vec::with_capacity(plan.nodes.len());
        for node in &plan.nodes {
            let Some(&trs) = pose_by_new.get(&node.entity_id) else {
                for id in spawned.into_iter().rev() {
                    let _ = self.despawn_mesh_entity(id);
                }
                return Err("missing prefab node pose");
            };
            let Some(&crate::live_edit::PrefabSpawnPhysicsMeta {
                flags,
                half_extent,
                primitive_kind,
                is_mesh,
                color,
                ..
            }) = meta_by_new.get(&node.entity_id)
            else {
                for id in spawned.into_iter().rev() {
                    let _ = self.despawn_mesh_entity(id);
                }
                return Err("missing prefab node metadata");
            };
            let world_pos = [
                trs.translation[0] + offset[0],
                trs.translation[1] + offset[1],
                trs.translation[2] + offset[2],
            ];
            if !world_pos.iter().all(|v| v.is_finite()) {
                for id in spawned.into_iter().rev() {
                    let _ = self.despawn_mesh_entity(id);
                }
                return Err("non-finite prefab world position");
            }
            if is_mesh {
                let entry = SceneEntry {
                    entity_id: node.entity_id,
                    blake3: "0".repeat(64),
                    x: world_pos[0],
                    y: world_pos[1],
                    z: world_pos[2],
                    half_extent: 0.0,
                    flags,
                    r: color[0],
                    g: color[1],
                    b: color[2],
                    a: color[3],
                    qx: trs.rotation[0],
                    qy: trs.rotation[1],
                    qz: trs.rotation[2],
                    qw: trs.rotation[3],
                    sx: trs.scale[0],
                    sy: trs.scale[1],
                    sz: trs.scale[2],
                    parent_entity_id: 0,
                };
                if !self.spawn_mesh_entry(&entry) {
                    for id in spawned.into_iter().rev() {
                        let _ = self.despawn_mesh_entity(id);
                    }
                    return Err("failed to spawn prefab mesh node");
                }
            } else {
                let pose = [
                    world_pos[0],
                    world_pos[1],
                    world_pos[2],
                    trs.rotation[0],
                    trs.rotation[1],
                    trs.rotation[2],
                    trs.rotation[3],
                    trs.scale[0],
                    trs.scale[1],
                    trs.scale[2],
                ];
                if let Err(err) = self.spawn_created_node(
                    node.entity_id,
                    0,
                    pose,
                    flags,
                    half_extent,
                    primitive_kind,
                ) {
                    for id in spawned.into_iter().rev() {
                        let _ = self.despawn_mesh_entity(id);
                    }
                    return Err(err);
                }
                self.colors
                    .insert(node.entity_id, (color[0], color[1], color[2], color[3]));
            }
            spawned.push(node.entity_id);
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
                    for id in spawned.into_iter().rev() {
                        let _ = self.despawn_mesh_entity(id);
                    }
                    return Err(err);
                }
            }
        }
        self.publish_dirty = true;
        Ok(())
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
            let Some(handle) = self.entity_rows.remove(&entity_id) else {
                self.meshes.remove(pos);
                self.colors.remove(&entity_id);
                self.scales.remove(&entity_id);
                return false;
            };
            if self.world.curr.tombstone(handle).is_err() {
                self.entity_rows.insert(entity_id, handle);
                return false;
            }
            self.rigid_body_rows.remove(&handle.row_id);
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
            let Some(handle) = self.entity_rows.remove(&entity_id) else {
                return false;
            };
            if self.world.curr.tombstone(handle).is_err() {
                self.entity_rows.insert(entity_id, handle);
                return false;
            }
            self.rigid_body_rows.remove(&handle.row_id);
            // Detach any active grab referencing this box and shift higher indices down.
            for slot in 0..self.slot_count {
                if let Some(g) = self.grabs[slot] {
                    if g.index == pos {
                        self.release_grab(slot);
                    }
                }
            }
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
            if let Some(handle) = self.entity_rows.remove(&entity_id) {
                self.rigid_body_rows.remove(&handle.row_id);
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
        self.entity_rows.insert(entry.entity_id, handle);
        self.meshes.push(entry.entity_id);
        // Grow topo with new roots; do not wipe existing creative parents.
        self.ensure_topo_len();
        // x00eb: no pending_teleport — fresh rows rely on pack ABA (Prev←Curr).
        // Reparent/warp on an existing row still goes through `queue_teleport_row`.
        self.publish_dirty = true;
        true
    }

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
            self.entity_rows.insert(new_id, handle);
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
            if let Some(handle) = self.entity_rows.remove(&new_id) {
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
