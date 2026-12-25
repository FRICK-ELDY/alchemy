//! Dirty-delta codec for wire publish backed by [`SimFace`] (s-1122).
//!
//! Guarantees: OR-accumulate dirty [`LocalSlotId`] across skipped net ticks in a flat
//! bitset; Smallest-Three pack with `q ≡ -q` pose identity;
//! [`extract_dirty_records_from_face_into`] reuses `out` and filters inactive slots via
//! the caller's `is_active` predicate (quarantine / despawn / structure edits stay on
//! `…/edit` + snapshot, not this pose lane).
//! Non-guarantees: PROTOCOL_PIN quantized pose bump; `…/sim_state`; K>1 redundancy.

use crate::ids::LocalSlotId;
use crate::sim_arena::SimFace;

/// One entity pose delta for a publish (`entity_id` is authoritative on the wire).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityDeltaRecord {
    pub entity_id: u32,
    pub local_hint: LocalSlotId,
    /// Full-precision world `f64` position reconstructed from `SimFace` 2-tier coordinates.
    pub pos_xyz: [f64; 3],
    /// Smallest-Three 32-bit quaternion.
    pub packed_quat: u32,
}

/// Flat OR-accumulator of dirty [`LocalSlotId`] bits across skipped network ticks (s-1122).
#[derive(Clone, Debug, Default)]
pub struct WireDirtyAccumulator {
    words: Vec<u64>,
}

impl WireDirtyAccumulator {
    /// Allocate a zeroed bitset covering at least `slot_capacity` slots.
    pub fn new(slot_capacity: usize) -> Self {
        let word_len = slot_capacity.div_ceil(64);
        Self {
            words: vec![0u64; word_len],
        }
    }

    /// Ensure the bitset can address `0..slot_count` slots.
    pub fn ensure_slot_capacity(&mut self, slot_count: usize) {
        let needed = slot_count.div_ceil(64);
        if self.words.len() < needed {
            self.words.resize(needed, 0);
        }
    }

    /// Number of 64-bit words currently allocated.
    #[inline]
    pub fn word_len(&self) -> usize {
        self.words.len()
    }

    /// Current accumulated dirty bitset words.
    #[inline]
    pub fn words(&self) -> &[u64] {
        &self.words
    }

    /// `true` when no slot is currently marked dirty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|&w| w == 0)
    }

    /// OR a slice of dirty [`LocalSlotId`]s (e.g. `SimArena::prev_dirty_slots()`) into the accumulator.
    pub fn absorb_slots(&mut self, slots: &[LocalSlotId]) {
        for &slot in slots {
            self.mark_dirty(slot);
        }
    }

    /// Mark a single [`LocalSlotId`] dirty, growing the bitset if needed.
    #[inline]
    pub fn mark_dirty(&mut self, slot: LocalSlotId) {
        let idx = slot as usize;
        let word = idx >> 6;
        let bit = idx & 63;
        if word >= self.words.len() {
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1u64 << bit;
    }

    /// Clear a single [`LocalSlotId`] (e.g. on slot recycle / despawn).
    #[inline]
    pub fn clear_slot(&mut self, slot: LocalSlotId) {
        let idx = slot as usize;
        let word = idx >> 6;
        let bit = idx & 63;
        if let Some(w) = self.words.get_mut(word) {
            *w &= !(1u64 << bit);
        }
    }

    /// Clear all dirty bits after a successful publish.
    pub fn clear_after_publish(&mut self) {
        self.words.fill(0);
    }

    /// Move bits into an in-flight sample: clear them from the accumulator now.
    ///
    /// Pack-time detach so a delayed outcome cannot erase re-dirties absorbed after
    /// pack. On publish **failure** / empty delta, callers must [`Self::restore_bits`];
    /// on **success**, discard the mask (already removed from `words`).
    pub fn detach_bits(&mut self, inflight_words: &[u64]) {
        for (dst, &bit) in self.words.iter_mut().zip(inflight_words.iter()) {
            *dst &= !bit;
        }
    }

    /// OR bits back after a failed / empty publish (inverse of [`Self::detach_bits`]).
    pub fn restore_bits(&mut self, inflight_words: &[u64]) {
        if self.words.len() < inflight_words.len() {
            self.words.resize(inflight_words.len(), 0);
        }
        for (dst, &bit) in self.words.iter_mut().zip(inflight_words.iter()) {
            *dst |= bit;
        }
    }
}

/// Largest remaining quaternion component magnitude after dropping the max axis.
const SMALLEST_THREE_RANGE: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Pack unit quaternion to 32 bits (2-bit omitted axis + 3×10-bit).
///
/// Sign is flipped so the omitted (largest) component is non-negative (`q ≡ -q`).
pub fn pack_quaternion_smallest_three(qx: f32, qy: f32, qz: f32, qw: f32) -> u32 {
    let mut q = [qx, qy, qz, qw];
    let mut len_sq = 0.0f32;
    for c in &q {
        len_sq += *c * *c;
    }
    if len_sq.is_finite() && len_sq > 0.0 {
        let inv = len_sq.sqrt().recip();
        for c in &mut q {
            *c *= inv;
        }
    } else {
        q = [0.0, 0.0, 0.0, 1.0];
    }

    let mut max_i = 0usize;
    let mut max_abs = q[0].abs();
    for (i, c) in q.iter().enumerate().skip(1) {
        let a = c.abs();
        if a > max_abs {
            max_abs = a;
            max_i = i;
        }
    }
    if q[max_i] < 0.0 {
        for c in &mut q {
            *c = -*c;
        }
    }

    let mut others = [0.0f32; 3];
    let mut j = 0;
    for (i, c) in q.iter().enumerate() {
        if i != max_i {
            others[j] = *c;
            j += 1;
        }
    }

    let a = quantize_smallest_three_component(others[0]);
    let b = quantize_smallest_three_component(others[1]);
    let c = quantize_smallest_three_component(others[2]);
    ((max_i as u32) << 30) | (a << 20) | (b << 10) | c
}

/// Unpack Smallest-Three; omitted component is reconstructed non-negative.
pub fn unpack_quaternion_smallest_three(packed: u32) -> (f32, f32, f32, f32) {
    let max_i = ((packed >> 30) & 0b11) as usize;
    let a = dequantize_smallest_three_component((packed >> 20) & 0x3FF);
    let b = dequantize_smallest_three_component((packed >> 10) & 0x3FF);
    let c = dequantize_smallest_three_component(packed & 0x3FF);

    let mut q = [0.0f32; 4];
    let mut j = 0;
    for (i, slot) in q.iter_mut().enumerate() {
        if i == max_i {
            continue;
        }
        *slot = [a, b, c][j];
        j += 1;
    }
    let sum_sq = a * a + b * b + c * c;
    let omitted = (1.0 - sum_sq).max(0.0).sqrt();
    q[max_i] = omitted;

    let mut len_sq = 0.0f32;
    for c in &q {
        len_sq += *c * *c;
    }
    if len_sq.is_finite() && len_sq > 0.0 {
        let inv = len_sq.sqrt().recip();
        for c in &mut q {
            *c *= inv;
        }
    } else {
        q = [0.0, 0.0, 0.0, 1.0];
    }
    (q[0], q[1], q[2], q[3])
}

#[inline]
fn quantize_smallest_three_component(v: f32) -> u32 {
    let t = ((v / SMALLEST_THREE_RANGE) * 0.5 + 0.5).clamp(0.0, 1.0);
    (t * 1023.0 + 0.5).floor() as u32
}

#[inline]
fn dequantize_smallest_three_component(bits: u32) -> f32 {
    let t = (bits.min(1023) as f32) / 1023.0;
    (t * 2.0 - 1.0) * SMALLEST_THREE_RANGE
}

/// Append dirty **active** entities from [`SimFace`] into `out` (cleared first; buffer reused).
///
/// # Caller invariants
/// - `is_active(slot)` filters out quarantined / despawned slots even if their dirty bit
///   remains set; structure removal is `…/edit` + snapshot, not this pose lane.
/// - `entity_of(slot)` supplies the wire-authoritative `entity_id` (emitted verbatim).
pub fn extract_dirty_records_from_face_into(
    face: &SimFace,
    is_active: impl Fn(LocalSlotId) -> bool,
    entity_of: impl Fn(LocalSlotId) -> u32,
    acc_words: &[u64],
    out: &mut Vec<EntityDeltaRecord>,
) {
    out.clear();
    let slot_count = face.slot_count();
    for (word_i, &acc_word) in acc_words.iter().enumerate() {
        let mut remaining = acc_word;
        while remaining != 0 {
            let bit = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            let idx = word_i * 64 + bit;
            if idx >= slot_count {
                break;
            }
            let slot = idx as LocalSlotId;
            if !is_active(slot) {
                continue;
            }
            let pos = face.world_pos_f64(slot);
            let rot = face.rot(slot);
            let packed = pack_quaternion_smallest_three(rot[0], rot[1], rot[2], rot[3]);
            out.push(EntityDeltaRecord {
                entity_id: entity_of(slot),
                local_hint: slot,
                pos_xyz: pos,
                packed_quat: packed,
            });
        }
    }
}

#[cfg(test)]
mod tests;
