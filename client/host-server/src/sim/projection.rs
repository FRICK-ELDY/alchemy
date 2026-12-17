//! SceneStore component projection into [`PhysicsWorld`] (procedural Box / ObjectRoot promotion).
//!
//! Guarantees: [`PhysicsWorld::sync_procedural_box_projection`] promotes eligible
//! ObjectRoot / BoxCollider targets into [`CuboidBoxes`] without leaving dual Cuboids,
//! and demotes targets tracked in `component_projected_boxes` when colliders are detached.
//! Non-guarantees: rendering mesh material/shader selection or client-side prediction.

use super::*;

impl PhysicsWorld {
    /// Sorted entity IDs of live Empty nodes (used for deterministic `RenderFrame` emission; S13).
    pub fn empty_node_entity_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.empty_nodes.iter().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// True when any Empty node is registered (cheap gate before store-backed pending poll).
    #[inline]
    pub fn has_empty_nodes(&self) -> bool {
        !self.empty_nodes.is_empty()
    }

    /// True when some Empty still needs Collider→Cuboid / ObjectRoot promote polling (s-728 / s-735).
    ///
    /// Empties under an **already projected** ObjectRoot are idle (transform-only / asset
    /// slots) and must **not** keep `sync_procedural_box_projection` on every tick.
    pub fn has_pending_procedural_box_empties(
        &self,
        store: &alchemy_shared_sim::SceneStore,
    ) -> bool {
        for &eid in &self.empty_nodes {
            if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) || !store.is_live(eid) {
                continue;
            }
            if let Some(root) = alchemy_shared_sim::entity_enclosing_object_root(store, eid) {
                if self.component_projected_boxes.contains(&root) {
                    continue;
                }
                // ObjectRoot scope exists but Cuboid not projected yet — keep polling.
                return true;
            }
            // Phase1 (no ObjectRoot): any Empty may still receive Attach → promote.
            return true;
        }
        false
    }

    /// Promote empty transform nodes / refresh cuboid grab+size from SceneStore components (s-715 / s-735).
    ///
    /// When an enabled `BoxCollider` appears under a live ObjectRoot (or on the collider
    /// entity itself when no ObjectRoot), promote the **ObjectRoot / promote target** into
    /// [`CuboidBoxes`] so Grab moves the whole object. Size comes from the first sized
    /// BoxCollider in the ObjectRoot **exclusive** scope
    /// ([`alchemy_shared_sim::entity_object_root_collider_half_extent`]; nested child
    /// ObjectRoots are cut). Grab requires exclusive-scope (or Phase1 same-entity)
    /// `Grabbable` + `BoxCollider`. Losing all sized colliders that promote to this
    /// target demotes entities tracked in [`Self::component_projected_boxes`] back to empty.
    pub fn sync_procedural_box_projection(&mut self, store: &alchemy_shared_sim::SceneStore) {
        let mut ids: Vec<u32> = store.entity_ids().to_vec();
        ids.sort_unstable();

        // Pass 1: demote before index-based updates so remove() cannot stale a map.
        // Keep a projected eid only while some sized BoxCollider still promotes to it
        // (late ObjectRoot attach / ObjectRoot detach must not leave dual Cuboids).
        let mut valid_promote: HashSet<u32> = HashSet::new();
        for &eid in &ids {
            if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) || !store.is_live(eid) {
                continue;
            }
            if !alchemy_shared_sim::entity_has_enabled_kind(
                store,
                eid,
                alchemy_shared_sim::ComponentKind::BoxCollider,
            ) {
                continue;
            }
            let Some(half_extents) =
                alchemy_shared_sim::entity_procedural_box_half_extents(store, eid)
            else {
                continue;
            };
            let he = alchemy_shared_sim::uniform_half_extent(half_extents);
            if !(he.is_finite() && he > 0.0) {
                continue;
            }
            valid_promote.insert(alchemy_shared_sim::entity_procedural_box_promote_target(
                store, eid,
            ));
        }
        let mut demote: Vec<u32> = Vec::new();
        for &eid in &ids {
            if !self.component_projected_boxes.contains(&eid) {
                continue;
            }
            if !valid_promote.contains(&eid) {
                demote.push(eid);
            }
        }
        for eid in demote {
            self.demote_component_projected_box(eid);
        }

        // Pass 2: promote / refresh with a fresh index after demotions.
        // Mutated when a new promote lands so later colliders under the same
        // ObjectRoot can refresh size/grab in the same pass (s-735).
        let mut box_index: HashMap<u32, usize> = self
            .boxes
            .entity_ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        for eid in ids {
            if eid == 0
                || alchemy_protocol::scene_entry_is_user_root(eid)
                || !store.is_live(eid)
                || !self.entity_rows.contains_key(&eid)
            {
                // Collider owner must be physics-mapped; promote target is checked below.
                continue;
            }
            if self.meshes.contains(&eid) {
                // Collider owner that is already a mesh asset cannot drive promote.
                continue;
            }
            let has_collider = alchemy_shared_sim::entity_has_enabled_kind(
                store,
                eid,
                alchemy_shared_sim::ComponentKind::BoxCollider,
            );
            if !has_collider {
                continue;
            }
            // Collider owner must itself have a readable Size (gate before promote).
            let Some(owner_half) =
                alchemy_shared_sim::entity_procedural_box_half_extents(store, eid)
            else {
                continue;
            };
            let owner_he = alchemy_shared_sim::uniform_half_extent(owner_half);
            if !(owner_he.is_finite() && owner_he > 0.0) {
                continue;
            }
            // s-735: Cuboid / Grab move target is ObjectRoot when present.
            // Cuboid Size uses exclusive-scope BFS (same helper as client hit).
            let promote_eid = alchemy_shared_sim::entity_procedural_box_promote_target(store, eid);
            if !store.is_live(promote_eid)
                || !self.entity_rows.contains_key(&promote_eid)
                || self.meshes.contains(&promote_eid)
            {
                continue;
            }
            let Some(he) =
                alchemy_shared_sim::entity_object_root_collider_half_extent(store, promote_eid)
            else {
                continue;
            };
            let can_grab = alchemy_shared_sim::entity_component_grabbable(store, promote_eid);

            if self.empty_nodes.contains(&promote_eid) {
                let Some(&handle) = self.entity_rows.get(&promote_eid) else {
                    continue;
                };
                let row = handle.row_id as usize;
                if row >= self.world.curr.len() {
                    continue;
                }
                self.empty_nodes.remove(&promote_eid);
                self.world.curr.colliders[row] = ColliderShape {
                    shape_type: ColliderShape::BOX,
                    extents: [he, he, he],
                };
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if can_grab {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                    self.world.curr.world_transforms[row].inv_mass = 1.0;
                } else {
                    self.world.curr.world_transforms[row].inv_mass = 0.0;
                }
                self.world.curr.readiness[row] = mask;
                // Ensure ObjectRoot Cuboid is re-emitted on the wire even if the client
                // missed the earlier Empty upsert (s-736 Grab needs move-target Frame pose).
                self.world.curr.mark_dirty(handle.row_id);
                let new_idx = self.boxes.entity_ids.len();
                self.boxes.entity_ids.push(promote_eid);
                self.boxes.grabbable.push(can_grab);
                self.boxes.half_extents.push(he);
                self.component_projected_boxes.insert(promote_eid);
                box_index.insert(promote_eid, new_idx);
                self.write_component_grab_flags(promote_eid, can_grab);
                self.publish_dirty = true;
                continue;
            }

            if let Some(&idx) = box_index.get(&promote_eid) {
                self.boxes.half_extents[idx] = he;
                self.boxes.grabbable[idx] = can_grab;
                if let Some(&handle) = self.entity_rows.get(&promote_eid) {
                    let row = handle.row_id as usize;
                    if row < self.world.curr.len() {
                        self.world.curr.colliders[row].extents = [he, he, he];
                        if can_grab {
                            self.world.curr.readiness[row] =
                                self.world.curr.readiness[row].with_bits(ReadinessMask::DYNAMIC);
                            if self.world.curr.world_transforms[row].inv_mass <= 0.0 {
                                self.world.curr.world_transforms[row].inv_mass = 1.0;
                            }
                        } else {
                            self.world.curr.readiness[row] =
                                self.world.curr.readiness[row].without_bits(ReadinessMask::DYNAMIC);
                            self.world.curr.world_transforms[row].inv_mass = 0.0;
                        }
                    }
                }
                self.write_component_grab_flags(promote_eid, can_grab);
                self.publish_dirty = true;
            }
        }
    }

    fn write_component_grab_flags(&mut self, eid: u32, can_grab: bool) {
        let mut flags = self.scene_flags.get(&eid).copied().unwrap_or(0);
        if can_grab {
            flags |= alchemy_protocol::SCENE_FLAG_GRABBABLE;
        } else {
            flags &= !alchemy_protocol::SCENE_FLAG_GRABBABLE;
        }
        self.scene_flags.insert(eid, flags);
    }

    /// Undo empty→box promote when no sized BoxCollider still promotes to this eid (s-715 / s-735).
    fn demote_component_projected_box(&mut self, entity_id: u32) {
        if !self.component_projected_boxes.remove(&entity_id) {
            return;
        }
        let Some(pos) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) else {
            return;
        };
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
        for slot_grab in &mut self.grabs {
            if let Some(g) = slot_grab.as_mut() {
                if g.index > pos {
                    g.index -= 1;
                }
            }
        }
        if let Some(&handle) = self.entity_rows.get(&entity_id) {
            let row = handle.row_id as usize;
            if row < self.world.curr.len() {
                self.world.curr.colliders[row] = ColliderShape::default();
                self.world.curr.readiness[row] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.world_transforms[row].inv_mass = 0.0;
            }
        }
        self.empty_nodes.insert(entity_id);
        let mut flags = self.scene_flags.get(&entity_id).copied().unwrap_or(0);
        flags &= !alchemy_protocol::SCENE_FLAG_GRABBABLE;
        self.scene_flags.insert(entity_id, flags);
        self.publish_dirty = true;
    }
}
