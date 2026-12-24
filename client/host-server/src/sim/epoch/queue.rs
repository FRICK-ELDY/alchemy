//! Pre-barrier live-edit queueing, `SimPatch` remapping, and pending checkpoint save/restore.

use super::super::*;

fn parse_blake3_hex32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in hex.as_bytes().chunks(2).enumerate() {
        let hi = from_hex_nibble(chunk[0])?;
        let lo = from_hex_nibble(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn from_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl PhysicsWorld {
    /// Queue a creative reparent for the next tick boundary (entity ids → rows).
    ///
    /// Merges into `pending_parents` when already dirty so same-tick drains do not
    /// overwrite earlier queues from a stale live topo.
    pub fn queue_live_reparent(
        &mut self,
        child_entity: u32,
        new_parent_entity: u32,
    ) -> Result<(), &'static str> {
        self.ensure_topo_len();
        let child_row = self
            .entity_rows
            .get(&child_entity)
            .map(|h| h.row_id)
            .ok_or("child missing")?;
        let parent_row = if new_parent_entity == 0 {
            u32::MAX
        } else {
            self.entity_rows
                .get(&new_parent_entity)
                .map(|h| h.row_id)
                .ok_or("parent missing")?
        };
        let mut parents = self
            .frame_bridge
            .pending_parents
            .clone()
            .unwrap_or_else(|| self.topo.parent_of.clone());
        let sheet_len = self.world.curr.len();
        if parents.len() < sheet_len {
            parents.resize(sheet_len, u32::MAX);
        }
        let idx = child_row as usize;
        if idx >= parents.len() {
            return Err("child row oob");
        }
        parents[idx] = parent_row;
        self.frame_bridge.queue_reparent(parents);
        // GPU snap after sync+Carry-Over (x00eb); barrier only queues topo.
        self.queue_teleport_row(child_row);
        Ok(())
    }

    /// Deduped enqueue for Arena `write_teleport` after sheet→Arena sync (x00eb).
    pub(in crate::sim) fn queue_teleport_row(&mut self, row: u32) {
        if !self.pending_teleport_rows.contains(&row) {
            self.pending_teleport_rows.push(row);
        }
    }

    /// Queue SetField for the next tick boundary.
    ///
    /// FLAGS updates [`Self::scene_flags`] (SceneEntry vocabulary) — **never**
    /// [`PendingPatch::SetReadiness`] (that would clobber ALLOCATED/DYNAMIC).
    /// COLOR is tape-external (`colors` HashMap) but still deferred to the barrier
    /// so it shares the same tick-boundary contract as FLAGS/BLAKE3/Reparent.
    /// POS_* verifies `expected_hash` against the current Epoch axis (x00f2).
    pub fn queue_live_set_field(
        &mut self,
        entity_id: u32,
        field_id: u32,
        value: &[u8],
        expected_hash: &[u8],
    ) -> Result<(), &'static str> {
        let handle = self.entity_rows.get(&entity_id).ok_or("entity missing")?;
        let row_id = handle.row_id;
        match field_id {
            alchemy_protocol::edit_field_id::FLAGS => {
                // SceneEntry.flags vocabulary only. Cuboid `boxes.grabbable` is updated
                // at the barrier; mesh grabability is not driven from this path.
                let flags = alchemy_protocol::decode_flags(value).ok_or("bad flags")?;
                self.pending_flags.push((entity_id, flags));
            }
            alchemy_protocol::edit_field_id::COLOR_RGBA => {
                let rgba = alchemy_protocol::decode_color_rgba(value).ok_or("bad color")?;
                self.pending_colors.push((entity_id, rgba));
            }
            alchemy_protocol::edit_field_id::BLAKE3 => {
                let hex = std::str::from_utf8(value).map_err(|_| "bad blake3 utf8")?;
                let atom = parse_blake3_hex32(hex).ok_or("bad blake3 hex")?;
                // Live compensation only covers SetAssetAtom — do not queue other kinds here.
                self.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
                    row_id,
                    blake3: atom,
                });
            }
            alchemy_protocol::edit_field_id::POS_X
            | alchemy_protocol::edit_field_id::POS_Y
            | alchemy_protocol::edit_field_id::POS_Z => {
                // Single-axis path; multi-axis SoftLease batches use
                // [`Self::queue_live_set_field_ops`] (verify-all-then-queue · x00f4).
                let prepared = self.prepare_pos_queue(entity_id, field_id, value, expected_hash)?;
                self.pending_pos.push(prepared);
            }
            alchemy_protocol::edit_field_id::ROT_QUAT => {
                let q = alchemy_protocol::decode_quat_f64(value).ok_or("bad rot quat")?;
                if !expected_hash.is_empty() {
                    let cur = self
                        .world
                        .curr
                        .world_transforms
                        .get(row_id as usize)
                        .ok_or("row oob")?
                        .rotation;
                    let cur_f64 = [
                        f64::from(cur[0]),
                        f64::from(cur[1]),
                        f64::from(cur[2]),
                        f64::from(cur[3]),
                    ];
                    let cur_hash = alchemy_protocol::hash_quat_f64(cur_f64);
                    if expected_hash != cur_hash.as_slice() {
                        return Err("stale rot");
                    }
                }
                self.pending_rot.push((entity_id, q));
            }
            alchemy_protocol::edit_field_id::SCALE_X
            | alchemy_protocol::edit_field_id::SCALE_Y
            | alchemy_protocol::edit_field_id::SCALE_Z => {
                let axis = alchemy_protocol::scale_field_axis(field_id).ok_or("bad scale axis")?;
                let v = alchemy_protocol::decode_f64(value).ok_or("bad scale")?;
                if !v.is_finite() || v <= 0.0 || v > 1000.0 {
                    return Err("scale out of range");
                }
                if !expected_hash.is_empty() {
                    let cur = self
                        .world
                        .curr
                        .world_transforms
                        .get(row_id as usize)
                        .ok_or("row oob")?
                        .scale[axis];
                    let cur_hash = alchemy_protocol::hash_f64(f64::from(cur));
                    if expected_hash != cur_hash.as_slice() {
                        return Err("stale scale");
                    }
                }
                self.pending_scale.push((entity_id, axis as u8, v));
            }
            f if alchemy_protocol::is_material_or_light_field_id(f)
                || matches!(
                    f,
                    alchemy_protocol::edit_field_id::NODE_NAME
                        | alchemy_protocol::edit_field_id::NODE_ACTIVE
                ) =>
            {
                // Sparse Scene Store properties (R1-4 / S13): no dense physics row mutation needed;
                // barrier completion commits the CRDT property and broadcasts EditCommit.
            }
            _ => return Err("unknown field"),
        }
        Ok(())
    }

    /// Remap Ring 1 → Ring 2 [`alchemy_shared_sim::SimPatch`] entity IDs to dense
    /// `SimArena` row indices via `self.wire_to_local` and enqueue them for application
    /// **after** Carry-Over + Sheet sync inside [`Self::step_dt`] (S26 / s-1123).
    ///
    /// Conflict: queued patches **win** over the same-tick
    /// `sync_dirty_sheet_to_arena_work` write on overlapping columns (see module
    /// table). Within the batch, Arena last-write-wins; TELEPORT is sticky OR.
    ///
    /// Reserved IDs (`SLOT_ABSENT`, `TRASH_ENTITY_ID`), unmapped/over-cap IDs,
    /// inconsistent wire↔local entries, and out-of-range rows are skipped fail-closed
    /// so high wire IDs (e.g. `user_root` `0x1000_0000`) can never resize the dense Arena.
    /// Returns the number of patches actually queued (skipped IDs excluded).
    pub fn apply_sim_patches(&mut self, patches: &[alchemy_shared_sim::SimPatch]) -> usize {
        use alchemy_shared_sim::SimPatch;
        let mut queued = 0usize;
        for &patch in patches {
            let remapped = match patch {
                SimPatch::AllocateSlot { slot, parent } => {
                    let Some(row_id) = self.resolve_wire_to_local(slot) else {
                        continue;
                    };
                    let p_row = parent.and_then(|pid| self.resolve_wire_to_local(pid));
                    SimPatch::AllocateSlot {
                        slot: row_id,
                        parent: p_row,
                    }
                }
                SimPatch::FreeSlot { slot } => {
                    let Some(row_id) = self.resolve_wire_to_local(slot) else {
                        continue;
                    };
                    SimPatch::FreeSlot { slot: row_id }
                }
                SimPatch::SetParent { slot, parent } => {
                    let Some(row_id) = self.resolve_wire_to_local(slot) else {
                        continue;
                    };
                    let p_row = parent.and_then(|pid| self.resolve_wire_to_local(pid));
                    SimPatch::SetParent {
                        slot: row_id,
                        parent: p_row,
                    }
                }
                SimPatch::SetLocalTransform {
                    slot,
                    pos,
                    rot,
                    scale,
                    teleport,
                } => {
                    let Some(row_id) = self.resolve_wire_to_local(slot) else {
                        continue;
                    };
                    SimPatch::SetLocalTransform {
                        slot: row_id,
                        pos,
                        rot,
                        scale,
                        teleport,
                    }
                }
                SimPatch::SetAttachedBits { slot, add, remove } => {
                    let Some(row_id) = self.resolve_wire_to_local(slot) else {
                        continue;
                    };
                    SimPatch::SetAttachedBits {
                        slot: row_id,
                        add,
                        remove,
                    }
                }
                SimPatch::SetEnabledBits { slot, add, remove } => {
                    let Some(row_id) = self.resolve_wire_to_local(slot) else {
                        continue;
                    };
                    SimPatch::SetEnabledBits {
                        slot: row_id,
                        add,
                        remove,
                    }
                }
                SimPatch::SetProceduralBounds {
                    slot,
                    half_extents,
                    offset,
                    corner_radius,
                } => {
                    let Some(row_id) = self.resolve_wire_to_local(slot) else {
                        continue;
                    };
                    SimPatch::SetProceduralBounds {
                        slot: row_id,
                        half_extents,
                        offset,
                        corner_radius,
                    }
                }
            };
            self.pending_sim_patches.push(remapped);
            queued += 1;
        }
        queued
    }

    /// Verify-all-then-queue live `SetField` batch for the next physics barrier (x00f4).
    pub fn queue_live_set_field_ops(
        &mut self,
        ops: &[alchemy_protocol::EditSetField],
    ) -> Result<(), &'static str> {
        if ops.is_empty() {
            return Err("empty set_field ops");
        }
        let all_pos = ops
            .iter()
            .all(|op| alchemy_protocol::is_pos_field_id(op.field_id));
        if all_pos {
            let mut prepared = Vec::with_capacity(ops.len());
            for op in ops {
                prepared.push(self.prepare_pos_queue(
                    op.entity_id,
                    op.field_id,
                    &op.value,
                    &op.expected_value_hash,
                )?);
            }
            self.pending_pos.extend(prepared);
            return Ok(());
        }
        if ops.len() != 1 {
            return Err("non-pos multi set_field");
        }
        let op = &ops[0];
        self.queue_live_set_field(
            op.entity_id,
            op.field_id,
            &op.value,
            &op.expected_value_hash,
        )
    }

    /// Validate one POS axis against Curr without mutating `pending_pos`.
    pub(in crate::sim) fn prepare_pos_queue(
        &self,
        entity_id: u32,
        field_id: u32,
        value: &[u8],
        expected_hash: &[u8],
    ) -> Result<(u32, u8, f64), &'static str> {
        let handle = self.entity_rows.get(&entity_id).ok_or("entity missing")?;
        let axis = alchemy_protocol::pos_field_axis(field_id).ok_or("bad pos field")?;
        let row = handle.row_id as usize;
        if row >= self.world.curr.world_transforms.len() {
            return Err("pos row oob");
        }
        let cur = self.world.curr.world_transforms[row].position[axis];
        let cur_hash = alchemy_protocol::hash_f64(cur);
        if expected_hash != cur_hash.as_slice() {
            return Err("stale pose");
        }
        let new_v = alchemy_protocol::decode_f64(value).ok_or("bad pos")?;
        Ok((entity_id, axis as u8, new_v))
    }

    /// Snapshot pending live queue depths before applying an atomic batch (S13).
    pub fn capture_live_pending_checkpoint(&self) -> LivePendingCheckpoint {
        LivePendingCheckpoint {
            pending_parents: self.frame_bridge.pending_parents.clone(),
            parents_dirty: self.frame_bridge.parents_dirty,
            frame_bridge_pending_len: self.frame_bridge.pending.len(),
            pending_flags_len: self.pending_flags.len(),
            pending_colors_len: self.pending_colors.len(),
            pending_pos_len: self.pending_pos.len(),
            pending_rot_len: self.pending_rot.len(),
            pending_scale_len: self.pending_scale.len(),
            pending_teleport_rows_len: self.pending_teleport_rows.len(),
        }
    }

    /// Rewind pending live queues back to a captured checkpoint without disturbing earlier ops (S13).
    pub fn restore_live_pending_checkpoint(&mut self, cp: LivePendingCheckpoint) {
        self.frame_bridge.pending_parents = cp.pending_parents;
        self.frame_bridge.parents_dirty = cp.parents_dirty;
        self.frame_bridge
            .pending
            .truncate(cp.frame_bridge_pending_len);
        self.pending_flags.truncate(cp.pending_flags_len);
        self.pending_colors.truncate(cp.pending_colors_len);
        self.pending_pos.truncate(cp.pending_pos_len);
        self.pending_rot.truncate(cp.pending_rot_len);
        self.pending_scale.truncate(cp.pending_scale_len);
        self.pending_teleport_rows
            .truncate(cp.pending_teleport_rows_len);
    }
}
