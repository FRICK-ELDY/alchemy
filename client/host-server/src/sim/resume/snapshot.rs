//! SceneSnapshot materialization, live attribute sync, and parent bake during handover resume.

use super::super::*;

impl PhysicsWorld {
    /// Materialize physics rows for live `SceneStore` entities absent from Manifest `entries` (S12).
    pub(super) fn materialize_snapshot_only_entities(
        &mut self,
        store: &alchemy_shared_sim::SceneStore,
        sim_entities: &[SimEntity],
    ) -> Result<(), String> {
        let mut by_id: HashMap<u32, &SimEntity> = HashMap::with_capacity(sim_entities.len());
        for e in sim_entities {
            by_id.insert(e.id, e);
        }
        let mut ids: Vec<u32> = store
            .entity_ids()
            .iter()
            .copied()
            .filter(|&id| {
                id != 0
                    && !alchemy_protocol::scene_entry_is_user_root(id)
                    && store.is_live(id)
                    && !self.entity_rows.contains_key(&id)
                    && by_id.contains_key(&id)
            })
            .collect();
        ids.sort_unstable();

        for eid in ids {
            self.can_bind_wire_entity(eid)
                .map_err(|err| format!("wire_to_local reject for snapshot entity {eid}: {err}"))?;
            let e = by_id[&eid];
            let pos = [e.x, e.y, e.z];
            let rot = [e.qx, e.qy, e.qz, e.qw];
            let scale = if e.sx > 0.0 && e.sy > 0.0 && e.sz > 0.0 {
                [e.sx, e.sy, e.sz]
            } else {
                [1.0, 1.0, 1.0]
            };
            let flags = store.node_flags(eid);
            let color = store.node_color_rgba(eid).unwrap_or([0.85, 0.85, 0.9, 1.0]);
            let blake3 = store.node_blake3_hex(eid);
            let half_extent =
                alchemy_shared_sim::legacy_compat::legacy_node_half_extent(store, eid);

            let handle = if blake3.is_some() {
                let h = alloc_dynamic_sphere(
                    &mut self.world,
                    pos,
                    rot,
                    scale,
                    eid,
                    PHYS_BALL_RADIUS,
                    true,
                );
                self.meshes.push(eid);
                h
            } else if let Some(he) = half_extent {
                let can_grab =
                    alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(flags);
                let h = self.world.curr.alloc_row();
                let inv_mass = if can_grab { 1.0 } else { 0.0 };
                let xf = xf_at(pos, rot, scale, inv_mass);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                let is_sphere =
                    alchemy_shared_sim::legacy_compat::legacy_node_is_sphere_primitive(store, eid);
                self.world.curr.colliders[h.row_id as usize] = if is_sphere {
                    ColliderShape {
                        shape_type: ColliderShape::SPHERE,
                        extents: [he, he, he],
                        ..Default::default()
                    }
                } else {
                    ColliderShape::box_shape([he, he, he], [0.0, 0.0, 0.0])
                };
                let mut mask = ReadinessMask(
                    ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
                );
                if can_grab {
                    mask = mask.with_bits(ReadinessMask::DYNAMIC);
                }
                self.world.curr.readiness[h.row_id as usize] = mask;
                self.world.curr.owner_scope[h.row_id as usize] = eid;
                self.boxes.entity_ids.push(eid);
                self.boxes.grabbable.push(can_grab);
                self.boxes.half_extents.push(he);
                h
            } else if !alchemy_protocol::scene_entry_is_user_root(eid) {
                let h = self.world.curr.alloc_row();
                let xf = xf_at(pos, rot, scale, 0.0);
                let _ = self.world.curr.set_transform(h.row_id, xf);
                self.world.curr.colliders[h.row_id as usize] = ColliderShape::default();
                self.world.curr.readiness[h.row_id as usize] =
                    ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                self.world.curr.owner_scope[h.row_id as usize] = eid;
                self.empty_nodes.insert(eid);
                h
            } else {
                continue;
            };

            xpbd::sync_prev_capacity(&mut self.world);
            let row = handle.row_id as usize;
            if row < self.world.prev.len() {
                self.world.prev.world_transforms[row] = self.world.curr.world_transforms[row];
            }
            self.colors.insert(eid, color.into());
            self.scene_flags.insert(eid, flags);
            self.scales.insert(eid, scale);
            self.register_entity_row(eid, handle).map_err(|err| {
                format!("wire_to_local bind failed for snapshot entity {eid}: {err:?}")
            })?;
            self.ensure_topo_len();
            if row < self.local_transforms.len() {
                self.local_transforms[row] = self.world.curr.world_transforms[row];
            }
        }
        Ok(())
    }

    /// Sync live-edited `COLOR_RGBA`, `FLAGS`, and cuboid `grabbable` from `SceneStore`
    /// onto already-seeded canonical rows so handover does not revert live edits (S12).
    pub(super) fn apply_snapshot_node_attributes(
        &mut self,
        store: &alchemy_shared_sim::SceneStore,
    ) {
        for &eid in store.entity_ids() {
            if eid == 0
                || alchemy_protocol::scene_entry_is_user_root(eid)
                || !store.is_live(eid)
                || !self.entity_rows.contains_key(&eid)
            {
                continue;
            }
            if let Some(color) = store.node_color_rgba(eid) {
                self.colors.insert(eid, color.into());
            }
            // s-773: Component-authored / component-projected entities derive grab authority
            // strictly from Grabbable + Collider roles (even when `FLAGS` is unset / 0).
            // Preserve non-grab bits (notably SCENE_FLAG_LOCKED) and enforce component-driven
            // `boxes.grabbable` so legacy Manifest `SCENE_FLAG_GRABBABLE` never leaks across
            // Handover resume.
            if self.component_projected_boxes.contains(&eid)
                || self.component_authored_entities.contains(&eid)
                || alchemy_shared_sim::entity_has_component_authoring_role(store, eid)
            {
                let node_flags = store.node_flags(eid);
                let can_grab = alchemy_shared_sim::entity_component_grabbable(store, eid);
                if let Some(box_idx) = self.boxes.entity_ids.iter().position(|&id| id == eid) {
                    self.boxes.grabbable[box_idx] = can_grab;
                }
                let compat_flags =
                    alchemy_shared_sim::legacy_compat::wire_flags_with_grabbable_compat(
                        node_flags, can_grab,
                    );
                self.scene_flags.insert(eid, compat_flags);
            } else if let Some(alchemy_shared_sim::PropValue::U32(flags)) =
                store.property(eid, alchemy_protocol::edit_field_id::FLAGS)
            {
                // Legacy component-less Manifest/primitive node: update `scene_flags` +
                // cuboid `boxes.grabbable` only; do not alter `inv_mass` or `ReadinessMask`
                // (which Planned `SimState` restores authoritatively).
                self.scene_flags.insert(eid, *flags);
                let can_grab =
                    alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(*flags);
                if let Some(box_idx) = self.boxes.entity_ids.iter().position(|&id| id == eid) {
                    self.boxes.grabbable[box_idx] = can_grab;
                }
            }
        }
    }

    /// Immediately bake live parent links (including un-parenting to root `0`) from
    /// `SceneStore` into `self.topo` and refresh `local_transforms` (S12).
    ///
    /// Baking directly instead of queueing on `frame_bridge.pending_parents` ensures an
    /// invalid first-tick `EditReparent` cannot cause `abandon_live_pending()` to discard
    /// handover-restored hierarchy links.
    pub(super) fn bake_snapshot_parents(&mut self, store: &alchemy_shared_sim::SceneStore) {
        self.ensure_topo_len();
        let sheet_len = self.world.curr.len();
        let mut parents = self.topo.parent_of.clone();
        if parents.len() < sheet_len {
            parents.resize(sheet_len, u32::MAX);
        }
        let mut ids: Vec<u32> = store.entity_ids().to_vec();
        ids.sort_unstable();
        for eid in ids {
            if !store.is_live(eid) {
                continue;
            }
            let Some(&handle) = self.entity_rows.get(&eid) else {
                continue;
            };
            let idx = handle.row_id as usize;
            if idx >= parents.len() {
                continue;
            }
            let target_parent_row = store
                .parent(eid)
                .and_then(|p| self.entity_rows.get(&p).map(|h| h.row_id))
                .unwrap_or(u32::MAX);
            parents[idx] = target_parent_row;
        }
        match FlatTopology::from_parents(parents) {
            Ok(topo) => {
                self.topo = topo;
                self.refresh_locals_preserve_world();
            }
            Err(err) => {
                log::warn!(
                    "handover snapshot parent topo bake failed: {err:?}; keeping prior topo"
                );
            }
        }
    }
}
