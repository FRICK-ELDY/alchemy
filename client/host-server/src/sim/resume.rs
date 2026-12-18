//! Sim state export / resume (`sim_state` import).

use super::*;

impl PhysicsWorld {
    /// Export quantum-free sheet state for `…/sim_state` (x00b0). `drot` is always 0.
    pub fn export_sim_state(
        &self,
        room_id: &str,
        host_generation: u64,
        scene_rev: u64,
        sim_tick: u64,
        net_tick: u64,
    ) -> SimState {
        let mut holder_by_entity = HashMap::<u32, u32>::new();
        for slot in 0..self.slot_count {
            if let Some(ag) = self.grabs[slot] {
                let eid = self.boxes.entity_ids[ag.index];
                holder_by_entity.insert(eid, entity_holder_from_slot(slot as u8));
            }
        }
        let mut entities = Vec::with_capacity(self.entity_rows.len());
        let mut ids: Vec<u32> = self.entity_rows.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(handle) = self.entity_rows.get(&id) else {
                continue;
            };
            let idx = handle.row_id as usize;
            let xf = &self.world.curr.world_transforms[idx];
            // Low 32 bits of sheet readiness (TOMBSTONE=1<<63 is not on the wire).
            // Non-zero → restored on import; `0` → keep Manifest/cold mask (crash snapshot).
            let flags = (self.world.curr.readiness[idx].0 & 0xffff_ffff) as u32;
            entities.push(SimEntity {
                id,
                x: xf.position[0],
                y: xf.position[1],
                z: xf.position[2],
                qx: xf.rotation[0],
                qy: xf.rotation[1],
                qz: xf.rotation[2],
                qw: xf.rotation[3],
                dx: xf.frame_delta_xyz[0],
                dy: xf.frame_delta_xyz[1],
                dz: xf.frame_delta_xyz[2],
                drot_x: 0.0,
                drot_y: 0.0,
                drot_z: 0.0,
                holder: holder_by_entity
                    .get(&id)
                    .copied()
                    .unwrap_or(ENTITY_HOLDER_NONE),
                flags,
                sx: xf.scale[0],
                sy: xf.scale[1],
                sz: xf.scale[2],
            });
        }
        SimState {
            protocol_pin: PROTOCOL_PIN.into(),
            room_id: room_id.into(),
            host_generation,
            scene_rev,
            sim_tick,
            net_tick,
            entities,
            host_sig: Vec::new(),
            scene_snapshot: None,
            dual_ast_states: Vec::new(),
        }
    }

    /// Resume from a quarantined [`SimState`] after Manifest topology seed (x00b0 / S12).
    ///
    /// Excludes canonical entries already trashed in `state.scene_snapshot`, materializes
    /// any session-duplicated entities absent from `entries`, syncs live-edited node
    /// attributes (`COLOR_RGBA` / `FLAGS` / `grabbable`), clears seed `frame_delta`,
    /// then applies poses/scales/deltas/`flags`→readiness, grabs, and parent topology.
    ///
    /// [`SimStateImportKind::Planned`] rejects all-zero `flags` (crash sentinel) so
    /// trajectory DoD cannot silently keep cold readiness.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_sim_state_with_backend(
        entries: &[SceneEntry],
        loco_mode: LocoMode,
        move_speed: f32,
        backend: SimBackendKind,
        state: &SimState,
        import: crate::sim_state::SimStateImportKind,
    ) -> Result<Self, String> {
        Self::from_sim_state_with_backend_and_fallback_store(
            entries, loco_mode, move_speed, backend, state, import, None,
        )
    }

    /// Like [`Self::from_sim_state_with_backend`], but falls back to `fallback_store`
    /// (typically canonical `room_scene.components` seeded at boot · s-808) when
    /// `state.scene_snapshot` is absent (e.g. `CrashPromote` pose-only recovery).
    pub fn from_sim_state_with_backend_and_fallback_store(
        entries: &[SceneEntry],
        loco_mode: LocoMode,
        move_speed: f32,
        backend: SimBackendKind,
        state: &SimState,
        import: crate::sim_state::SimStateImportKind,
        fallback_store: Option<&alchemy_shared_sim::SceneStore>,
    ) -> Result<Self, String> {
        crate::sim_state::quarantine_sim_state(state, import).map_err(|e| e.to_string())?;
        let snapshot_store = state
            .scene_snapshot
            .as_ref()
            .map(|p| alchemy_shared_sim::RoomSnapshot::from_proto(p).to_scene_store());
        // S12: omit canonical entries already trashed in `scene_snapshot` so handover never
        // resurrects logically despawned entities in physics.
        let filtered_entries: Vec<SceneEntry>;
        let seed_entries: &[SceneEntry] = if let Some(ref store) = snapshot_store {
            filtered_entries = entries
                .iter()
                .filter(|e| {
                    alchemy_protocol::scene_entry_is_user_root(e.entity_id)
                        || !store.is_trashed(e.entity_id)
                })
                .cloned()
                .collect();
            &filtered_entries
        } else {
            entries
        };
        let mut host =
            Self::from_entries_with_backend(seed_entries, loco_mode, move_speed, backend)?;
        // S12 / s-773 / s-808: materialize live entities carried in `scene_snapshot` that are
        // absent from canonical Manifest entries (e.g., unsaved in-room Duplicate clones),
        // project component-authored Collider / Grab / ObjectRoot / RigidBody hierarchies into
        // physics, and sync live-edited attributes before applying SimState poses, grabs, and
        // readiness. When `scene_snapshot` is absent (pose-only CrashPromote), project
        // `fallback_store` so canonical procedural boxes (e.g. DemoScene) exist before Grab restore.
        if let Some(ref store) = snapshot_store {
            host.materialize_snapshot_only_entities(store, &state.entities)?;
            if host.mvcc.is_some() && host.world.curr.len() > ENTITIES_PER_PAGE {
                return Err(format!(
                    "mvcc_xpbd requires sheet len ≤ {ENTITIES_PER_PAGE} after snapshot materialize, got {}",
                    host.world.curr.len()
                ));
            }
            host.sync_procedural_box_projection(store);
            host.apply_snapshot_node_attributes(store);
        } else if let Some(store) = fallback_store {
            host.sync_procedural_box_projection(store);
            host.apply_snapshot_node_attributes(store);
        }
        // Clear seed deltas before applying exported SimState (authoritative resume).
        for i in 0..host.world.curr.len() {
            host.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
            if i < host.world.prev.len() {
                host.world.prev.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
            }
        }
        host.apply_sim_state_entities(state, import)?;
        if let Some(ref store) = snapshot_store {
            host.bake_snapshot_parents(store);
        }
        if host.arena.slot_count() < host.world.curr.len() {
            *host.arena = SimArena::with_slots(host.world.curr.len());
        }
        seed_arena_from_sheet(&mut host.arena, &host.world.curr);
        publish_arena_then_rotate(
            &mut host.arena,
            &host.snapshots,
            host.world.prev.clone(),
            host.world.curr.clone(),
        );
        host.publishes = host.publishes.saturating_add(1);
        host.publish_dirty = true;
        Ok(host)
    }

    /// Materialize physics rows for live `SceneStore` entities absent from Manifest `entries` (S12).
    fn materialize_snapshot_only_entities(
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
                    }
                } else {
                    ColliderShape {
                        shape_type: ColliderShape::BOX,
                        extents: [he, he, he],
                    }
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
            self.entity_rows.insert(eid, handle);
            self.ensure_topo_len();
            if row < self.local_transforms.len() {
                self.local_transforms[row] = self.world.curr.world_transforms[row];
            }
        }
        Ok(())
    }

    /// Sync live-edited `COLOR_RGBA`, `FLAGS`, and cuboid `grabbable` from `SceneStore`
    /// onto already-seeded canonical rows so handover does not revert live edits (S12).
    fn apply_snapshot_node_attributes(&mut self, store: &alchemy_shared_sim::SceneStore) {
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
    fn bake_snapshot_parents(&mut self, store: &alchemy_shared_sim::SceneStore) {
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

    pub(super) fn apply_sim_state_entities(
        &mut self,
        state: &SimState,
        import: crate::sim_state::SimStateImportKind,
    ) -> Result<(), String> {
        let restore_readiness = import == crate::sim_state::SimStateImportKind::Planned;
        for e in &state.entities {
            let Some(handle) = self.entity_rows.get(&e.id).copied() else {
                continue;
            };
            let idx = handle.row_id as usize;
            let scale = if e.sx > 0.0 && e.sy > 0.0 && e.sz > 0.0 {
                [e.sx, e.sy, e.sz]
            } else {
                self.world.curr.world_transforms[idx].scale
            };
            self.scales.insert(e.id, scale);
            let inv_mass = self.world.curr.world_transforms[idx].inv_mass;
            let xf = WorldTransformf64 {
                position: [e.x, e.y, e.z],
                inv_mass,
                rotation: [e.qx, e.qy, e.qz, e.qw],
                scale,
                frame_delta_xyz: [e.dx, e.dy, e.dz],
                flags: 0,
                _pad0: 0,
                _pad1: [0; 4],
            };
            if !xf.is_finite() {
                return Err(format!(
                    "sim_state entity {} not finite after assemble",
                    e.id
                ));
            }
            let _ = self.world.curr.set_transform(handle.row_id, xf);
            // Planned: restore low-32 readiness (GRABBED re-applied below).
            // s-788: On component-authored / component-projected entities, keep `DYNAMIC`
            // consistent with the `RigidBody`-derived `inv_mass` so stale wire flags cannot
            // diverge from the authoritative `SceneSnapshot` `RigidBody` component.
            // CrashPoseOnly: keep Manifest/cold/projected readiness even if wire flags are non-zero.
            if restore_readiness {
                let mut mask = ReadinessMask(u64::from(e.flags));
                mask = mask.without_bits(ReadinessMask::GRABBED);
                if self.component_projected_boxes.contains(&e.id)
                    || self.component_authored_entities.contains(&e.id)
                {
                    if inv_mass.is_finite() && inv_mass > 0.0 {
                        mask = mask.with_bits(ReadinessMask::DYNAMIC);
                    } else {
                        mask = mask.without_bits(ReadinessMask::DYNAMIC | ReadinessMask::SLEEPING);
                    }
                }
                self.world.curr.readiness[idx] = mask;
                if idx < self.world.prev.len() {
                    self.world.prev.readiness[idx] = mask;
                }
            }
            if idx < self.world.prev.len() {
                // Verlet prev ≈ curr − delta (epoch path restores via apply_frame_delta_to_prev).
                let mut prev = xf;
                prev.position = [
                    e.x - f64::from(e.dx),
                    e.y - f64::from(e.dy),
                    e.z - f64::from(e.dz),
                ];
                self.world.prev.world_transforms[idx] = prev;
            }
        }
        // Clear grabs then restore from holder (first holder wins on conflict).
        for slot in 0..self.slot_count {
            if self.grabs[slot].is_some() {
                self.release_grab(slot);
            }
        }
        // Drop any residual GRABBED from wire flags before holder restore.
        for e in &state.entities {
            if e.holder == ENTITY_HOLDER_NONE {
                self.set_grabbed_bit(e.id, false);
            }
        }
        for e in &state.entities {
            let Some(slot) = entity_holder_slot(e.holder) else {
                continue;
            };
            let slot = slot as usize;
            if slot >= self.slot_count || self.grabs[slot].is_some() {
                self.set_grabbed_bit(e.id, false);
                continue;
            }
            let Some(box_index) = self.boxes.entity_ids.iter().position(|&id| id == e.id) else {
                self.set_grabbed_bit(e.id, false);
                continue;
            };
            if !self
                .boxes
                .grabbable
                .get(box_index)
                .copied()
                .unwrap_or(false)
            {
                self.set_grabbed_bit(e.id, false);
                continue;
            }
            let (ux, uy, uz) = self.user_root_translation(slot);
            let (bx, by, bz) = (e.x as f32, e.y as f32, e.z as f32);
            let (ox, oy, oz) = crate::finite::clamp_hold_offset(bx - ux, by - uy, bz - uz);
            let holder_id = Self::user_root_entity_id(slot);
            if self.slots.attach_held(holder_id, e.id).is_err() {
                self.set_grabbed_bit(e.id, false);
                continue;
            }
            self.grabs[slot] = Some(ActiveGrab {
                index: box_index,
                offset: [ox, oy, oz],
            });
            self.grab_aims[slot] = [ux, uy, uz];
            self.set_grabbed_bit(e.id, true);
        }
        Ok(())
    }
}
