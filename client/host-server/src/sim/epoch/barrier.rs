//! Atomic FrameBridge tick-boundary barrier and post-XPBD Inspector transform application.

use super::super::*;

/// Pre-patch snapshot of `asset_atoms` for live `SetAssetAtom` (only patch kind live queues).
fn backup_live_asset_atoms(sheet: &EpochSheet, patches: &[PendingPatch]) -> Vec<(u32, [u8; 32])> {
    let mut out = Vec::new();
    for patch in patches {
        if let PendingPatch::SetAssetAtom { row_id, .. } = *patch {
            let idx = row_id as usize;
            if idx < sheet.asset_atoms.len() {
                out.push((row_id, sheet.asset_atoms[idx]));
            }
        }
    }
    out
}

fn restore_live_asset_atoms(sheet: &mut EpochSheet, backup: &[(u32, [u8; 32])], epoch_before: u64) {
    for &(row_id, atom) in backup {
        let idx = row_id as usize;
        if idx < sheet.asset_atoms.len() {
            sheet.asset_atoms[idx] = atom;
        }
        sheet.clear_dirty_row(row_id);
    }
    // `apply_patches` bumps epoch even when some patches Err — rewind with the atoms.
    sheet.epoch_id = epoch_before;
}

impl PhysicsWorld {
    /// Apply pending live edits at the tick boundary with **physical + Commit** atomicity:
    /// patches (with atom backup) → reparent bake → FLAGS/COLOR.
    ///
    /// On any failure: restore mutated physics (asset atoms / dirty / epoch; topo via bake
    /// backup), abandon remaining pending, return `Err` **without** setting `publish_dirty`.
    /// Caller rolls back ledger mirrors + reject `APPLY` (tip unchanged).
    /// FLAGS/COLOR apply only on the success path (never half-applied).
    pub fn apply_frame_bridge_barrier(&mut self) -> Result<(), &'static str> {
        self.ensure_topo_len();

        // 1) Patches first so a later reparent failure can restore atoms without leaving
        //    bake-success + reject (the prior middle state).
        let patches = std::mem::take(&mut self.frame_bridge.pending);
        if patches
            .iter()
            .any(|p| !matches!(p, PendingPatch::SetAssetAtom { .. }))
        {
            self.abandon_live_pending();
            log::error!("live barrier saw non-SetAssetAtom patch; abandoned pending");
            return Err("unsupported live patch kind");
        }
        let epoch_before = self.world.curr.epoch_id;
        let atom_backup = backup_live_asset_atoms(&self.world.curr, &patches);
        let mut touched = false;
        if !patches.is_empty() {
            let errs = self.world.curr.apply_patches(&patches);
            if !errs.is_empty() {
                restore_live_asset_atoms(&mut self.world.curr, &atom_backup, epoch_before);
                self.abandon_live_pending();
                log::warn!(
                    "live FrameBridge patches failed ({} err(s)); restored atoms/dirty/epoch, barrier Err",
                    errs.len()
                );
                for (i, e) in errs.iter().take(4) {
                    log::warn!("  patch[{i}]: {e:?}");
                }
                return Err("patch apply failed");
            }
            touched = true;
        }

        // 2) Reparent bake (FrameBridge restores topo on bake Err; we still abandon pending).
        let mut reparented = false;
        if self.frame_bridge.parents_dirty {
            match self.frame_bridge.apply_reparent(&mut self.topo) {
                Ok(()) => {
                    self.frame_bridge.parents_dirty = false;
                    touched = true;
                    reparented = true;
                }
                Err(_) => {
                    restore_live_asset_atoms(&mut self.world.curr, &atom_backup, epoch_before);
                    self.abandon_live_pending();
                    log::warn!(
                        "live reparent topology bake failed; restored atoms/dirty/epoch + abandoned pending"
                    );
                    return Err("reparent bake failed");
                }
            }
        }
        // x00ef F0-2 contract A: world poses stay; rebuild locals under new parents.
        if reparented {
            self.refresh_locals_preserve_world();
        }

        // 3) Tape-external mirrors — only after patches + reparent both succeeded.
        let flags = std::mem::take(&mut self.pending_flags);
        if !flags.is_empty() {
            touched = true;
        }
        for (entity_id, flags) in flags {
            if self.component_projected_boxes.contains(&entity_id)
                || self.component_authored_entities.contains(&entity_id)
            {
                // s-773 / s-788: Component-authored / component-projected entities derive Grab
                // strictly from Grabbable + Collider roles and physics dynamics strictly from
                // RigidBody. Preserve non-grab bits (e.g. SCENE_FLAG_LOCKED) and keep the
                // wire-compat grabbable bit aligned with component authority.
                let can_grab = self
                    .boxes
                    .entity_ids
                    .iter()
                    .position(|&id| id == entity_id)
                    .and_then(|idx| self.boxes.grabbable.get(idx).copied())
                    .unwrap_or(false);
                let compat_flags =
                    alchemy_shared_sim::legacy_compat::wire_flags_with_grabbable_compat(
                        flags, can_grab,
                    );
                self.scene_flags.insert(entity_id, compat_flags);
            } else {
                self.scene_flags.insert(entity_id, flags);
                if let Some(idx) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
                    if let Some(slot) = self.boxes.grabbable.get_mut(idx) {
                        *slot =
                            alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(flags);
                    }
                }
            }
        }
        let colors = std::mem::take(&mut self.pending_colors);
        if !colors.is_empty() {
            touched = true;
        }
        for (entity_id, rgba) in colors {
            self.colors
                .insert(entity_id, (rgba[0], rgba[1], rgba[2], rgba[3]));
        }
        // `publish_dirty` only after the whole barrier succeeds (never on fail paths).
        // POS_* is applied **after** XPBD (see [`Self::apply_pending_inspector_pos`]) so
        // gravity / Verlet cannot overwrite the Inspector Commit in the same tick (x00f2).
        if touched {
            self.publish_dirty = true;
        }
        Ok(())
    }

    /// Apply Inspector POS / ROT / SCALE SetField after physics so Commit wins the tick (x00f2 / S8).
    pub(in crate::sim) fn apply_pending_inspector_pos(&mut self) {
        let poses = std::mem::take(&mut self.pending_pos);
        let rots = std::mem::take(&mut self.pending_rot);
        let scales = std::mem::take(&mut self.pending_scale);
        if poses.is_empty() && rots.is_empty() && scales.is_empty() {
            return;
        }
        self.ensure_locals_len(self.world.curr.len());
        let mut touched_rows: Vec<(u32, u32)> = Vec::new();
        for (entity_id, axis, v) in poses {
            let Some(handle) = self.entity_rows.get(&entity_id) else {
                continue;
            };
            let row = handle.row_id as usize;
            if row >= self.world.curr.world_transforms.len() || axis > 2 {
                continue;
            }
            self.world.curr.world_transforms[row].position[axis as usize] = v;
            self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
            if row < self.world.prev.world_transforms.len() {
                self.world.prev.world_transforms[row].position =
                    self.world.curr.world_transforms[row].position;
            }
            touched_rows.push((entity_id, handle.row_id));
        }
        for (entity_id, q) in rots {
            let Some(handle) = self.entity_rows.get(&entity_id) else {
                continue;
            };
            let row = handle.row_id as usize;
            if row >= self.world.curr.world_transforms.len() {
                continue;
            }
            let q32 = [q[0] as f32, q[1] as f32, q[2] as f32, q[3] as f32];
            self.world.curr.world_transforms[row].rotation = q32;
            if row < self.world.prev.world_transforms.len() {
                self.world.prev.world_transforms[row].rotation = q32;
            }
            touched_rows.push((entity_id, handle.row_id));
        }
        for (entity_id, axis, v) in scales {
            let Some(handle) = self.entity_rows.get(&entity_id) else {
                continue;
            };
            let row = handle.row_id as usize;
            if row >= self.world.curr.world_transforms.len() || axis > 2 {
                continue;
            }
            self.world.curr.world_transforms[row].scale[axis as usize] = v as f32;
            if row < self.world.prev.world_transforms.len() {
                self.world.prev.world_transforms[row].scale =
                    self.world.curr.world_transforms[row].scale;
            }
            let s = self.world.curr.world_transforms[row].scale;
            self.scales.insert(entity_id, s);
            touched_rows.push((entity_id, handle.row_id));
        }
        for (_entity_id, row_id) in touched_rows {
            let row = row_id as usize;
            let world_xf = self.world.curr.world_transforms[row];
            let parent = self.topo.parent_of.get(row).copied().unwrap_or(u32::MAX);
            if parent == u32::MAX {
                self.local_transforms[row] = world_xf;
            } else if (parent as usize) < self.world.curr.world_transforms.len() {
                let (local, _needs_tp) = recompute_local_from_world(
                    &self.world.curr.world_transforms[parent as usize],
                    &world_xf,
                );
                self.local_transforms[row] = local;
            } else {
                self.local_transforms[row] = world_xf;
            }
            self.world.curr.mark_dirty(row_id);
            self.write_row_to_arena_work(row_id);
            self.queue_teleport_row(row_id);
            self.publish_dirty = true;
        }
    }

    pub(in crate::sim) fn abandon_live_pending(&mut self) {
        self.frame_bridge.pending_parents = None;
        self.frame_bridge.parents_dirty = false;
        self.frame_bridge.pending.clear();
        self.pending_flags.clear();
        self.pending_colors.clear();
        self.pending_pos.clear();
        self.pending_rot.clear();
        self.pending_scale.clear();
        self.pending_teleport_rows.clear();
    }
}
