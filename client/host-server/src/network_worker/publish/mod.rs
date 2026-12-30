//! Zenoh publish paths after Room frame success (x0042 · P2-4 split).
//!
//! Guarantees: [`room`] owns fail-closed Room `put_or_die` / `seal_or_die` and orchestrates
//! cell / lod soft-puts **after** Room success; [`cell`] and [`lod`] are soft-only (seal /
//! put / LRU failures are logged + counted, never `exit(78)`); roster diff is shared via
//! [`plan_cell_roster_diff`].
//! Non-guarantees: wire format; Prometheus; Proprietary spot-check heuristics.
//!
//! ## `WorkerState` method index (call order inside `put_signed_frame`)
//!
//! 1. [`room`] `handle_frame` — delta / gate / defer → `put_signed_frame`
//! 2. Room fail-closed put (`put_or_die` / `seal_frame_or_die`) inside `put_signed_frame`
//! 3. [`cell`] `put_cell_dirty_after_room` — dirty soft-puts (free fn `soft_put_cell_frame`)
//! 4. [`cell`] `put_cell_keyframe_after_room` — ≤1 Hz roster
//! 5. [`lod`] `put_lod_after_room` — ≤5 Hz avatar mid-band (free fn `soft_put_lod_frame`)
//!
//! Pure planners (no Zenoh): dirty → `plan_cell_frame_buckets` / `materialize_cell_soft_puts`;
//! occupied roster → `plan_cell_keyframe_puts` / `plan_lod_soft_puts` (both via
//! [`plan_cell_roster_diff`]).

mod cell;
mod dedicated;
mod lod;
pub(super) mod room;

pub use cell::{
    apply_last_keyframe_ids, bucket_cell_exit_removes, bucket_entities_by_cell,
    bucket_upsert_indices_by_cell, cell_keyframe_rate_gate_open, materialize_cell_soft_puts,
    merge_keyframe_ids_after_dirty, plan_cell_frame_buckets, plan_cell_keyframe_puts,
    CELL_KEYFRAME_MIN_INTERVAL, CELL_PUBLISHER_CACHE_MAX,
};
pub use lod::{
    apply_last_lod_ids, bucket_user_roots_by_lod_cell, lod_rate_gate_open, plan_lod_soft_puts,
    LOD_MIN_INTERVAL, LOD_PUBLISHER_CACHE_MAX,
};
pub use room::catchup_after_publish_gate;

pub(super) use cell::CellPublisherCache;
#[cfg(test)]
pub(super) use cell::{apply_last_wire_cell, bucket_upserts_by_cell, collect_keyframe_entities};
pub(super) use dedicated::AuxPublisherCache;
#[cfg(test)]
pub(super) use dedicated::{visual_overrides_put_decision, VisualOverridesPutDecision};
pub(super) use lod::LodPublisherCache;

use super::PublishStats;
use alchemy_protocol::frame_delta::{
    encode_signed_frame_delta_into, entity_to_pose, visual_override_from_proto, EntityPose,
    FlatBufferBuilder, FrameDeltaInput, VisualOverride,
};
use alchemy_protocol::wire_aead::{AeadKind, WireAeadError};
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{Entity, VolatileVisualOverride};
use std::collections::{HashMap, HashSet};
use zenoh::Wait;

/// Reusable FlatBuffers builder and wire scratch buffers for 30Hz `AeadKind::Frame` publishing
/// (s-898 / s-899 / s-941).
///
/// Shared across Room / cell / lod frame delta puts on `zenoh-publish`. Kept separate from
/// `snapshot_cache` (Protobuf `RenderFrame` with `SceneSnapshot`).
#[derive(Default)]
pub(in crate::network_worker) struct FrameWireScratch {
    pub(super) builder: FlatBufferBuilder<'static>,
    pub(super) upserts: Vec<EntityPose>,
    pub(super) overrides: Vec<VisualOverride>,
    pub(super) plaintext: Vec<u8>,
    pub(super) ciphertext: Vec<u8>,
}

/// Borrowed inputs for one 30Hz `FrameDelta` publish (Room / cell / lod).
pub(super) struct FrameDeltaBatch<'a> {
    pub tick: u64,
    pub host_time_ms: u64,
    pub sim_tick: u64,
    pub scene_rev: u64,
    pub redundancy: u32,
    pub upserts: &'a [Entity],
    pub removes: &'a [u32],
    pub acked_intent_seq: &'a [u64],
    pub visual_overrides: &'a [VolatileVisualOverride],
}

/// Encode as FlatBuffers `FrameDelta`, sign outer domain-separated envelope into
/// `scratch.plaintext`, and AEAD-seal (`AeadKind::Frame`) into `scratch.ciphertext` (s-899).
///
/// Returns the sealed ciphertext slice on success; clears `scratch.ciphertext` on any error.
pub(super) fn encode_and_seal_frame_delta<'a>(
    key: &SigningKey,
    room_id: &str,
    room_aead: &host_server::room_aead::SharedRoomAead,
    batch: &FrameDeltaBatch<'_>,
    scratch: &'a mut FrameWireScratch,
) -> Result<&'a [u8], WireAeadError> {
    scratch.upserts.clear();
    scratch
        .upserts
        .extend(batch.upserts.iter().map(entity_to_pose));
    scratch.overrides.clear();
    scratch.overrides.extend(
        batch
            .visual_overrides
            .iter()
            .map(visual_override_from_proto),
    );

    let input = FrameDeltaInput {
        tick: batch.tick,
        host_time_ms: batch.host_time_ms,
        sim_tick: batch.sim_tick,
        scene_rev: batch.scene_rev,
        redundancy: batch.redundancy,
        upserts: &scratch.upserts,
        removes: batch.removes,
        acked_intent_seq: batch.acked_intent_seq,
        visual_overrides: &scratch.overrides,
    };
    if let Err(err) =
        encode_signed_frame_delta_into(key, &mut scratch.builder, &input, &mut scratch.plaintext)
    {
        log::warn!("FrameDelta encode/sign failed: {err}");
        scratch.plaintext.clear();
        scratch.ciphertext.clear();
        return Err(match err {
            alchemy_protocol::frame_delta::FrameDeltaError::PayloadTooLarge { len, max } => {
                WireAeadError::TooLarge { len, max }
            }
            _ => WireAeadError::CryptographicFailure,
        });
    }
    host_server::room_aead::seal_shared_into(
        room_aead,
        room_id,
        AeadKind::Frame,
        &scratch.plaintext,
        &mut scratch.ciphertext,
    )?;
    Ok(scratch.ciphertext.as_slice())
}

/// One planned cell / lod soft-put: `(cell, upserts, removes)`.
pub type CellSoftPut = ([i32; 3], Vec<Entity>, Vec<u32>);

/// Per-Room-frame fields shared by every cell / lod soft-put in one `put_signed_frame`.
pub(super) struct SoftPutCtx<'a> {
    pub key: &'a SigningKey,
    pub room_id: &'a str,
    pub room_aead: &'a host_server::room_aead::SharedRoomAead,
    pub stats: &'a PublishStats,
    pub tick: u64,
    pub host_time_ms: u64,
    pub sim_tick: u64,
    pub scene_rev: u64,
}

impl SoftPutCtx<'_> {
    /// Sign + encode + soft-seal a cell / lod FlatBuffers `FrameDelta` (`acked_intent_seq` and
    /// `visual_overrides` stay empty; s-1205 dedicated keys carry them) into reusable `scratch`.
    /// `None` on encode/AEAD failure.
    fn seal_frame_into<'a>(
        &self,
        upserts: &[Entity],
        removes: &[u32],
        scratch: &'a mut FrameWireScratch,
    ) -> Option<&'a [u8]> {
        let batch = FrameDeltaBatch {
            tick: self.tick,
            host_time_ms: self.host_time_ms,
            sim_tick: self.sim_tick,
            scene_rev: self.scene_rev,
            redundancy: 0,
            upserts,
            removes,
            acked_intent_seq: &[],
            visual_overrides: &[],
        };
        match encode_and_seal_frame_delta(self.key, self.room_id, self.room_aead, &batch, scratch) {
            Ok(env) => Some(env),
            Err(e) => {
                log::warn!(
                    "AEAD seal {:?} soft-failed (Room path kept): {e}",
                    AeadKind::Frame
                );
                None
            }
        }
    }
}

/// One cached cell / lod publisher + last-use stamp for clock LRU (x00c0).
pub(in crate::network_worker) struct CellPublisherEntry {
    pub_: zenoh::pubsub::Publisher<'static>,
    last_used: u64,
}

/// Pure LRU pick used by [`CellPublisherCache::evict_lru`] (Zenoh-free · x00c0).
pub(in crate::network_worker) fn pick_lru_victim<'a>(
    entries: impl IntoIterator<Item = (&'a [i32; 3], u64)>,
) -> Option<[i32; 3]> {
    entries
        .into_iter()
        .min_by_key(|(_, last_used)| *last_used)
        .map(|(cell, _)| *cell)
}

/// Evicts needed after a **successful** declare before insert (`len` → at most `cap - 1`).
pub(in crate::network_worker) fn lru_evicts_before_insert(current_len: usize, cap: usize) -> usize {
    if cap == 0 {
        return current_len;
    }
    current_len.saturating_sub(cap - 1)
}

/// Soft put for Spatial Interest cell frame (x00be/x00c0). Does not exit the process.
pub(super) fn put_soft(label: &str, pub_: &zenoh::pubsub::Publisher<'_>, bytes: &[u8]) -> bool {
    if let Err(e) = pub_.put(bytes).wait() {
        log::warn!("{label} soft-put failed (Room path kept): {e}");
        return false;
    }
    true
}

/// Shared occupied-id-set diff for keyframe / lod rosters (x00c7 · x0107).
///
/// `current_buckets` is the occupied roster per cell (consumed: upserts move into the plan);
/// `last_ids` is the last successfully published id set per cell. Every cell in either map
/// yields `(cell, upserts, removes)` where `removes` = ids in `last_ids[cell]` absent from
/// the current roster (sorted). Cells with neither upserts nor removes are skipped; cells
/// that became empty emit remove-only puts.
///
/// Guarantees: identical behavior for lod ([`plan_lod_soft_puts`]) and cell keyframe
/// ([`plan_cell_keyframe_puts`]). Non-guarantees: stable output order. The dirty path
/// ([`plan_cell_frame_buckets`]) is a different algorithm and stays separate.
pub(in crate::network_worker) fn plan_cell_roster_diff(
    mut current_buckets: HashMap<[i32; 3], Vec<Entity>>,
    last_ids: &HashMap<[i32; 3], HashSet<u32>>,
) -> Vec<CellSoftPut> {
    let current_ids: HashMap<[i32; 3], HashSet<u32>> = current_buckets
        .iter()
        .map(|(cell, ents)| (*cell, ents.iter().map(|e| e.id).collect()))
        .collect();
    let mut cells: HashSet<[i32; 3]> = current_buckets.keys().copied().collect();
    cells.extend(last_ids.keys().copied());
    let mut out = Vec::with_capacity(cells.len());
    for cell in cells {
        let upserts = current_buckets.remove(&cell).unwrap_or_default();
        let curr = current_ids.get(&cell);
        let mut removes = Vec::new();
        if let Some(prev) = last_ids.get(&cell) {
            for &id in prev {
                if !curr.is_some_and(|c| c.contains(&id)) {
                    removes.push(id);
                }
            }
        }
        removes.sort_unstable();
        if upserts.is_empty() && removes.is_empty() {
            continue;
        }
        out.push((cell, upserts, removes));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ent(id: u32) -> Entity {
        alchemy_protocol::entity_trs(
            id,
            0.0,
            0.0,
            0.0,
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            1.0,
            1.0,
            1.0,
            1.0,
        )
    }

    /// Roster diff: upserts move through, vacated ids become sorted removes, empty-both skipped.
    #[test]
    fn plan_cell_roster_diff_emits_upserts_exit_removes_and_vacated_cells() {
        let a = [0, 0, 0];
        let b = [1, 0, 0];
        let c = [2, 0, 0];
        let mut current = HashMap::new();
        current.insert(a, vec![ent(1), ent(2)]);
        let mut last: HashMap<[i32; 3], HashSet<u32>> = HashMap::new();
        last.insert(a, [2, 9, 3].into_iter().collect());
        last.insert(b, [7].into_iter().collect());
        let mut out = plan_cell_roster_diff(current, &last);
        out.sort_by_key(|(cell, _, _)| *cell);
        assert_eq!(out.len(), 2, "cell c is absent from both maps");
        assert_eq!(out[0].0, a);
        assert_eq!(
            out[0].1.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(out[0].2, vec![3, 9]);
        assert_eq!(out[1], (b, Vec::new(), vec![7]));
        assert!(out.iter().all(|(cell, _, _)| *cell != c));
        assert!(plan_cell_roster_diff(HashMap::new(), &HashMap::new()).is_empty());
    }

    #[test]
    fn encode_and_seal_frame_delta_reuses_scratch_and_roundtrips(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use alchemy_protocol::frame_delta::verify_and_decode_frame_delta;
        use alchemy_protocol::wire_aead::ROOM_KEY_LEN;
        use alchemy_protocol::wire_crypto::public_key_bytes;

        let host_key = SigningKey::from_bytes(&[7u8; 32]);
        let host_pub = public_key_bytes(&host_key);
        let room_aead = host_server::room_aead::shared_room_aead([9u8; ROOM_KEY_LEN], 3);
        let mut scratch = FrameWireScratch::default();

        let upserts1 = [ent(1), ent(2)];
        let overrides1 = [VolatileVisualOverride {
            component_id: 1,
            kind: 1,
            v0: 0.5,
            v1: 0.25,
            v2: 1.0,
        }];
        let b1 = FrameDeltaBatch {
            tick: 10,
            host_time_ms: 1000,
            sim_tick: 20,
            scene_rev: 3,
            redundancy: 0,
            upserts: &upserts1,
            removes: &[],
            acked_intent_seq: &[5],
            visual_overrides: &overrides1,
        };
        let env1 =
            encode_and_seal_frame_delta(&host_key, "room-s899", &room_aead, &b1, &mut scratch)?;
        let pt1 =
            host_server::room_aead::open_shared(&room_aead, "room-s899", AeadKind::Frame, env1)?;
        let dec1 = verify_and_decode_frame_delta(&host_pub, &pt1)?;
        assert_eq!(dec1.tick(), 10);
        assert_eq!(dec1.sim_tick(), 20);
        assert_eq!(dec1.scene_rev(), 3);
        assert_eq!(dec1.upserts().map(|v| v.len()), Some(2));
        let dec_ov = dec1.visual_overrides().map(|v| v.len());
        assert_eq!(dec_ov, Some(1));
        if let Some(ov) =
            dec1.visual_overrides()
                .and_then(|v| if v.is_empty() { None } else { Some(v.get(0)) })
        {
            assert_eq!(ov.component_id(), 1);
            assert_eq!(ov.kind(), 1);
            assert_eq!(ov.v0(), 0.5);
            assert_eq!(ov.v1(), 0.25);
            assert_eq!(ov.v2(), 1.0);
        }

        let pt_cap = scratch.plaintext.capacity();
        let ct_cap = scratch.ciphertext.capacity();
        let up_cap = scratch.upserts.capacity();
        let ov_cap = scratch.overrides.capacity();

        let b2 = FrameDeltaBatch {
            tick: 11,
            host_time_ms: 1016,
            sim_tick: 21,
            scene_rev: 3,
            redundancy: 0,
            upserts: &[],
            removes: &[2],
            acked_intent_seq: &[],
            visual_overrides: &[],
        };
        let env2 =
            encode_and_seal_frame_delta(&host_key, "room-s899", &room_aead, &b2, &mut scratch)?;
        let pt2 =
            host_server::room_aead::open_shared(&room_aead, "room-s899", AeadKind::Frame, env2)?;
        let dec2 = verify_and_decode_frame_delta(&host_pub, &pt2)?;
        assert_eq!(dec2.tick(), 11);
        assert_eq!(
            dec2.removes()
                .map(|v| v.iter().collect::<Vec<_>>())
                .unwrap_or_default(),
            vec![2]
        );
        assert!(scratch.plaintext.capacity() >= pt_cap);
        assert!(scratch.ciphertext.capacity() >= ct_cap);
        assert!(scratch.upserts.capacity() >= up_cap);
        assert!(scratch.overrides.capacity() >= ov_cap);
        Ok(())
    }
}
