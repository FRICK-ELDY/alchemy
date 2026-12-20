//! 30-bit Morton encoding and deterministic LSD radix sort for LBVH leaf ordering.

use super::aabb::SceneBounds;

/// Expand a 10-bit value into 30-bit spaced bits (xxxx -> x00x00x00...).
#[inline]
fn expand_bits(mut v: u32) -> u32 {
    v &= 0x0000_03FF;
    v = (v | (v << 16)) & 0x0300_00FF;
    v = (v | (v << 8)) & 0x0300_F00F;
    v = (v | (v << 4)) & 0x030C_30C3;
    v = (v | (v << 2)) & 0x0924_9249;
    v
}

/// 30-bit Morton code from world position within `bounds`.
pub fn morton_code30(pos: [f32; 3], bounds: SceneBounds) -> u32 {
    let mut codes = [0u32; 3];
    for i in 0..3 {
        let span = (bounds.max[i] - bounds.min[i]).max(1e-6);
        let t = ((pos[i] - bounds.min[i]) / span).clamp(0.0, 1.0);
        codes[i] = (t * 1023.0) as u32;
    }
    expand_bits(codes[0]) | (expand_bits(codes[1]) << 1) | (expand_bits(codes[2]) << 2)
}

/// Deterministic LSD radix sort of `(morton, leaf_index)` (or any `(key, tie)` pair).
/// Key is `morton << 32 | leaf_index` so equal Morton codes break ties by the second
/// field ascending without a follow-up comparison sort (LSD radix is stable).
///
/// Allocates temporary buffers; prefer [`radix_sort_morton_with_scratch`] on hot paths.
pub fn radix_sort_morton(pairs: &mut [(u32, u32)]) {
    let mut keys = Vec::new();
    let mut tmp_keys = Vec::new();
    let mut tmp_pairs = Vec::new();
    radix_sort_morton_with_scratch(pairs, &mut keys, &mut tmp_keys, &mut tmp_pairs);
}

/// Same as [`radix_sort_morton`], reusing `keys` / `tmp_keys` / `tmp_pairs` capacity.
pub fn radix_sort_morton_with_scratch(
    pairs: &mut [(u32, u32)],
    keys: &mut Vec<u64>,
    tmp_keys: &mut Vec<u64>,
    tmp_pairs: &mut Vec<(u32, u32)>,
) {
    if pairs.len() < 2 {
        return;
    }
    keys.clear();
    keys.reserve(pairs.len());
    for &(m, leaf) in pairs.iter() {
        keys.push(((m as u64) << 32) | (leaf as u64));
    }
    tmp_keys.clear();
    tmp_keys.resize(keys.len(), 0);
    tmp_pairs.clear();
    tmp_pairs.resize(pairs.len(), (0, 0));
    for shift in (0..64).step_by(8) {
        let mut counts = [0usize; 256];
        for &k in keys.iter() {
            counts[((k >> shift) & 0xFF) as usize] += 1;
        }
        let mut offsets = [0usize; 256];
        for i in 1..256 {
            offsets[i] = offsets[i - 1] + counts[i - 1];
        }
        for i in 0..keys.len() {
            let bucket = ((keys[i] >> shift) & 0xFF) as usize;
            let slot = offsets[bucket];
            tmp_keys[slot] = keys[i];
            tmp_pairs[slot] = pairs[i];
            offsets[bucket] += 1;
        }
        keys.copy_from_slice(tmp_keys);
        pairs.copy_from_slice(tmp_pairs);
    }
}
