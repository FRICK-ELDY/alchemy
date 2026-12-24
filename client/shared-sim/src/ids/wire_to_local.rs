//! Three-tier O(1) `WireSlotId ↔ LocalSlotId` table with explicit total entry cap (s-1123).
//!
//! Guarantees:
//! - O(1) forward/reverse lookup with zero dense allocation for `user_root` (`0x1000_0000..+256`)
//!   and arbitrary high sparse IDs (`>= WIRE_TO_LOCAL_DENSE_LIMIT`).
//! - Structural total entry cap (`max_entries`, default [`WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES`])
//!   enforced fail-closed across all three storage tiers so unbounded high-ID injection cannot OOM.
//! - Reserved IDs ([`SLOT_ABSENT`], [`TRASH_ENTITY_ID`]) are rejected without mutating state.
//! - Forward/reverse inconsistencies are never silently auto-repaired.
//!
//! Non-guarantees: cross-host wire slot persistence; freelist compaction mid-session.

use std::collections::HashMap;

use super::{
    is_reserved_slot, local_from_entity_id, wire_from_entity_id, LocalSlotId, StableUuid,
    WireSlotId, ROOT_UUID, SLOT_ABSENT, TRASH_UUID,
};

/// Upper bound for dense O(1) `Vec` indexing in [`WireToLocal`] (S26).
pub const WIRE_TO_LOCAL_DENSE_LIMIT: u32 = 65_536;

/// Default total bound-entry cap for [`WireToLocal`] (aligned with [`WIRE_TO_LOCAL_DENSE_LIMIT`] · s-1123).
pub const WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES: usize = WIRE_TO_LOCAL_DENSE_LIMIT as usize;

/// Dedicated O(1) band for `user_root` entity IDs (`0x1000_0000..0x1000_0100`) so binding
/// user roots never triggers a ~1 GiB dense `Vec` allocation (S26 / #504).
pub const USER_ROOT_BAND_START: u32 = 0x1000_0000;

/// Length of the dedicated `user_root` band in [`WireToLocal`].
pub const USER_ROOT_BAND_LEN: usize = 256;

/// O(1) `WireSlotId → LocalSlotId` table with 3-tier storage and explicit total entry cap:
/// - dense `Vec` for `id < WIRE_TO_LOCAL_DENSE_LIMIT` (`0..65536`)
/// - dedicated O(1) band for `user_root` IDs (`0x1000_0000..+256`)
/// - sparse `HashMap` overflow for any other high IDs (bounded by `max_entries` · s-1123).
#[derive(Clone, Debug)]
pub struct WireToLocal {
    /// Indexed by `WireSlotId as usize` for `id < WIRE_TO_LOCAL_DENSE_LIMIT`; [`SLOT_ABSENT`] = unbound.
    pub(super) by_wire: Vec<LocalSlotId>,
    /// Indexed by `LocalSlotId as usize` for `id < WIRE_TO_LOCAL_DENSE_LIMIT`; [`SLOT_ABSENT`] = unbound.
    pub(super) by_local: Vec<WireSlotId>,
    /// Dedicated O(1) band for `user_root` wire/local slots (`0x1000_0000..+256` · S26).
    pub(super) user_root_by_wire: Vec<LocalSlotId>,
    pub(super) user_root_by_local: Vec<WireSlotId>,
    /// Sparse overflow for any other high IDs (`>= WIRE_TO_LOCAL_DENSE_LIMIT` outside user_root band).
    pub(super) sparse_by_wire: HashMap<WireSlotId, LocalSlotId>,
    pub(super) sparse_by_local: HashMap<LocalSlotId, WireSlotId>,
    /// Persist / VCS prep — not on the 30Hz dirty path.
    stable_to_wire: HashMap<StableUuid, WireSlotId>,
    wire_to_stable: HashMap<WireSlotId, StableUuid>,
    /// Total number of currently bound `wire ↔ local` pairs across all three tiers.
    entry_count: usize,
    /// Hard upper bound on total bound `wire ↔ local` pairs (fail-closed on overflow).
    max_entries: usize,
}

impl Default for WireToLocal {
    #[inline]
    fn default() -> Self {
        Self::with_max_entries(WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES)
    }
}

/// Bind / unbind errors for [`WireToLocal`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdMapError {
    /// `wire` or `local` is [`SLOT_ABSENT`].
    AbsentSentinel,
    /// `wire` or `local` is [`super::TRASH_ENTITY_ID`] (virtual parent, not an Arena row).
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
    /// Total bound entries reached [`WireToLocal::max_entries`] (fail-closed · s-1123).
    CapacityExceeded,
}

impl WireToLocal {
    /// Construct an empty table with [`WIRE_TO_LOCAL_DEFAULT_MAX_ENTRIES`].
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct an empty table with an explicit total bound-entry cap (s-1123).
    #[inline]
    pub fn with_max_entries(max_entries: usize) -> Self {
        Self {
            by_wire: Vec::new(),
            by_local: Vec::new(),
            user_root_by_wire: Vec::new(),
            user_root_by_local: Vec::new(),
            sparse_by_wire: HashMap::new(),
            sparse_by_local: HashMap::new(),
            stable_to_wire: HashMap::new(),
            wire_to_stable: HashMap::new(),
            entry_count: 0,
            max_entries,
        }
    }

    /// Current number of bound `wire ↔ local` pairs across all tiers.
    #[inline]
    pub fn len(&self) -> usize {
        self.entry_count
    }

    /// Whether no `wire ↔ local` pairs are currently bound.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entry_count == 0
    }

    /// Hard upper bound on total bound `wire ↔ local` pairs.
    #[inline]
    pub fn max_entries(&self) -> usize {
        self.max_entries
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

    /// Reverse persist-side lookup (`WireSlotId → StableUuid`).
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
    /// Rejects reserved IDs ([`SLOT_ABSENT`] / [`super::TRASH_ENTITY_ID`]) and
    /// returns [`IdMapError::CapacityExceeded`] when adding a new pair would
    /// exceed [`Self::max_entries`]. Never auto-repairs a broken reverse/forward
    /// half — returns [`IdMapError::Inconsistent`] instead.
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
                if self.entry_count >= self.max_entries {
                    return Err(IdMapError::CapacityExceeded);
                }
                self.set_wire(wire, local);
                self.set_local(local, wire);
                self.entry_count += 1;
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
        self.entry_count = self.entry_count.saturating_sub(1);
        if let Some(stable) = self.wire_to_stable.remove(&wire) {
            self.stable_to_wire.remove(&stable);
        }
        Some(local)
    }

    /// Current dense `by_wire` vector length (0 when only user-root / sparse IDs are bound).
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
