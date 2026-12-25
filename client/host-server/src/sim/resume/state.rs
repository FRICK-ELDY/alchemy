//! SimState export and entity/grab resume application on [`PhysicsWorld`].

use super::super::*;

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
    /// [`crate::sim_state::SimStateImportKind::Planned`] rejects all-zero `flags` (crash sentinel) so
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
        // Re-apply durable holder_slot onto the freshly seeded Arena.
        for slot in 0..host.slot_count {
            if let Some(ag) = host.grabs[slot] {
                if let Some(&eid) = host.boxes.entity_ids.get(ag.index) {
                    if let Some(handle) = host.entity_rows.get(&eid).copied() {
                        host.arena.set_holder(handle.row_id, slot as u8);
                    }
                }
            }
        }
        host.arena_snapshots.publish(
            host.arena.published().clone(),
            host.arena.work().clone(),
            host.arena.work_epoch(),
        );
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

    pub(in crate::sim) fn apply_sim_state_entities(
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
                self.set_grabbed_bit(e.id, false, None);
            }
        }
        for e in &state.entities {
            let Some(slot) = entity_holder_slot(e.holder) else {
                continue;
            };
            let slot = slot as usize;
            if slot >= self.slot_count || self.grabs[slot].is_some() {
                self.set_grabbed_bit(e.id, false, None);
                continue;
            }
            let Some(box_index) = self.boxes.entity_ids.iter().position(|&id| id == e.id) else {
                self.set_grabbed_bit(e.id, false, None);
                continue;
            };
            if !self
                .boxes
                .grabbable
                .get(box_index)
                .copied()
                .unwrap_or(false)
            {
                self.set_grabbed_bit(e.id, false, None);
                continue;
            }
            let (ux, uy, uz) = self.user_root_translation(slot);
            let (bx, by, bz) = (e.x as f32, e.y as f32, e.z as f32);
            let (ox, oy, oz) = crate::finite::clamp_hold_offset(bx - ux, by - uy, bz - uz);
            let holder_id = Self::user_root_entity_id(slot);
            if self.slots.attach_held(holder_id, e.id).is_err() {
                self.set_grabbed_bit(e.id, false, None);
                continue;
            }
            self.grabs[slot] = Some(ActiveGrab {
                index: box_index,
                offset: [ox, oy, oz],
            });
            self.grab_aims[slot] = [ux, uy, uz];
            self.set_grabbed_bit(e.id, true, Some(slot as u8));
        }
        Ok(())
    }
}
