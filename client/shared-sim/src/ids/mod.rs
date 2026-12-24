//! Three-layer IDs — `StableUuid` / `WireSlotId` / `LocalSlotId` + `WireToLocal` (x00e4 / S26 / s-1123).
//!
//! Guarantees:
//! - Type aliases matching roadmap §6 (`StableUuid`, `WireSlotId`, `LocalSlotId`).
//! - [`WireToLocal`] 3-tier O(1) lookup (`0..65536` dense `Vec`, `0x1000_0000..+256` dedicated
//!   `user_root` band, sparse `HashMap` overflow for arbitrary high IDs) with a structural total
//!   entry cap (`max_entries`, default [`WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES`]) enforced fail-closed
//!   across all three tiers so high IDs or malicious floods cannot trigger dense OOM or unbounded
//!   `HashMap` growth.
//! - Phase 1b [`crate::scene_store::EntityId`] coexistence helpers (identity / low-32 Stable embed);
//!   reserved [`ROOT_UUID`] / [`TRASH_UUID`] / [`TRASH_ENTITY_ID`] / [`SLOT_ABSENT`]; bind rejects
//!   reserved IDs; forward/reverse inconsistency is never auto-repaired.
//! - Live production wiring in `host-server` (`SimPatch` remapping and 30Hz dirty wire conversion).
//!
//! Non-guarantees:
//! - `PROTOCOL_PIN` / `EditProposal.entity_id: u32` breaking rewrite; Save / Spatial VCS schema
//!   switch to `StableUuid`; SparseSet key migration off `EntityId`.
//! - Cross-host `WireSlotId` persistence or mid-session freelist compaction.
//!
//! # Coexistence (1b `entity_id` ↔ 1c layers)
//!
//! | Layer | Role now | Role later |
//! |:---|:---|:---|
//! | [`crate::scene_store::EntityId`] | SparseSet / edit / Manifest key | retires as sparse key once StableUuid path lands |
//! | [`WireSlotId`] | session 30Hz index (mapped via [`WireToLocal`] on host) | host-distributed; distinct from persist id |
//! | [`LocalSlotId`] | Arena / SimPatch dense row index | may diverge from wire after remap |
//! | [`StableUuid`] | persist / VCS / undo world id (skeleton) | SparseSet / CrdtOp node key |

#![forbid(unsafe_code)]

mod wire_to_local;

pub use wire_to_local::{
    IdMapError, WireToLocal, USER_ROOT_BAND_LEN, USER_ROOT_BAND_START,
    WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES, WIRE_TO_LOCAL_DENSE_LIMIT,
};

/// External / Scene Store / Spatial VCS / Undo world-stable id (roadmap §6).
pub type StableUuid = u128;

/// Host-epoch session index for high-frequency wire (30Hz dirty, 4-byte).
pub type WireSlotId = u32;

/// Per-peer Sim Arena / dense execution row index (`wire_to_local` target).
///
/// Owned here so Scene Store patches and Arena share one definition (breaks the
/// Phase 1b `u32` alias doc cycle).
pub type LocalSlotId = u32;

/// World-root StableUuid (not a sparse Scene Store row).
pub const ROOT_UUID: StableUuid = 0;

/// Virtual trash StableUuid (roadmap §6). Logical delete = MoveNode here.
pub const TRASH_UUID: StableUuid = 0xFFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFF_FFFE;

/// Phase 1b wire / sparse key for the virtual trash parent (`TRASH_UUID` low 32).
///
/// Not a SparseSet row and **not** a valid [`WireToLocal`] bind target.
pub const TRASH_ENTITY_ID: u32 = (TRASH_UUID & 0xFFFF_FFFF) as u32;

/// Wire / local absent sentinel (`WireToLocal` empty slots) and reserved id — never a valid bind target.
///
/// Reserved id: [`crate::scene_store::SparseSet`] rejects this key (`u32::MAX`).
pub const SLOT_ABSENT: u32 = u32::MAX;

/// Phase 1b embed: `entity_id` in the low 32 bits, high bits zero.
///
/// Not used for [`TRASH_UUID`] (full sentinel). Callers that need trash must
/// compare against `TRASH_UUID` directly.
#[inline]
pub const fn stable_from_entity_id(entity_id: u32) -> StableUuid {
    entity_id as StableUuid
}

/// Canonical 16-byte big-endian representation of a [`StableUuid`] (S19).
#[inline]
pub const fn stable_uuid_to_bytes(id: StableUuid) -> [u8; 16] {
    id.to_be_bytes()
}

/// Parse a [`StableUuid`] from its canonical 16-byte big-endian representation (S19).
#[inline]
pub const fn stable_uuid_from_bytes(bytes: [u8; 16]) -> StableUuid {
    u128::from_be_bytes(bytes)
}

/// Compose a deterministic, peer-namespaced, non-zero [`crate::scene_store::ComponentId`] (S19).
///
/// Layout: `(actor_id_lo32 << 32) | seq_nonzero`
/// - Upper 32 bits: low 32 bits of `actor_id` (derived from Room Token `sub` via `actor_id_from_sub`).
/// - Lower 32 bits: monotonic per-peer sequence (`0` is mapped to `1` so the ID is never `0`).
///
/// Guarantees: two distinct peers with different `actor_id_lo32` will never propose colliding
/// `ComponentId`s even when sending concurrent `AttachComponent` proposals.
#[inline]
pub const fn make_peer_component_id(actor_id: u64, local_seq: u32) -> u64 {
    let hi = (actor_id & 0xFFFF_FFFF) << 32;
    let lo = if local_seq == 0 { 1 } else { local_seq } as u64;
    hi | lo
}

/// Start of the peer-namespaced [`crate::scene_store::EntityId`] band (`0x0100_0000..=0x01FF_FFFF` · S28).
///
/// Strictly disjoint from:
/// - `0` (world root)
/// - `1..0x00FF_FFFF` (author-assigned / low dense manifest IDs)
/// - `0x1000_0000..` ([`USER_ROOT_BAND_START`] user roots)
/// - [`TRASH_ENTITY_ID`] and [`SLOT_ABSENT`]
pub const PEER_ENTITY_BAND_START: u32 = 0x0100_0000;

/// Compose a deterministic, peer-namespaced, non-zero [`crate::scene_store::EntityId`] for
/// collision-free pipelined `CreateNode` proposals under high RTT (S28).
///
/// Layout (`0x0100_0001..=0x01FF_FFFF`, 24-bit disjoint payload):
/// - Bits `24..31`: `0x01` band marker (guarantees `>= 0x0100_0000` and `< USER_ROOT_BAND_START`)
/// - Bits `12..23`: 12-bit peer partition derived from `actor_id` (`(actor_id as u32) & 0x0FFF`)
/// - Bits `0..11`: 12-bit monotonic per-peer sequence cycling uniformly over `1..=4095`
///   via `(local_seq % 4095) + 1` (zero back-to-back wrap collisions)
///
/// Guarantees & Caller notes:
/// - Never returns `0`, [`TRASH_ENTITY_ID`], [`SLOT_ABSENT`], or any ID inside [`USER_ROOT_BAND_START`].
/// - Two distinct peers whose `(actor_id & 0x0FFF)` differ will never collide on pipelined `CreateNode`.
/// - Because the peer partition is 12-bit (4096 buckets), callers in large rooms should still probe
///   against currently live `SceneStore` IDs before proposing (same contract as `alloc_component_id`).
/// - IDs in this band exceed [`WIRE_TO_LOCAL_DENSE_LIMIT`] and route through [`WireToLocal`]'s sparse
///   `HashMap` tier (O(1) lookup, zero dense `Vec` OOM risk, bounded by `max_entries`).
///
/// **Production wiring (P2-2):** not used by the live `CreateNode` path. Clients must send
/// `new_entity_id = 0`; the host assigns IDs in `prepare_create_node` / `alloc_next_entity_id`.
/// Enabling peer-proposed IDs needs host validation + wire contract changes — out of scope for P2-2.
#[inline]
pub const fn make_peer_entity_id(actor_id: u64, local_seq: u32) -> u32 {
    let peer_part = ((actor_id as u32) & 0x0FFF) << 12;
    let seq_part = (local_seq % 4095) + 1;
    PEER_ENTITY_BAND_START | peer_part | seq_part
}

/// Inverse of [`stable_from_entity_id`] when high 96 bits are zero.
///
/// Returns `None` for non-embed uuids (including [`TRASH_UUID`]) and for
/// [`SLOT_ABSENT`]-shaped low bits (`u32::MAX`).
#[inline]
pub const fn entity_id_from_stable_embed(stable: StableUuid) -> Option<u32> {
    if stable > u32::MAX as StableUuid {
        return None;
    }
    let id = stable as u32;
    if id == SLOT_ABSENT {
        None
    } else {
        Some(id)
    }
}

/// 1b coexistence: wire slot equals Manifest / edit `entity_id`.
#[inline]
pub const fn wire_from_entity_id(entity_id: u32) -> WireSlotId {
    entity_id
}

/// 1b coexistence: Arena local equals `entity_id` (Scene Store → SimPatch path).
#[inline]
pub const fn local_from_entity_id(entity_id: u32) -> LocalSlotId {
    entity_id
}

/// Convert a [`WireSlotId`] back to an `EntityId`, rejecting reserved sentinels.
#[inline]
pub const fn entity_id_from_wire(wire: WireSlotId) -> Option<u32> {
    if wire == SLOT_ABSENT || wire == TRASH_ENTITY_ID {
        None
    } else {
        Some(wire)
    }
}

#[inline]
pub(super) const fn is_reserved_slot(id: u32) -> bool {
    id == SLOT_ABSENT || id == TRASH_ENTITY_ID
}

#[cfg(test)]
mod tests;
