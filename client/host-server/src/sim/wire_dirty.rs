//! 30Hz wire dirty-delta extraction backed by [`SimArena::published`] (s-1122).
//!
//! Guarantees: dirty [`LocalSlotId`] accumulation survives skipped net ticks;
//! pack-time `detach_bits` / fail-or-empty `restore_bits` never drop post-pack
//! re-dirties; poses and `holder_slot` are read directly from `SimArena` `Published`
//! + durable holder table, mapped to wire `entity_id` via `wire_to_local`.

use super::*;

fn pose_from_delta_record(world: &PhysicsWorld, rec: &EntityDeltaRecord) -> Pose {
    let (qx, qy, qz, qw) = unpack_quaternion_smallest_three(rec.packed_quat);
    let scale = world.arena.published().scale(rec.local_hint);
    let (r, g, b, a) = world.color_for(rec.entity_id);
    let slot = world.arena.holder_at(rec.local_hint);
    let holder = if slot == alchemy_shared_sim::NO_HOLDER {
        ENTITY_HOLDER_NONE
    } else {
        entity_holder_from_slot(slot)
    };
    Pose {
        x: rec.pos_xyz[0],
        y: rec.pos_xyz[1],
        z: rec.pos_xyz[2],
        qx: f64::from(qx),
        qy: f64::from(qy),
        qz: f64::from(qz),
        qw: f64::from(qw),
        sx: f64::from(scale[0]),
        sy: f64::from(scale[1]),
        sz: f64::from(scale[2]),
        r,
        g,
        b,
        a,
        holder,
    }
}

impl PhysicsWorld {
    /// Fill `out` with dirty poses from [`SimArena::published`] and **detach** only the
    /// emitted bits (in-flight).
    ///
    /// Returns the detached bitset words (restore on empty/fail publish; discard on success).
    /// `occupied` filters `user_root` IDs to Presence-occupied slots (matches full-scan wire set).
    pub fn fill_wire_dirty_poses(
        &mut self,
        occupied: &[Option<String>],
        slot_count: usize,
        out: &mut Vec<(u32, Pose)>,
    ) -> Option<Vec<u64>> {
        out.clear();
        if self.wire_dirty.is_empty() {
            return None;
        }
        let mut records = std::mem::take(&mut self.delta_scratch);
        extract_dirty_records_from_face_into(
            self.arena.published(),
            |slot| {
                let idx = slot as usize;
                self.world
                    .curr
                    .readiness
                    .get(idx)
                    .map(|m| {
                        m.contains(ReadinessMask::ALLOCATED)
                            && !m.contains(ReadinessMask::TOMBSTONE)
                    })
                    .unwrap_or(false)
            },
            |slot| {
                let Some(wire) = self.wire_to_local.wire_of(slot) else {
                    return 0;
                };
                if self.wire_to_local.wire_to_local(wire) != Some(slot) {
                    return 0;
                }
                alchemy_shared_sim::entity_id_from_wire(wire).unwrap_or(0)
            },
            self.wire_dirty.words(),
            &mut records,
        );

        let mut sent = vec![0u64; self.wire_dirty.word_len()];
        let mut stale = vec![0u64; self.wire_dirty.word_len()];
        let mut any_sent = false;
        let mut any_stale = false;
        // Drop dirty bits belonging to tombstoned / out-of-range slots so despawned
        // rows never keep `wire_dirty` permanently non-empty.
        let slot_limit = self.arena.published().slot_count();
        for (word_i, &word_val) in self.wire_dirty.words().iter().enumerate() {
            let mut rem = word_val;
            while rem != 0 {
                let bit = rem.trailing_zeros() as usize;
                rem &= rem - 1;
                let idx = word_i * 64 + bit;
                let active = idx < slot_limit
                    && self
                        .world
                        .curr
                        .readiness
                        .get(idx)
                        .map(|m| {
                            m.contains(ReadinessMask::ALLOCATED)
                                && !m.contains(ReadinessMask::TOMBSTONE)
                        })
                        .unwrap_or(false);
                if !active {
                    stale[word_i] |= 1u64 << bit;
                    any_stale = true;
                }
            }
        }
        for rec in &records {
            if rec.entity_id == 0 {
                let local = rec.local_hint as usize;
                let word = local >> 6;
                let bit = local & 63;
                if word < stale.len() {
                    stale[word] |= 1u64 << bit;
                    any_stale = true;
                }
                continue;
            }
            if let Some(slot) = user_root_slot_of(rec.entity_id) {
                let occupied_here =
                    slot < slot_count && occupied.get(slot).and_then(|s| s.as_ref()).is_some();
                if !occupied_here {
                    // Bit stays in accumulator until occupied again or reclaimed.
                    continue;
                }
            }
            let local = rec.local_hint as usize;
            let word = local >> 6;
            let bit = local & 63;
            if word >= sent.len() {
                sent.resize(word + 1, 0);
            }
            sent[word] |= 1u64 << bit;
            any_sent = true;
            out.push((rec.entity_id, pose_from_delta_record(self, rec)));
        }

        self.delta_scratch = records;
        if any_stale {
            self.wire_dirty.detach_bits(&stale);
        }
        if any_sent {
            self.wire_dirty.detach_bits(&sent);
            Some(sent)
        } else {
            None
        }
    }

    /// OR in-flight masks back after empty / failed publish.
    pub fn restore_wire_dirty_inflight_bits(&mut self, masks: impl IntoIterator<Item = Vec<u64>>) {
        for mask in masks {
            self.wire_dirty.restore_bits(&mask);
        }
    }

    /// Whether this world uses the dirty wire path (always true on unified `SimArena` · s-1122).
    pub fn uses_wire_dirty(&self) -> bool {
        true
    }

    #[cfg(test)]
    pub fn wire_dirty_active_count_for_test(&self) -> u32 {
        self.wire_dirty.words().iter().map(|w| w.count_ones()).sum()
    }

    #[cfg(test)]
    pub fn clear_all_wire_dirty_for_test(&mut self) {
        self.wire_dirty.clear_after_publish();
    }

    #[cfg(test)]
    pub fn wire_dirty_words_for_test(&self) -> Vec<u64> {
        self.wire_dirty.words().to_vec()
    }
}
