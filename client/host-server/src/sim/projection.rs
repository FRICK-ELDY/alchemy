//! SceneStore role-based component projection into [`PhysicsWorld`] (Collider / ObjectRoot promotion · s-770).
//!
//! Guarantees: [`PhysicsWorld::sync_procedural_box_projection`] promotes eligible
//! ObjectRoot / `Collider`-role targets into [`CuboidBoxes`] via [`alchemy_shared_sim::ColliderAssetView`]
//! without leaving dual Cuboids, and demotes targets tracked in `component_projected_boxes`
//! when all valid colliders are detached or disabled.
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

    /// Promote empty transform nodes / refresh cuboid grab+size from SceneStore component roles (s-715 / s-735 / s-770).
    ///
    /// When an enabled `Collider`-role component appears under a live `ObjectRoot` (or on the
    /// collider entity itself when no `ObjectRoot`), promote the target
    /// ([`alchemy_shared_sim::entity_collider_promote_target`]) into [`CuboidBoxes`] so Grab moves
    /// the whole object. Shape & size come from the first valid [`alchemy_shared_sim::ColliderAssetView`]
    /// in the ObjectRoot **exclusive** scope ([`alchemy_shared_sim::entity_object_root_collider_view`];
    /// nested child ObjectRoots are cut). Grab requires exclusive-scope (or Phase1 same-entity)
    /// `Grab` + valid `Collider` roles. Losing all sized colliders that promote to this
    /// target demotes entities tracked in [`Self::component_projected_boxes`] back to empty.
    pub fn sync_procedural_box_projection(&mut self, store: &alchemy_shared_sim::SceneStore) {
        let mut ids: Vec<u32> = store.entity_ids().to_vec();
        ids.sort_unstable();

        // Pass 0 (s-773): Refresh the authoritative set of component-authored entities so
        // pre-promotion ObjectRoots, Material-only nodes, and legacy Boxes that gained
        // components are all shielded from legacy `FLAGS` grab pollution. Track any entity
        // that just left component authoring (all spatial authoring roles detached/disabled)
        // so legacy Manifest Boxes cleanly restore their `FLAGS`-driven grab parity with client.
        self.component_authored_entities
            .retain(|&eid| store.is_live(eid));
        let mut left_component_authoring: Vec<u32> = Vec::new();
        for &eid in &ids {
            if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) || !store.is_live(eid) {
                continue;
            }
            if alchemy_shared_sim::entity_has_component_authoring_role(store, eid) {
                self.component_authored_entities.insert(eid);
            } else if self.component_authored_entities.remove(&eid) {
                left_component_authoring.push(eid);
            }
        }

        // Pass 1: demote before index-based updates so remove() cannot stale a map.
        // Keep a projected eid only while some sized Collider-role component still promotes to it
        // (late ObjectRoot attach / ObjectRoot detach must not leave dual Cuboids).
        let mut valid_promote: HashSet<u32> = HashSet::new();
        for &eid in &ids {
            if eid == 0
                || alchemy_protocol::scene_entry_is_user_root(eid)
                || !store.is_live(eid)
                || !self.entity_rows.contains_key(&eid)
                || self.meshes.contains(&eid)
            {
                continue;
            }
            let Some(collider) = alchemy_shared_sim::entity_collider_asset_view(store, eid) else {
                continue;
            };
            let he = collider.uniform_half_extent();
            if !(he.is_finite() && he > 0.0) {
                continue;
            }
            let promote_eid = alchemy_shared_sim::entity_collider_promote_target(store, eid);
            if !store.is_live(promote_eid)
                || !self.entity_rows.contains_key(&promote_eid)
                || self.meshes.contains(&promote_eid)
            {
                continue;
            }
            valid_promote.insert(promote_eid);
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
        for &eid in &ids {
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
            // Collider owner must itself have a readable Collider-role view (gate before promote).
            let Some(owner_collider) = alchemy_shared_sim::entity_collider_asset_view(store, eid)
            else {
                continue;
            };
            let owner_he = owner_collider.uniform_half_extent();
            if !(owner_he.is_finite() && owner_he > 0.0) {
                continue;
            }
            // s-735 / s-770: Cuboid / Grab move target is ObjectRoot when present.
            // Collider view uses exclusive-scope BFS (same helper as client hit).
            let promote_eid = alchemy_shared_sim::entity_collider_promote_target(store, eid);
            if !store.is_live(promote_eid)
                || !self.entity_rows.contains_key(&promote_eid)
                || self.meshes.contains(&promote_eid)
            {
                continue;
            }
            let Some(scope_collider) =
                alchemy_shared_sim::entity_object_root_collider_view(store, promote_eid)
            else {
                continue;
            };
            let he = scope_collider.uniform_half_extent();
            let tape_collider = scope_collider.to_uniform_tape_collider_shape();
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
                self.world.curr.colliders[row] = tape_collider;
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
                self.sync_wire_compat_grabbable_flag(promote_eid, can_grab);
                self.publish_dirty = true;
                continue;
            }

            if let Some(&idx) = box_index.get(&promote_eid) {
                self.boxes.half_extents[idx] = he;
                self.boxes.grabbable[idx] = can_grab;
                if let Some(&handle) = self.entity_rows.get(&promote_eid) {
                    let row = handle.row_id as usize;
                    if row < self.world.curr.len() {
                        self.world.curr.colliders[row] = tape_collider;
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
                self.sync_wire_compat_grabbable_flag(promote_eid, can_grab);
                self.publish_dirty = true;
            }
        }

        // Pass 3 (s-773): Deterministic, zero-alloc pass over sorted `ids` so component-authored
        // entities NOT driven by an active Collider projection (e.g. a legacy Manifest Box that
        // gained Material/ObjectRoot without Grabbable+Collider, or an unpromoted ObjectRoot Empty)
        // still derive `boxes.grabbable` and compat `scene_flags` strictly from component roles.
        for &eid in &ids {
            if !self.component_authored_entities.contains(&eid)
                || !store.is_live(eid)
                || !self.entity_rows.contains_key(&eid)
                || valid_promote.contains(&eid)
            {
                continue;
            }
            let can_grab = alchemy_shared_sim::entity_component_grabbable(store, eid);
            if let Some(&idx) = box_index.get(&eid) {
                self.set_box_grab_dynamic(eid, idx, can_grab);
            }
            let before = self.scene_flags.get(&eid).copied().unwrap_or(0);
            self.sync_wire_compat_grabbable_flag(eid, can_grab);
            if self.scene_flags.get(&eid).copied().unwrap_or(0) != before {
                self.publish_dirty = true;
            }
        }

        // Pass 4 (s-773): If a legacy Manifest/CreateNode Box had its last spatial authoring
        // component detached/disabled (returning to a component-less legacy node), restore its
        // legacy `FLAGS`-driven grabability and `scene_flags` so host matches client parity.
        for eid in left_component_authoring {
            if self.component_projected_boxes.contains(&eid)
                || !store.is_live(eid)
                || !self.entity_rows.contains_key(&eid)
            {
                continue;
            }
            let legacy_flags = store.node_flags(eid);
            let legacy_can_grab =
                alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(legacy_flags);
            if let Some(&idx) = box_index.get(&eid) {
                self.set_box_grab_dynamic(eid, idx, legacy_can_grab);
            }
            let before = self.scene_flags.get(&eid).copied().unwrap_or(0);
            if before != legacy_flags {
                self.scene_flags.insert(eid, legacy_flags);
                self.publish_dirty = true;
            }
        }
    }

    fn set_box_grab_dynamic(&mut self, eid: u32, idx: usize, can_grab: bool) {
        if self.boxes.grabbable[idx] == can_grab {
            return;
        }
        self.boxes.grabbable[idx] = can_grab;
        if let Some(&handle) = self.entity_rows.get(&eid) {
            let row = handle.row_id as usize;
            if row < self.world.curr.len() {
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
        self.publish_dirty = true;
    }

    /// Wire-output compatibility adapter (s-773): mirror component-canonical `can_grab` onto
    /// `self.scene_flags` (consumed by `sim/lifecycle.rs` Trash backup and Duplicate clones for
    /// `SceneEntry.flags` wire compatibility; canonical Save / Manifest patches read
    /// `LiveEditLedger::flags_of` on `SceneStore`) via
    /// [`alchemy_shared_sim::legacy_compat::wire_flags_with_grabbable_compat`], preserving
    /// `SCENE_FLAG_LOCKED` and never driving physics/Grab input on component entities.
    fn sync_wire_compat_grabbable_flag(&mut self, eid: u32, can_grab: bool) {
        let existing = self.scene_flags.get(&eid).copied().unwrap_or(0);
        let compat =
            alchemy_shared_sim::legacy_compat::wire_flags_with_grabbable_compat(existing, can_grab);
        self.scene_flags.insert(eid, compat);
    }

    /// Undo empty→box promote when no sized `Collider`-role component still promotes to this eid (s-715 / s-735 / s-770).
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
        self.sync_wire_compat_grabbable_flag(entity_id, false);
        self.publish_dirty = true;
    }
}
