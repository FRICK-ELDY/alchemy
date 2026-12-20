//! SceneStore role-based component projection into [`PhysicsWorld`] (`RigidBody` / `Collider` / `ObjectRoot` · s-770 / s-788).
//!
//! Guarantees:
//! - [`PhysicsWorld::sync_procedural_box_projection`] promotes eligible `RigidBody` (preferred)
//!   or `ObjectRoot` / `Collider`-role targets into [`CuboidBoxes`] via
//!   [`alchemy_shared_sim::ColliderAssetView`] without leaving dual Cuboids, and demotes targets
//!   tracked in `component_projected_boxes` when all valid colliders are detached or disabled.
//! - On component-authored / component-projected entities, [`alchemy_shared_sim::RigidBodyView`]
//!   is the sole authority for `ReadinessMask::DYNAMIC` and `inv_mass` (`1.0 / mass`); `Grabbable`
//!   controls grab eligibility only and never mutates `DYNAMIC` or `inv_mass`.
//!
//! Non-guarantees: rendering mesh material/shader selection, compound collider merging, or
//! client-side prediction.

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

    /// True when some Empty still needs Collider→Cuboid / body-root promote polling (s-728 / s-735 / s-788 / s-810).
    ///
    /// Transform-only Empties without a collider (e.g. Directional `Light` entity 20) and Empties
    /// under an **already projected** `RigidBody` or `ObjectRoot` are idle and must **not** keep
    /// `sync_procedural_box_projection` running on every tick; later `AttachComponent` edits still
    /// wake projection via `component_projection_rev`.
    pub fn has_pending_procedural_box_empties(
        &self,
        store: &alchemy_shared_sim::SceneStore,
    ) -> bool {
        for &eid in &self.empty_nodes {
            if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) || !store.is_live(eid) {
                continue;
            }
            if let Some(root) = alchemy_shared_sim::entity_enclosing_body_or_object_root(store, eid)
            {
                if self.component_projected_boxes.contains(&root) {
                    continue;
                }
                // Enclosing RigidBody / ObjectRoot scope exists but Cuboid not projected yet — keep polling.
                return true;
            }
            // Standalone Empty without enclosing RigidBody / ObjectRoot: only poll when a valid
            // collider is attached and awaiting Cuboid promotion (skips Light / QuadMesh Empties · s-810 / s-812).
            if alchemy_shared_sim::entity_collider_asset_view(store, eid).is_some_and(|view| {
                let half = view.uniform_half_extent();
                half.is_finite() && half > 0.0
            }) {
                return true;
            }
        }
        false
    }

    /// Promote empty transform nodes / refresh cuboid shape, grab, and `RigidBody` dynamics from SceneStore (s-715 / s-735 / s-770 / s-788).
    ///
    /// When an enabled `Collider`-role component appears under a live `RigidBody` (preferred) or
    /// `ObjectRoot` (fallback; or on the collider entity itself when neither exists), promote the
    /// target ([`alchemy_shared_sim::entity_collider_promote_target`]) into [`CuboidBoxes`] so
    /// physics and Grab move the same body root. Shape & size come from the first valid
    /// [`alchemy_shared_sim::ColliderAssetView`] in the target's **exclusive** scope
    /// ([`alchemy_shared_sim::entity_object_root_collider_view`]). Grab requires exclusive-scope
    /// (or Phase1 same-entity) `Grab` + valid `Collider` roles. `ReadinessMask::DYNAMIC` and
    /// `inv_mass` come **strictly** from [`alchemy_shared_sim::entity_rigid_body_view`] on the
    /// target (never from `Grabbable`). Losing all sized colliders that promote to this target
    /// demotes entities tracked in [`Self::component_projected_boxes`] back to empty.
    pub fn sync_procedural_box_projection(&mut self, store: &alchemy_shared_sim::SceneStore) {
        let mut ids: Vec<u32> = store.entity_ids().to_vec();
        ids.sort_unstable();

        // Pass 0 (s-773): Refresh the authoritative set of component-authored entities so
        // pre-promotion ObjectRoots, Material-only nodes, RigidBody nodes, and legacy Boxes that
        // gained components are all shielded from legacy `FLAGS` grab/dynamics pollution. Track
        // any entity that just left component authoring (all spatial authoring roles detached or
        // disabled) so legacy Manifest Boxes cleanly restore their `FLAGS`-driven parity.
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
        // (late RigidBody/ObjectRoot attach or detach must not leave dual Cuboids).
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
        // Mutated when a new promote lands so later colliders under the same body root
        // can refresh size/grab/dynamics in the same pass (s-735 / s-788).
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
            // s-735 / s-770 / s-788: Cuboid / Grab move target prefers nearest enclosing valid
            // RigidBody, else enclosing ObjectRoot, else collider owner. Collider view uses the
            // matching exclusive-scope BFS (same helper as client hit).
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
            let tape_collider = scope_collider.to_tape_collider_shape();
            let can_grab = alchemy_shared_sim::entity_component_grabbable(store, promote_eid);
            let rigid_body = alchemy_shared_sim::entity_rigid_body_view(store, promote_eid);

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
                self.world.curr.readiness[row] = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                self.world.curr.world_transforms[row].inv_mass = 0.0;
                let _ = self.apply_row_rigid_body_dynamics(promote_eid, rigid_body);
                // Ensure body root Cuboid is re-emitted on the wire even if the client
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
                    if row < self.world.curr.len()
                        && self.world.curr.colliders[row] != tape_collider
                    {
                        self.world.curr.colliders[row] = tape_collider;
                        self.world.curr.readiness[row] =
                            self.world.curr.readiness[row].without_bits(ReadinessMask::SLEEPING);
                    }
                }
                let _ = self.apply_row_rigid_body_dynamics(promote_eid, rigid_body);
                self.sync_wire_compat_grabbable_flag(promote_eid, can_grab);
                self.publish_dirty = true;
            }
        }

        // Pass 3 (s-773 / s-788): Deterministic, zero-alloc pass over sorted `ids` so
        // component-authored entities NOT driven by an active Collider projection (e.g. a legacy
        // Manifest Box that gained Material/ObjectRoot/RigidBody without a Collider component,
        // or an unpromoted ObjectRoot Empty) still derive `boxes.grabbable` from Grab+Collider
        // roles and `DYNAMIC` / `inv_mass` strictly from `RigidBody`.
        for &eid in &ids {
            if !self.component_authored_entities.contains(&eid)
                || !store.is_live(eid)
                || !self.entity_rows.contains_key(&eid)
                || valid_promote.contains(&eid)
            {
                continue;
            }
            let can_grab = alchemy_shared_sim::entity_component_grabbable(store, eid);
            let rigid_body = alchemy_shared_sim::entity_rigid_body_view(store, eid);
            if let Some(&idx) = box_index.get(&eid) {
                if self.boxes.grabbable[idx] != can_grab {
                    self.boxes.grabbable[idx] = can_grab;
                    self.publish_dirty = true;
                }
                if self.apply_row_rigid_body_dynamics(eid, rigid_body) {
                    self.publish_dirty = true;
                }
            }
            let before = self.scene_flags.get(&eid).copied().unwrap_or(0);
            self.sync_wire_compat_grabbable_flag(eid, can_grab);
            if self.scene_flags.get(&eid).copied().unwrap_or(0) != before {
                self.publish_dirty = true;
            }
        }

        // Pass 4 (s-773): If a legacy Manifest/CreateNode Box had its last spatial authoring
        // component detached/disabled (returning to a component-less legacy node), restore its
        // legacy `FLAGS`-driven grabability, dynamics, and `scene_flags` so host matches client parity.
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
                self.restore_legacy_box_grab_and_dynamics(eid, idx, legacy_can_grab);
            }
            let before = self.scene_flags.get(&eid).copied().unwrap_or(0);
            if before != legacy_flags {
                self.scene_flags.insert(eid, legacy_flags);
                self.publish_dirty = true;
            }
        }
    }

    /// Apply `ReadinessMask::DYNAMIC`, `inv_mass`, `gravity_scale`, and `linear_damping`
    /// strictly from [`alchemy_shared_sim::RigidBodyView`] (s-788 / s-789).
    ///
    /// Returns `true` when `readiness`, `inv_mass`, `gravity_scale`, or `linear_damping` changed.
    /// Clearing `DYNAMIC` resets `gravity_scale` / `linear_damping` to defaults, zeros residual
    /// `frame_delta_xyz`, and clears `SLEEPING` so switching `Dynamic -> Kinematic/Static` or
    /// detaching/disabling `RigidBody` freezes the body immediately without drift.
    /// Changing `gravity_scale` or `linear_damping` on a live `Dynamic` body also wakes
    /// `SLEEPING` so e.g. `GravityScale: 1.0 -> -1.0` lifts a resting body on the next tick.
    fn apply_row_rigid_body_dynamics(
        &mut self,
        eid: u32,
        rb: Option<alchemy_shared_sim::RigidBodyView>,
    ) -> bool {
        let Some(&handle) = self.entity_rows.get(&eid) else {
            return false;
        };
        let row = handle.row_id as usize;
        if row >= self.world.curr.len() {
            return false;
        }
        let default_gs = alchemy_shared_sim::RIGID_BODY_DEFAULT_GRAVITY_SCALE;
        let default_ld = alchemy_shared_sim::RIGID_BODY_DEFAULT_LINEAR_DAMPING;
        let (want_dynamic, want_inv_mass, want_gs, want_ld) = match rb {
            Some(view) if view.is_dynamic() => {
                let im = view.inv_mass();
                if im.is_finite() && im > 0.0 {
                    (true, im, view.gravity_scale, view.linear_damping)
                } else {
                    (false, 0.0, default_gs, default_ld)
                }
            }
            _ => (false, 0.0, default_gs, default_ld),
        };
        let cur_mask = self.world.curr.readiness[row];
        let was_dynamic = cur_mask.is_ready(ReadinessMask::DYNAMIC);
        let cur_inv_mass = self.world.curr.world_transforms[row].inv_mass;
        let cur_gs = self.world.curr.gravity_scale[row];
        let cur_ld = self.world.curr.linear_damping[row];
        let params_changed =
            cur_gs.to_bits() != want_gs.to_bits() || cur_ld.to_bits() != want_ld.to_bits();
        let next_mask = if want_dynamic {
            let mut m = cur_mask.with_bits(ReadinessMask::DYNAMIC);
            if !was_dynamic || params_changed {
                // Wake on static/kinematic -> dynamic transition or dynamics parameter edit
                // so new gravity/damping takes effect immediately.
                m = m.without_bits(ReadinessMask::SLEEPING);
            }
            m
        } else {
            cur_mask.without_bits(ReadinessMask::DYNAMIC | ReadinessMask::SLEEPING)
        };
        let changed = next_mask != cur_mask
            || cur_inv_mass.to_bits() != want_inv_mass.to_bits()
            || params_changed;
        self.world.curr.readiness[row] = next_mask;
        self.world.curr.world_transforms[row].inv_mass = want_inv_mass;
        self.world.curr.gravity_scale[row] = want_gs;
        self.world.curr.linear_damping[row] = want_ld;
        if want_dynamic {
            self.rigid_body_rows.insert(row as u32);
        } else {
            self.rigid_body_rows.remove(&(row as u32));
        }
        if !want_dynamic && was_dynamic {
            self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
        }
        changed
    }

    /// Legacy compatibility fallback (Pass 4 only): restore `FLAGS`-driven grab + dynamics when
    /// a component-less legacy Manifest/CreateNode Box loses its last spatial authoring component.
    fn restore_legacy_box_grab_and_dynamics(
        &mut self,
        eid: u32,
        idx: usize,
        legacy_can_grab: bool,
    ) {
        let mut changed = false;
        if self.boxes.grabbable[idx] != legacy_can_grab {
            self.boxes.grabbable[idx] = legacy_can_grab;
            changed = true;
        }
        if let Some(&handle) = self.entity_rows.get(&eid) {
            let row = handle.row_id as usize;
            self.rigid_body_rows.remove(&handle.row_id);
            if row < self.world.curr.len() {
                let want_inv_mass: f64 = if legacy_can_grab { 1.0 } else { 0.0 };
                let cur_mask = self.world.curr.readiness[row];
                let next_mask = if legacy_can_grab {
                    cur_mask
                        .with_bits(ReadinessMask::DYNAMIC)
                        .without_bits(ReadinessMask::SLEEPING)
                } else {
                    cur_mask.without_bits(ReadinessMask::DYNAMIC | ReadinessMask::SLEEPING)
                };
                let default_gs = alchemy_shared_sim::RIGID_BODY_DEFAULT_GRAVITY_SCALE;
                let default_ld = alchemy_shared_sim::RIGID_BODY_DEFAULT_LINEAR_DAMPING;
                if next_mask != cur_mask
                    || self.world.curr.world_transforms[row].inv_mass.to_bits()
                        != want_inv_mass.to_bits()
                    || self.world.curr.gravity_scale[row].to_bits() != default_gs.to_bits()
                    || self.world.curr.linear_damping[row].to_bits() != default_ld.to_bits()
                {
                    self.world.curr.readiness[row] = next_mask;
                    self.world.curr.world_transforms[row].inv_mass = want_inv_mass;
                    self.world.curr.gravity_scale[row] = default_gs;
                    self.world.curr.linear_damping[row] = default_ld;
                    if !legacy_can_grab {
                        self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
                    }
                    changed = true;
                }
            }
        }
        if changed {
            self.publish_dirty = true;
        }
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
            self.rigid_body_rows.remove(&handle.row_id);
            if row < self.world.curr.len() {
                self.world.curr.colliders[row] = ColliderShape::default();
                self.world.curr.readiness[row] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.world_transforms[row].inv_mass = 0.0;
                self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
                self.world.curr.gravity_scale[row] =
                    alchemy_shared_sim::RIGID_BODY_DEFAULT_GRAVITY_SCALE;
                self.world.curr.linear_damping[row] =
                    alchemy_shared_sim::RIGID_BODY_DEFAULT_LINEAR_DAMPING;
            }
        }
        self.empty_nodes.insert(entity_id);
        self.sync_wire_compat_grabbable_flag(entity_id, false);
        self.publish_dirty = true;
    }
}
