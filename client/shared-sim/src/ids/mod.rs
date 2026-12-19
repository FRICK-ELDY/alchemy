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
mod tests;
