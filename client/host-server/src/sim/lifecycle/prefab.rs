//! Atomic Prefab subtree spawn on [`PhysicsWorld`].

use super::super::*;

impl PhysicsWorld {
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
        if self.wire_to_local.len().saturating_add(plan.nodes.len())
            > self.wire_to_local.max_entries()
        {
            return Err("wire_to_local capacity exceeded");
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
            self.can_bind_wire_entity(node.entity_id)?;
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
}
