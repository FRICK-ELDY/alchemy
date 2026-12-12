//! Three-layer IDs — `StableUuid` / `WireSlotId` / `LocalSlotId` + `wire_to_local` (x00e4).
//!
//! Guarantees: type aliases matching roadmap §6; [`WireToLocal`] O(1) lookup by
//! dense `WireSlotId` index; Phase 1b [`crate::scene_store::EntityId`] coexistence
//! helpers (identity / low-32 Stable embed); reserved [`ROOT_UUID`] /
//! [`TRASH_UUID`] / [`TRASH_ENTITY_ID`] / [`SLOT_ABSENT`]; bind rejects reserved
//! ids; forward/reverse inconsistency is never auto-repaired.
//! Non-guarantees: PROTOCOL_PIN / EditProposal `entity_id: u32` rewrite; Save /
//! Spatial VCS schema switch to StableUuid; SparseSet key migration off
//! `EntityId`; host / SceneStore ownership of [`WireToLocal`] on the live path
//! (skeleton only — wire when WireSlotId is distributed); freelist compaction;
//! cross-host wire reuse policy.
//!
//! # Caller contract (id bounds)
//!
//! [`WireToLocal`] grows `by_wire` / `by_local` to `max(id)+1` (dense `Vec`; not
//! hash-backed like [`crate::scene_store::SparseSet`]). Ids must be **host/quarantine-bounded**.
//! Huge or near-[`SLOT_ABSENT`] ids can OOM via Vec grow — this module does not
//! invent a numeric ceiling; the live gate must. Note (#504): user-root ids start at
//! `0x1000_0000`, so wiring `bind_identity` on that band would hit the same ~1 GiB
//! cost; revisit before the live path uses `WireToLocal`.
//!
//! # Coexistence (1b `entity_id` ↔ 1c layers)
//!
//! | Layer | Role now | Role later |
//! |:---|:---|:---|
//! | [`crate::scene_store::EntityId`] | SparseSet / edit / Manifest key | retires as sparse key once StableUuid path lands |
//! | [`WireSlotId`] | session 30Hz index (may equal entity id) | host-distributed; distinct from persist id |
//! | [`LocalSlotId`] | Arena / SimPatch row index | may diverge from wire after remap |
//! | [`StableUuid`] | persist / VCS / undo world id (skeleton) | SparseSet / CrdtOp node key |
//!
//! During this slice, live edit and PROTOCOL_PIN keep `entity_id: u32`. Bind
//! tables via [`WireToLocal::bind_identity`] for 1b nodes; do not bump pin.
//! Host/SceneStore do **not** hold a [`WireToLocal`] yet (additive skeleton).

#![forbid(unsafe_code)]

use std::collections::HashMap;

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
///   `HashMap` tier (O(1) lookup, zero dense `Vec` OOM risk).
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

#[inline]
pub const fn entity_id_from_wire(wire: WireSlotId) -> Option<u32> {
    if wire == SLOT_ABSENT || wire == TRASH_ENTITY_ID {
        None
    } else {
        Some(wire)
    }
}

#[inline]
const fn is_reserved_slot(id: u32) -> bool {
    id == SLOT_ABSENT || id == TRASH_ENTITY_ID
}

/// Upper bound for dense O(1) `Vec` indexing in [`WireToLocal`] (S26).
pub const WIRE_TO_LOCAL_DENSE_LIMIT: u32 = 65_536;
/// Dedicated O(1) band for `user_root` entity IDs (`0x1000_0000..0x1000_0100`) so binding
/// user roots never triggers a ~1 GiB dense `Vec` allocation (S26 / #504).
pub const USER_ROOT_BAND_START: u32 = 0x1000_0000;
pub const USER_ROOT_BAND_LEN: usize = 256;

/// O(1) `WireSlotId → LocalSlotId` table with 3-tier storage:
/// - dense `Vec` for `id < WIRE_TO_LOCAL_DENSE_LIMIT` (`0..65536`)
/// - dedicated O(1) band for `user_root` IDs (`0x1000_0000..+256`)
/// - sparse `HashMap` overflow for any other high IDs (zero OOM risk · S26).
#[derive(Clone, Debug, Default)]
pub struct WireToLocal {
    /// Indexed by `WireSlotId as usize` for `id < WIRE_TO_LOCAL_DENSE_LIMIT`; [`SLOT_ABSENT`] = unbound.
    by_wire: Vec<LocalSlotId>,
    /// Indexed by `LocalSlotId as usize` for `id < WIRE_TO_LOCAL_DENSE_LIMIT`; [`SLOT_ABSENT`] = unbound.
    by_local: Vec<WireSlotId>,
    /// Dedicated O(1) band for `user_root` wire/local slots (`0x1000_0000..+256` · S26).
    user_root_by_wire: Vec<LocalSlotId>,
    user_root_by_local: Vec<WireSlotId>,
    /// Sparse overflow for any other high IDs (`>= WIRE_TO_LOCAL_DENSE_LIMIT` outside user_root band).
    sparse_by_wire: HashMap<WireSlotId, LocalSlotId>,
    sparse_by_local: HashMap<LocalSlotId, WireSlotId>,
    /// Persist / VCS prep — not on the 30Hz dirty path.
    stable_to_wire: HashMap<StableUuid, WireSlotId>,
    wire_to_stable: HashMap<WireSlotId, StableUuid>,
}

/// Bind / unbind errors for [`WireToLocal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdMapError {
    /// `wire` or `local` is [`SLOT_ABSENT`].
    AbsentSentinel,
    /// `wire` or `local` is [`TRASH_ENTITY_ID`] (virtual parent, not an Arena row).
    ReservedId,
    /// `wire` already mapped to a different local.
    WireTaken,
    /// `local` already mapped to a different wire.
    LocalTaken,
    /// `stable` already mapped to a different wire.
    StableTaken,
    /// `wire` already has a different StableUuid.
    StableConflict,
    /// Forward and reverse maps disagree (corrupt / partial state).
    Inconsistent,
}

impl WireToLocal {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    fn user_root_offset(id: u32) -> Option<usize> {
        let off = id.checked_sub(USER_ROOT_BAND_START)? as usize;
        (off < USER_ROOT_BAND_LEN).then_some(off)
    }

    /// O(1) wire → local. Missing / unbound → `None`.
    #[inline]
    pub fn get(&self, wire: WireSlotId) -> Option<LocalSlotId> {
        let slot = if wire < WIRE_TO_LOCAL_DENSE_LIMIT {
            self.by_wire.get(wire as usize).copied()?
        } else if let Some(off) = Self::user_root_offset(wire) {
            self.user_root_by_wire.get(off).copied()?
        } else {
            self.sparse_by_wire.get(&wire).copied()?
        };
        if slot == SLOT_ABSENT {
            None
        } else {
            Some(slot)
        }
    }

    /// O(1) local → wire (reverse).
    #[inline]
    pub fn wire_of(&self, local: LocalSlotId) -> Option<WireSlotId> {
        let wire = if local < WIRE_TO_LOCAL_DENSE_LIMIT {
            self.by_local.get(local as usize).copied()?
        } else if let Some(off) = Self::user_root_offset(local) {
            self.user_root_by_local.get(off).copied()?
        } else {
            self.sparse_by_local.get(&local).copied()?
        };
        if wire == SLOT_ABSENT {
            None
        } else {
            Some(wire)
        }
    }

    /// Persist-side lookup (HashMap; not the 30Hz hot path).
    #[inline]
    pub fn wire_of_stable(&self, stable: StableUuid) -> Option<WireSlotId> {
        self.stable_to_wire.get(&stable).copied()
    }

    #[inline]
    pub fn stable_of_wire(&self, wire: WireSlotId) -> Option<StableUuid> {
        self.wire_to_stable.get(&wire).copied()
    }

    /// Resolve wire → local in one hop (API name from roadmap §3.1 / §6).
    #[inline]
    pub fn wire_to_local(&self, wire: WireSlotId) -> Option<LocalSlotId> {
        self.get(wire)
    }

    /// Bind wire ↔ local. Idempotent when the same pair is already consistent.
    ///
    /// Never auto-repairs a broken reverse/forward half — returns
    /// [`IdMapError::Inconsistent`] instead.
    pub fn bind(&mut self, wire: WireSlotId, local: LocalSlotId) -> Result<(), IdMapError> {
        Self::reject_reserved(wire, local)?;

        let forward = self.get(wire);
        let reverse = self.wire_of(local);

        match (forward, reverse) {
            (Some(existing_local), Some(existing_wire)) => {
                if existing_local == local && existing_wire == wire {
                    return Ok(());
                }
                if existing_local != local {
                    return Err(IdMapError::WireTaken);
                }
                // forward matches requested local, reverse points elsewhere
                Err(IdMapError::Inconsistent)
            }
            (Some(existing_local), None) => {
                if existing_local != local {
                    return Err(IdMapError::WireTaken);
                }
                // forward ok, reverse missing
                Err(IdMapError::Inconsistent)
            }
            (None, Some(existing_wire)) => {
                if existing_wire != wire {
                    return Err(IdMapError::LocalTaken);
                }
                // reverse claims this wire, forward missing
                Err(IdMapError::Inconsistent)
            }
            (None, None) => {
                self.set_wire(wire, local);
                self.set_local(local, wire);
                Ok(())
            }
        }
    }

    /// 1b bridge: `wire == local == entity_id` (numeric identity).
    pub fn bind_identity(&mut self, entity_id: u32) -> Result<(), IdMapError> {
        self.bind(
            wire_from_entity_id(entity_id),
            local_from_entity_id(entity_id),
        )
    }

    /// Bind wire ↔ local and attach a StableUuid (persist ledger prep).
    ///
    /// Rejects [`ROOT_UUID`] / [`TRASH_UUID`] — both are virtual (world root /
    /// trash), not sparse/persist node identities.
    pub fn bind_with_stable(
        &mut self,
        wire: WireSlotId,
        local: LocalSlotId,
        stable: StableUuid,
    ) -> Result<(), IdMapError> {
        Self::reject_reserved(wire, local)?;
        if stable == ROOT_UUID || stable == TRASH_UUID {
            return Err(IdMapError::ReservedId);
        }
        if let Some(existing) = self.wire_of_stable(stable) {
            if existing != wire {
                return Err(IdMapError::StableTaken);
            }
        }
        if let Some(existing) = self.stable_of_wire(wire) {
            if existing != stable {
                return Err(IdMapError::StableConflict);
            }
        }
        self.bind(wire, local)?;
        self.stable_to_wire.insert(stable, wire);
        self.wire_to_stable.insert(wire, stable);
        Ok(())
    }

    /// Remove wire ↔ local (and any stable link on that wire).
    pub fn unbind(&mut self, wire: WireSlotId) -> Option<LocalSlotId> {
        let local = self.get(wire)?;
        self.clear_wire(wire);
        if self.wire_of(local) == Some(wire) {
            self.clear_local(local);
        }
        if let Some(stable) = self.wire_to_stable.remove(&wire) {
            self.stable_to_wire.remove(&stable);
        }
        Some(local)
    }

    #[inline]
    pub fn len_wire_capacity(&self) -> usize {
        self.by_wire.len()
    }

    #[inline]
    fn reject_reserved(wire: WireSlotId, local: LocalSlotId) -> Result<(), IdMapError> {
        if wire == SLOT_ABSENT || local == SLOT_ABSENT {
            return Err(IdMapError::AbsentSentinel);
        }
        if is_reserved_slot(wire) || is_reserved_slot(local) {
            return Err(IdMapError::ReservedId);
        }
        Ok(())
    }

    fn set_wire(&mut self, wire: WireSlotId, local: LocalSlotId) {
        if wire < WIRE_TO_LOCAL_DENSE_LIMIT {
            let need = wire as usize + 1;
            if self.by_wire.len() < need {
                self.by_wire.resize(need, SLOT_ABSENT);
            }
            self.by_wire[wire as usize] = local;
        } else if let Some(off) = Self::user_root_offset(wire) {
            let need = off + 1;
            if self.user_root_by_wire.len() < need {
                self.user_root_by_wire.resize(need, SLOT_ABSENT);
            }
            self.user_root_by_wire[off] = local;
        } else {
            self.sparse_by_wire.insert(wire, local);
        }
    }

    fn set_local(&mut self, local: LocalSlotId, wire: WireSlotId) {
        if local < WIRE_TO_LOCAL_DENSE_LIMIT {
            let need = local as usize + 1;
            if self.by_local.len() < need {
                self.by_local.resize(need, SLOT_ABSENT);
            }
            self.by_local[local as usize] = wire;
        } else if let Some(off) = Self::user_root_offset(local) {
            let need = off + 1;
            if self.user_root_by_local.len() < need {
                self.user_root_by_local.resize(need, SLOT_ABSENT);
            }
            self.user_root_by_local[off] = wire;
        } else {
            self.sparse_by_local.insert(local, wire);
        }
    }

    fn clear_wire(&mut self, wire: WireSlotId) {
        if wire < WIRE_TO_LOCAL_DENSE_LIMIT {
            if let Some(slot) = self.by_wire.get_mut(wire as usize) {
                *slot = SLOT_ABSENT;
            }
        } else if let Some(off) = Self::user_root_offset(wire) {
            if let Some(slot) = self.user_root_by_wire.get_mut(off) {
                *slot = SLOT_ABSENT;
            }
        } else {
            self.sparse_by_wire.remove(&wire);
        }
    }

    fn clear_local(&mut self, local: LocalSlotId) {
        if local < WIRE_TO_LOCAL_DENSE_LIMIT {
            if let Some(slot) = self.by_local.get_mut(local as usize) {
                *slot = SLOT_ABSENT;
            }
        } else if let Some(off) = Self::user_root_offset(local) {
            if let Some(slot) = self.user_root_by_local.get_mut(off) {
                *slot = SLOT_ABSENT;
            }
        } else {
            self.sparse_by_local.remove(&local);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_to_local_o1_bind_get_unbind() {
        let mut map = WireToLocal::new();
        assert_eq!(map.wire_to_local(7), None);
        map.bind(7, 3).expect("bind");
        assert_eq!(map.wire_to_local(7), Some(3));
        assert_eq!(map.wire_of(3), Some(7));
        assert_eq!(map.unbind(7), Some(3));
        assert_eq!(map.wire_to_local(7), None);
        assert_eq!(map.wire_of(3), None);
    }

    #[test]
    fn bind_rejects_absent_trash_and_conflicts() {
        let mut map = WireToLocal::new();
        assert_eq!(map.bind(SLOT_ABSENT, 1), Err(IdMapError::AbsentSentinel));
        assert_eq!(map.bind(1, SLOT_ABSENT), Err(IdMapError::AbsentSentinel));
        assert_eq!(map.bind(TRASH_ENTITY_ID, 1), Err(IdMapError::ReservedId));
        assert_eq!(map.bind(1, TRASH_ENTITY_ID), Err(IdMapError::ReservedId));
        assert_eq!(
            map.bind_identity(TRASH_ENTITY_ID),
            Err(IdMapError::ReservedId)
        );
        map.bind(1, 10).unwrap();
        assert_eq!(map.bind(1, 11), Err(IdMapError::WireTaken));
        assert_eq!(map.bind(2, 10), Err(IdMapError::LocalTaken));
        assert!(map.bind(1, 10).is_ok());
    }

    #[test]
    fn bind_rejects_inconsistent_forward_or_reverse() {
        let mut map = WireToLocal::new();
        map.bind(1, 10).unwrap();
        // Corrupt reverse only: clear reverse, leave forward.
        map.by_local[10] = SLOT_ABSENT;
        assert_eq!(map.bind(1, 10), Err(IdMapError::Inconsistent));

        let mut map = WireToLocal::new();
        map.bind(1, 10).unwrap();
        // Corrupt forward only: clear forward, leave reverse.
        map.by_wire[1] = SLOT_ABSENT;
        assert_eq!(map.bind(1, 10), Err(IdMapError::Inconsistent));
    }

    #[test]
    fn identity_coexistence_with_entity_id() {
        let mut map = WireToLocal::new();
        map.bind_identity(42).unwrap();
        assert_eq!(map.wire_to_local(wire_from_entity_id(42)), Some(42));
        assert_eq!(entity_id_from_wire(42), Some(42));
        assert_eq!(entity_id_from_wire(TRASH_ENTITY_ID), None);
        assert_eq!(local_from_entity_id(42), 42);
    }

    #[test]
    fn stable_embed_roundtrip_and_trash_not_embed() {
        assert_eq!(stable_from_entity_id(99), 99);
        assert_eq!(entity_id_from_stable_embed(99), Some(99));
        assert_eq!(entity_id_from_stable_embed(ROOT_UUID), Some(0));
        assert_eq!(entity_id_from_stable_embed(TRASH_UUID), None);
        assert_eq!(
            entity_id_from_stable_embed(stable_from_entity_id(SLOT_ABSENT)),
            None
        );
        assert_eq!(TRASH_ENTITY_ID, (TRASH_UUID & 0xFFFF_FFFF) as u32);
        assert_ne!(stable_from_entity_id(TRASH_ENTITY_ID), TRASH_UUID);
    }

    #[test]
    fn bind_with_stable_and_lookup() {
        let mut map = WireToLocal::new();
        let stable = stable_from_entity_id(5);
        map.bind_with_stable(5, 5, stable).unwrap();
        assert_eq!(map.wire_of_stable(stable), Some(5));
        assert_eq!(map.stable_of_wire(5), Some(stable));
        assert_eq!(map.wire_to_local(5), Some(5));
        map.unbind(5);
        assert_eq!(map.wire_of_stable(stable), None);
        assert_eq!(map.stable_of_wire(5), None);
    }

    #[test]
    fn stable_taken_and_stable_conflict_are_distinct() {
        let mut map = WireToLocal::new();
        let s1 = stable_from_entity_id(1);
        let s2 = stable_from_entity_id(2);
        map.bind_with_stable(1, 1, s1).unwrap();
        // same stable → different wire
        assert_eq!(map.bind_with_stable(2, 2, s1), Err(IdMapError::StableTaken));
        // same wire → different stable
        assert_eq!(
            map.bind_with_stable(1, 1, s2),
            Err(IdMapError::StableConflict)
        );
        assert_eq!(
            map.bind_with_stable(3, 3, TRASH_UUID),
            Err(IdMapError::ReservedId)
        );
        assert_eq!(
            map.bind_with_stable(3, 3, ROOT_UUID),
            Err(IdMapError::ReservedId)
        );
    }

    #[test]
    fn migration_path_1b_entity_still_resolves_via_identity_map() {
        // Documents coexistence: existing edit/Manifest entity_id path keeps
        // working while WireToLocal is populated with identity bindings.
        let entity_ids: &[u32] = &[1, 2, 10, 100];
        let mut map = WireToLocal::new();
        for &id in entity_ids {
            map.bind_identity(id).unwrap();
            map.bind_with_stable(
                wire_from_entity_id(id),
                local_from_entity_id(id),
                stable_from_entity_id(id),
            )
            .unwrap();
        }
        for &id in entity_ids {
            let wire = wire_from_entity_id(id);
            let local = map.wire_to_local(wire).expect("mapped");
            assert_eq!(local, local_from_entity_id(id));
            assert_eq!(map.stable_of_wire(wire), Some(stable_from_entity_id(id)));
        }
        // PROTOCOL_PIN / edit contract: entity_id remains the live key — map is
        // additive, not a wire schema break.
        assert_eq!(entity_id_from_wire(10), Some(10));
    }

    #[test]
    fn peer_component_ids_never_collide_across_distinct_actors_s19() {
        let mut seen = std::collections::HashSet::new();
        for seq in 1..=100u32 {
            let a = make_peer_component_id(0x0000_0001_0000_000A, seq);
            let b = make_peer_component_id(0x0000_0002_0000_000B, seq);
            assert_ne!(a, 0);
            assert_ne!(b, 0);
            assert!(seen.insert(a), "collision for peer A seq={seq}");
            assert!(seen.insert(b), "collision for peer B seq={seq}");
        }
        assert_eq!(seen.len(), 200);
        // Zero sequence is clamped to 1 so ComponentId is always non-zero.
        assert_ne!(make_peer_component_id(0, 0), 0);
    }

    #[test]
    fn stable_uuid_bytes_roundtrip_s19() {
        let id = stable_from_entity_id(42);
        let bytes = stable_uuid_to_bytes(id);
        assert_eq!(stable_uuid_from_bytes(bytes), id);
        assert_eq!(
            entity_id_from_stable_embed(stable_uuid_from_bytes(bytes)),
            Some(42)
        );
    }

    #[test]
    fn s26_wire_to_local_user_root_band_avoids_dense_oom() {
        let mut map = WireToLocal::new();
        let user_root_0 = USER_ROOT_BAND_START;
        let user_root_15 = USER_ROOT_BAND_START + 15;
        let high_sparse = 0x2000_0042;

        map.bind_identity(user_root_0).expect("bind user_root_0");
        map.bind(user_root_15, 7).expect("bind user_root_15");
        map.bind_identity(high_sparse).expect("bind high_sparse");

        // Dense table must stay tiny (0 bytes for high/user_root IDs — never ~1 GiB).
        assert_eq!(map.len_wire_capacity(), 0);
        assert_eq!(map.get(user_root_0), Some(user_root_0));
        assert_eq!(map.wire_of(user_root_0), Some(user_root_0));
        assert_eq!(map.get(user_root_15), Some(7));
        assert_eq!(map.wire_of(7), Some(user_root_15));
        assert_eq!(map.get(high_sparse), Some(high_sparse));
        assert_eq!(map.wire_of(high_sparse), Some(high_sparse));

        assert_eq!(map.unbind(user_root_0), Some(user_root_0));
        assert_eq!(map.get(user_root_0), None);
        assert_eq!(map.wire_of(user_root_0), None);
        assert_eq!(map.unbind(user_root_15), Some(7));
        assert_eq!(map.get(user_root_15), None);
        assert_eq!(map.wire_of(7), None);
        assert_eq!(map.unbind(high_sparse), Some(high_sparse));
        assert_eq!(map.get(high_sparse), None);
        assert_eq!(map.wire_of(high_sparse), None);

        // Boundary checks: dense ceiling (65535 vs 65536) and user_root band end.
        let dense_last = WIRE_TO_LOCAL_DENSE_LIMIT - 1;
        let sparse_first = WIRE_TO_LOCAL_DENSE_LIMIT;
        let past_user_root = USER_ROOT_BAND_START + USER_ROOT_BAND_LEN as u32;
        map.bind_identity(sparse_first).expect("bind sparse_first");
        map.bind_identity(past_user_root)
            .expect("bind past_user_root");
        assert_eq!(map.len_wire_capacity(), 0);
        map.bind_identity(dense_last).expect("bind dense_last");
        assert_eq!(map.len_wire_capacity(), WIRE_TO_LOCAL_DENSE_LIMIT as usize);
        assert_eq!(map.get(sparse_first), Some(sparse_first));
        assert_eq!(map.get(past_user_root), Some(past_user_root));
        assert_eq!(map.get(dense_last), Some(dense_last));
    }

    #[test]
    fn s28_peer_entity_ids_never_collide_and_stay_disjoint_from_reserved_bands() {
        let mut seen = std::collections::HashSet::new();
        for seq in 1..=200u32 {
            let a = make_peer_entity_id(0x0000_0001_0000_000A, seq);
            let b = make_peer_entity_id(0x0000_0002_0000_000B, seq);
            for id in [a, b] {
                assert_ne!(id, 0);
                assert_ne!(id, TRASH_ENTITY_ID);
                assert_ne!(id, SLOT_ABSENT);
                assert!(id >= PEER_ENTITY_BAND_START);
                assert!(id < USER_ROOT_BAND_START);
                assert!(seen.insert(id), "collision for peer entity id {id:#x}");
            }
        }
        assert_eq!(seen.len(), 400);
        // Uniform 1..=4095 cycle: no consecutive wrap collisions at 0/1 or 4095/4096.
        assert_eq!(make_peer_entity_id(7, 0) & 0x0FFF, 1);
        assert_eq!(make_peer_entity_id(7, 1) & 0x0FFF, 2);
        assert_eq!(make_peer_entity_id(7, 4094) & 0x0FFF, 4095);
        assert_eq!(make_peer_entity_id(7, 4095) & 0x0FFF, 1);
        assert_ne!(make_peer_entity_id(7, 4095), make_peer_entity_id(7, 4096));
    }
}
