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
        }
    }

    /// Resume from a quarantined [`SimState`] after Manifest topology seed (x00b0).
    ///
    /// Clears seed `frame_delta` then applies poses/deltas/`flags`→readiness;
    /// restores grabs from `holder` (and re-asserts GRABBED).
    ///
    /// [`SimStateImportKind::Planned`] rejects all-zero `flags` (crash sentinel) so
    /// trajectory DoD cannot silently keep cold readiness.
    pub fn from_sim_state_with_backend(
        entries: &[SceneEntry],
        loco_mode: LocoMode,
        move_speed: f32,
        backend: SimBackendKind,
        state: &SimState,
        import: crate::sim_state::SimStateImportKind,
    ) -> Result<Self, String> {
        crate::sim_state::quarantine_sim_state(state, import).map_err(|e| e.to_string())?;
        let mut host = Self::from_entries_with_backend(entries, loco_mode, move_speed, backend)?;
        // Clear seed deltas before applying exported SimState (authoritative resume).
        for i in 0..host.world.curr.len() {
            host.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
            if i < host.world.prev.len() {
                host.world.prev.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
            }
        }
        host.apply_sim_state_entities(state, import)?;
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
            let scale = self.world.curr.world_transforms[idx].scale;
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
            // CrashPoseOnly: keep Manifest/cold readiness even if wire flags are non-zero.
            if restore_readiness {
                let mut mask = ReadinessMask(u64::from(e.flags));
                mask = mask.without_bits(ReadinessMask::GRABBED);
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
