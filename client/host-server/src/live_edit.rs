//! Host live edit facade over `shared-sim::scene_store` (x00e0…x00e5 · S16 / S26).
//!
//! Contract (x00b3 / x00b9 / x00e0 / x00e1 / x00e2 / x00e3 / x00e5 / S26):
//! - Sparse SSoT is [`SceneStore`] (parents / fields / entities) — **no** host
//!   HashMap second copy.
//! - Host keeps quarantine, `tip` (`scene_rev`) sequencing, pending spawn/despawn
//!   / freelist / reserved, edit + Save I/O.
//! - [`Self::op_chain_hash`] is automatically folded on every accepted edit
//!   commit via [`Self::bump_tip_sign_and_log`] (S16), stored in the bounded
//!   `commit_log` ring buffer, and served over `…/edit_log` catchup.
//! - Optimistic store mutates on live accept; **`tip` is NOT bumped** until
//!   FrameBridge queue **and** barrier succeed (Reparent/SetField).
//!   Spawn/Despawn tip bumps after inbox send / physics-ok.
//! - Accept `EditCommit` only after that success (never rewind tip).
//! - Queue / barrier / inbox failure → `rollback_mirrors` + reject `EditCommit`
//!   (`APPLY`); tip untouched.
//! - Per-operator [`SlotUndoStack`] **records** barrier-confirmed Reparents
//!   (`note_reparent_undo`) and optional despawn→trash (`note_despawn_undo`).
//!   Applying undo/redo as tip/`EditCommit`/FrameBridge ops is **not** wired yet
//!   (§3.3 Intent) — see `undo_reparent` / `redo_reparent` (`cfg(test)` peel only).
//! - Logical delete = MoveNode to [`TRASH_ENTITY_ID`] + [`TrashStore`] GC
//!   (count/TTL). Save body still projects **`pending_despawns`** (1b→1c bridge).
//!   Session spawn cancel → freelist hard remove (not trash). GC hard-remove →
//!   Undo/Redo of that child is No-op (`Ok(None)`). GC'd ids stay reserved for
//!   alloc via `pending_despawns` until [`Self::clear_save_pending`].
//! - Child 退避: direct children move under the live restore parent (or root);
//!   despawn Undo restores **only the trashed node**, not evacuated children.
//! - [`SoftLeaseTable`] gates concurrent structural edits (Reparent / SetField) at
//!   the edit entrance (`allows` before mutate, `try_acquire` only after sparse
//!   success). Barrier / APPLY rollback keeps SoftLease so the same actor can
//!   retry without another actor stealing mid-window; physical grab
//!   (`holder_slot`) is a separate SSoT.
//!
//! ## SimPatch / Arena（S26）
//!
//! Facade structural node ops (Spawn / Move / node SetProperty) still use
//! [`SceneStore::apply_sparse`] (no `SimPatch` enqueue): FrameBridge owns dense
//! Reparent/SetField until a sparse→dense cutover. **s-715:** component
//! Attach / Detach / Enabled / component SetField use [`SceneStore::apply`] so
//! summary bits and `SetProceduralBox` enqueue. [`Self::drain_sim_patches`] is
//! **wired in production**: `host_loop` →
//! [`crate::sim::PhysicsWorld::apply_sim_patches`] (tick-前 remap/enqueue) →
//! optional `sync_procedural_box_projection` → `step_dt` 内で Carry-Over + Sheet
//! sync の**後**に `SimArena::apply_patches`。Same-tick conflict rules (Sheet
//! sync loses to SimPatch) live in `sim/epoch.rs` module docs. Barrier / queue
//! failure rolls back **LIFO** (reverse apply order).
//!
//! Non-guarantees: crash durability of unsaved pending; Spatial VCS flush;
//! Undo Intent / tip bump / EditCommit path; **production despawn does not call
//! [`Self::note_despawn_undo`]** (test peel only until Intent wires operator +
//! `from_parent`); leave-time `undo_stacks` eviction; SoftLease ↔ physical grab
//! integration; StableUuid full wire path; node-level facade `apply_sparse`
//! emitting SimPatches.
//!
//! Despawn SSoT (x0110): [`Self::preflight_live_despawn`] before overlay HTTP /
//! XPBD side effects; HostLoop on [`NoteLiveDespawn::Failed`] after a physics
//! remove restores the mesh when sparse is still live so SceneStore ↔ EpochSheet
//! existence stays aligned (tip still rejected).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_edit_commit, SigningKey};
use alchemy_protocol::{
    edit_field_id, EditCommit, EditProposal, EditReparent, EditSetField, Message, SceneEntry,
};
use alchemy_shared_sim::{
    apply_duplicate_plan_sparse, export_subtree_prefab, fold_edit_ops_chain, fold_op_chain,
    is_trash_entity_id, lookup_field_spec, remap_subtree_prefab, remap_subtree_with_fixed_map,
    ApplyOutcome, CrdtOp, DuplicatePlan, ExternalRefPolicy, OpTimestamp, PrefabNodeTrs, PropValue,
    SceneStore, SequencedOp, SlotTransition, SlotUndoStack, SoftLease, SoftLeaseConflict,
    SoftLeaseTable, SubtreePrefabDocument, TrashStore, SOFT_LEASE_TTL_TICKS,
};
#[cfg(test)]
use alchemy_shared_sim::{UndoError, TRASH_ENTITY_ID};
use zenoh::Wait;

use crate::room_aead::{self, SharedRoomAead};

/// Host-sequenced local actor id for facade-applied ops (JWT `sub` → actor is host gate).
const HOST_ACTOR_ID: u64 = 0;

/// Session-local spawn awaiting explicit Save (x00b9 Save-body fold; rare after overlay CAS).
#[derive(Clone, Debug)]
pub struct PendingSpawn {
    pub entry: SceneEntry,
    pub spawn_ticket: String,
}

/// Outcome of [`LiveEditLedger::note_live_despawn`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteLiveDespawn {
    /// Canonical id moved to trash (or already trashed; pending kept).
    ///
    /// `restore_parent`: on **first** trash, `None` = was world root. On
    /// **idempotent re-entry**, always `None` and **must not** be used as Undo
    /// `from_parent` — keep the first-trash value separately.
    Trashed { restore_parent: Option<u32> },
    /// Unsaved session / overlay spawn cancelled → freelist hard remove.
    SessionRecycled,
    /// Sparse still live; Save projection not claimed.
    Failed,
}

/// Bounded ring buffer capacity for incremental `EditCommit` catchup (`…/edit_log` · S16).
pub const MAX_COMMIT_LOG_LEN: usize = 256;

/// Shared live working-tree tip + scene_store facade (edit lane + physics).
#[derive(Debug, Default)]
pub struct LiveEditLedger {
    /// Monotonic EditCommit tip (advanced only after barrier success).
    pub tip: u64,
    /// Lock-free tip mirror for `…/snapshot` cache hits (P1-1). Updated by
    /// [`Self::bump_tip`] / [`Self::raise_tip_to`] / restore paths.
    tip_watch: Arc<AtomicU64>,
    /// Active `host_generation` mirrored from `HostPublishSnapshot` for `op_chain_hash` folds (S16).
    pub host_epoch: u64,
    /// Host-sequenced op chain tip (x00e5 / S16). Updated on every accepted tip bump
    /// via [`Self::bump_tip_and_fold_ops`] (and [`Self::fold_confirmed_op`] in tests).
    pub op_chain_hash: [u8; 32],
    /// Bounded ring buffer of accepted, host-signed `EditCommit`s for incremental catchup (S16).
    commit_log: std::collections::VecDeque<EditCommit>,
    /// Host signing key used to sign & log accepted `EditCommit`s atomically under the same lock
    /// as `tip` / `op_chain_hash` advancement (prevents cross-thread ordering races · S16).
    host_signing_key: Option<SigningKey>,
    /// Session sparse SSoT (parents / fields / entities).
    store: SceneStore,
    /// Unsaved session spawns (Save body `spawns`); ticket kept until Save or local despawn.
    /// Live Take out uses overlay CAS instead — this map stays empty on the normal path.
    pub pending_spawns: HashMap<u32, PendingSpawn>,
    /// Session overlay entity ids — registered at **overlay CAS success** (before physics).
    /// Despawn → overlay DELETE + SessionRecycled; Save / successful compensate DELETE → cleared.
    pub overlay_entity_ids: HashSet<u32>,
    /// Session-local entity ids created by live `EditDuplicate` (not yet persisted in world-server),
    /// mapped to their canonical provenance `source_entity_id` for Room Save verification (S12).
    pub session_duplicates: HashMap<u32, u32>,
    /// Session-local entity ids created via `EditCreateNode` or mesh-less `EditSpawnPrefab` (S13).
    /// Despawn moves them to Trash (supports Despawn Undo) without polluting world `pending_despawns`.
    pub session_created_nodes: HashSet<u32>,
    /// Duplicate entity ids optimistically added by `edit_listener` and awaiting `HostLoop`
    /// physics barrier confirmation (blocks concurrent Room Save until barrier resolves; S12).
    in_flight_duplicate_ids: HashSet<u32>,
    /// Barrier-confirmed poses of unsaved session duplicates so `EditSave` immediately after
    /// barrier Ok never falls back to stale `source_entity_id` poses before the 30Hz snapshot tick (S12).
    duplicate_committed_poses: HashMap<u32, alchemy_protocol::Entity>,
    /// Ids whose overlay mark a lost-race resync forgot ([Self::forget_world_absent_entity]);
    /// a world-reused id's in-flight spawn re-asserts the mark on apply
    /// ([Self::reassert_overlay_if_forgotten]). Cleared on Save.
    resync_forgot_overlay: HashSet<u32>,
    /// Save-body `despawns` projection for canonical entities moved to trash
    /// (1b→1c bridge; live SSoT is TRASH MoveNode + [`TrashStore`]).
    pub pending_despawns: HashSet<u32>,
    /// Recycled ids from cancelled session / overlay spawns (bookkeeping; no re-alloc consumer
    /// after live overlay CAS — world assigns entity ids).
    pub freelist: Vec<u32>,
    /// Allocated ids not yet in the store / scene (concurrent spawn race).
    pub reserved: HashSet<u32>,
    /// Per-operator session undo (key = `session_pub` bytes). Populated on
    /// barrier-confirmed Reparent / despawn→trash; not persisted across leave.
    /// Leave/Save do not clear this map (non-guarantee). Trash GC → Undo No-op.
    undo_stacks: HashMap<Vec<u8>, SlotUndoStack>,
    /// SoftLease table (entity → holder). Advanced by [`Self::advance_lease_tick`].
    soft_leases: SoftLeaseTable,
    /// Active physical-Grab leases (`grabbed_root_entity_id -> actor_id`) synchronized each tick (S14).
    grab_leases: HashMap<u32, u64>,
    /// Logical-delete index (FIFO count/TTL GC). Advanced with SoftLease tick.
    trash: TrashStore,
    /// Host tick clock for SoftLease / Trash TTL (not `tip` / scene_rev).
    lease_tick: u64,
    /// Monotonic floor for host-allocated ComponentIds (S11 Duplicate).
    next_component_id: u64,
}

pub type SharedLiveEdit = Arc<Mutex<LiveEditLedger>>;

pub fn new_shared_live_edit() -> SharedLiveEdit {
    Arc::new(Mutex::new(LiveEditLedger::default()))
}

impl LiveEditLedger {
    /// Borrow the authoritative sparse [`SceneStore`] (read-only · S15 Dual-AST evaluation).
    #[inline]
    pub fn store(&self) -> &SceneStore {
        &self.store
    }

    /// Drain pending Ring 1 → Ring 2 [`alchemy_shared_sim::SimPatch`] diffs from the
    /// underlying [`SceneStore`] (S26).
    pub fn drain_sim_patches(&mut self) -> Vec<alchemy_shared_sim::SimPatch> {
        self.store.drain_patches()
    }

    #[cfg(test)]
    pub fn store_mut_for_test(&mut self) -> &mut SceneStore {
        &mut self.store
    }

    #[cfg(test)]
    pub(crate) fn store_mut(&mut self) -> &mut SceneStore {
        &mut self.store
    }

    pub fn bump_tip(&mut self) -> u64 {
        self.tip = self.tip.saturating_add(1);
        self.publish_tip_watch();
        self.tip
    }

    /// Raise tip to at least `tip` and publish [`Self::tip_watch`] (handover / crash restore).
    pub fn raise_tip_to(&mut self, tip: u64) {
        self.tip = self.tip.max(tip);
        self.publish_tip_watch();
    }

    /// Lock-free tip observe for snapshot cache (P1-1).
    #[inline]
    pub fn tip_watch(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.tip_watch)
    }

    #[inline]
    fn publish_tip_watch(&self) {
        self.tip_watch.store(self.tip, Ordering::Release);
    }

    /// Configure initial `host_epoch` and host signing key so accepted commits are folded,
    /// signed, and appended to `commit_log` atomically under one ledger lock (S16).
    pub fn configure_host_chain(&mut self, host_epoch: u64, host_key: SigningKey) {
        self.host_epoch = host_epoch;
        self.host_signing_key = Some(host_key);
    }

    /// Advance `tip`, fold `commit.ops` into `op_chain_hash`, sign (if key configured), and
    /// append to `commit_log` atomically under the caller's `&mut self` lock (S16).
    ///
    /// Callers can publish the returned `EditCommit` over Zenoh **after** releasing the lock
    /// without risking out-of-order `commit_log` insertion across `edit_listener` and `host_loop`.
    pub fn bump_tip_sign_and_log(&mut self, mut commit: EditCommit) -> EditCommit {
        let (tip, epoch, hash) = self.bump_tip_and_fold_ops(&commit.ops);
        commit.scene_rev = tip;
        commit.host_epoch = epoch;
        commit.op_chain_hash = hash.to_vec();
        if let Some(ref key) = self.host_signing_key {
            sign_edit_commit(key, &mut commit);
            self.push_signed_commit(commit.clone());
        }
        commit
    }

    /// Advance `tip` by 1 and fold the accepted commit's wire `ops` into [`Self::op_chain_hash`] (S16).
    pub fn bump_tip_and_fold_ops(
        &mut self,
        ops: &[alchemy_protocol::EditOp],
    ) -> (u64, u64, [u8; 32]) {
        let tip = self.bump_tip();
        let epoch = self.host_epoch;
        self.op_chain_hash = fold_edit_ops_chain(&self.op_chain_hash, epoch, tip, ops);
        (tip, epoch, self.op_chain_hash)
    }

    /// Append a host-signed accepted `EditCommit` to the bounded incremental catchup log (S16).
    pub fn push_signed_commit(&mut self, commit: EditCommit) {
        if !commit.accepted || commit.scene_rev == 0 {
            return;
        }
        if let Some(last) = self.commit_log.back() {
            if commit.scene_rev <= last.scene_rev {
                return;
            }
            if commit.scene_rev != last.scene_rev.saturating_add(1) {
                // Non-contiguous gap inside host log: drop stale prefix so queries fail closed.
                self.commit_log.clear();
            }
        }
        self.commit_log.push_back(commit);
        while self.commit_log.len() > MAX_COMMIT_LOG_LEN {
            self.commit_log.pop_front();
        }
    }

    /// Answer an incremental catchup query for commits strictly after `from_scene_rev` (S16).
    ///
    /// Fail-closed: returns `snapshot_required = true` whenever `from_scene_rev == 0` or the
    /// bounded ring buffer no longer covers `from_scene_rev + 1..=self.tip`.
    pub fn query_commits_since(
        &self,
        from_scene_rev: u64,
    ) -> alchemy_protocol::EditCatchupResponse {
        if from_scene_rev == 0 || from_scene_rev > self.tip {
            // Cold client (`from_scene_rev == 0`) or client ahead of host tip
            // (e.g. host restart / generation mismatch): fail closed.
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        if from_scene_rev == self.tip {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: false,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        let wanted_first = from_scene_rev.saturating_add(1);
        let can_serve = self
            .commit_log
            .front()
            .is_some_and(|c| c.scene_rev <= wanted_first)
            && self
                .commit_log
                .back()
                .is_some_and(|c| c.scene_rev == self.tip);
        if !can_serve {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        let commits: Vec<EditCommit> = self
            .commit_log
            .iter()
            .filter(|c| c.scene_rev >= wanted_first)
            .cloned()
            .collect();
        let Ok(expected_len) = usize::try_from(self.tip - from_scene_rev) else {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        };
        if commits.len() != expected_len {
            return alchemy_protocol::EditCatchupResponse {
                commits: Vec::new(),
                snapshot_required: true,
                latest_scene_rev: self.tip,
                latest_op_chain_hash: self.op_chain_hash.to_vec(),
            };
        }
        alchemy_protocol::EditCatchupResponse {
            commits,
            snapshot_required: false,
            latest_scene_rev: self.tip,
            latest_op_chain_hash: self.op_chain_hash.to_vec(),
        }
    }

    /// Fold a confirmed op into [`Self::op_chain_hash`] and return the matching
    /// [`SequencedOp`] (hash + payload are the same fold).
    ///
    /// Call **after** [`Self::bump_tip`] so `room_seq` matches the accepted
    /// `scene_rev`. Does not publish to Zenoh / EditCommit (枠 only).
    ///
    /// Edit* → [`CrdtOp`] rebuild map (host_loop tip wiring):
    /// - Spawn → [`CrdtOp::SpawnNode`]
    /// - Despawn / [`NoteLiveDespawn::Trashed`] → [`CrdtOp::MoveNode`] to
    ///   trash (`TRASH_ENTITY_ID`)
    /// - Despawn / [`NoteLiveDespawn::SessionRecycled`] → hard remove + freelist
    ///   (unsaved session cancel). **Not** MoveNode(TRASH). `bump_tip` may
    ///   still run; do **not** fold a TRASH MoveNode for this path (dedicated
    ///   chain expression undefined — skip fold until one exists).
    /// - Reparent → [`CrdtOp::MoveNode`]
    /// - SetField → [`CrdtOp::SetProperty`]
    // x00e5 枠: host_loop tip-path fold not wired yet (bin dead_code; used in tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn fold_confirmed_op(&mut self, host_epoch: u64, op: CrdtOp) -> SequencedOp {
        debug_assert!(
            self.tip > 0,
            "fold_confirmed_op requires bump_tip first (room_seq must be > 0)"
        );
        self.op_chain_hash = fold_op_chain(&self.op_chain_hash, host_epoch, self.tip, &op);
        SequencedOp {
            host_epoch,
            room_seq: self.tip,
            op_chain_hash: self.op_chain_hash,
            op,
        }
    }

    /// Advance SoftLease + Trash GC clock (call once per host physics tick).
    ///
    /// Returns entity IDs hard-removed by Trash GC so physics can evict their Trash backups (S13).
    pub fn advance_lease_tick(&mut self) -> Vec<u32> {
        self.lease_tick = self.lease_tick.saturating_add(1);
        self.soft_leases.purge_expired(self.lease_tick);
        self.grab_leases.retain(|&eid, &mut aid| {
            self.soft_leases
                .get(eid)
                .is_some_and(|l| l.holder_actor_id == aid)
        });
        self.gc_trash()
    }

    /// Hard-remove TrashStore GC candidates (`remove_node_sparse`).
    ///
    /// [`Self::pending_despawns`] is **kept** until Save folds them. Undo of a
    /// GC'd child is No-op (`Ok(None)`).
    fn gc_trash(&mut self) -> Vec<u32> {
        let doomed = self.trash.gc(self.lease_tick);
        for &entity_id in &doomed {
            let _ = self.store.remove_node_sparse(entity_id);
            self.session_created_nodes.remove(&entity_id);
            self.soft_leases.clear(entity_id);
            self.grab_leases.remove(&entity_id);
        }
        doomed
    }

    /// Test helper: force Trash GC with custom TTL/cap (does not advance tick).
    #[cfg(test)]
    fn gc_trash_with_limits(&mut self, ttl_ticks: u64, max_entries: usize) {
        for entity_id in self
            .trash
            .gc_with_limits(self.lease_tick, ttl_ticks, max_entries)
        {
            let _ = self.store.remove_node_sparse(entity_id);
            self.soft_leases.clear(entity_id);
            self.grab_leases.remove(&entity_id);
        }
    }

    /// SoftLease conflict check (no TTL refresh) covering `entity_id` and its ancestor chain (x00e2 / S14).
    ///
    /// Checking ancestors guarantees that when peer A holds a physical Grab (or SoftLease) on
    /// parent `P`, any EditProposal from peer B targeting descendant `D` is rejected with `SOFT_LEASE`.
    pub fn soft_lease_allows(
        &self,
        entity_id: u32,
        actor_id: u64,
    ) -> Result<(), SoftLeaseConflict> {
        let mut cur = entity_id;
        for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
            self.soft_leases.allows(cur, actor_id, self.lease_tick)?;
            match self.store.parent(cur) {
                Some(p) if p != 0 && p != cur && !is_trash_entity_id(p) => cur = p,
                _ => break,
            }
        }
        Ok(())
    }

    /// Check `root_entity_id`, all of its ancestors, and all of its descendants for an active
    /// SoftLease held by another actor (`!= actor_id`). Returns the conflicting `holder_actor_id` (S14).
    ///
    /// Zero-allocation `O(depth + active_leases * depth)` scan: walks upward from `root_entity_id`
    /// and upward from each active peer lease to test ancestry without copying the scene tree.
    pub fn soft_lease_conflict_in_subtree(
        &self,
        root_entity_id: u32,
        actor_id: u64,
    ) -> Option<u64> {
        if self.soft_leases.is_empty() {
            return None;
        }
        // 1) Self + ancestor chain.
        let mut cur = root_entity_id;
        for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
            if let Some(lease) = self.soft_leases.get(cur) {
                if lease.blocks(actor_id, self.lease_tick) {
                    return Some(lease.holder_actor_id);
                }
            }
            match self.store.parent(cur) {
                Some(p) if p != 0 && p != cur && !is_trash_entity_id(p) => cur = p,
                _ => break,
            }
        }
        // 2) Active peer leases whose ancestor chain reaches `root_entity_id` (descendants).
        for (leased_id, lease) in self.soft_leases.iter() {
            if leased_id == root_entity_id || !lease.blocks(actor_id, self.lease_tick) {
                continue;
            }
            let mut walk = leased_id;
            for _ in 0..alchemy_shared_sim::MAX_PARENT_HOPS {
                match self.store.parent(walk) {
                    Some(p) if p == root_entity_id => return Some(lease.holder_actor_id),
                    Some(p) if p != 0 && p != walk && !is_trash_entity_id(p) => walk = p,
                    _ => break,
                }
            }
        }
        None
    }

    /// True if `entity_id` currently has an active SoftLease held directly by `actor_id` (S14).
    pub fn has_active_own_soft_lease(&self, entity_id: u32, actor_id: u64) -> bool {
        self.soft_leases
            .get(entity_id)
            .is_some_and(|l| l.is_active(self.lease_tick) && l.holder_actor_id == actor_id)
    }

    /// Release a SoftLease on `entity_id` if currently held by `actor_id` (failed pre-lock rollback · S14).
    pub fn release_own_soft_lease(&mut self, entity_id: u32, actor_id: u64) {
        if self
            .soft_leases
            .get(entity_id)
            .is_some_and(|l| l.holder_actor_id == actor_id)
        {
            self.soft_leases.clear(entity_id);
        }
    }

    /// True when `actor_id` is allowed to begin/keep a physical Grab on `entity_id` (S14).
    ///
    /// Enforces subtree mutual exclusion: rejects if any ancestor or descendant (including self)
    /// currently has an active SoftLease held by another actor.
    pub fn grab_lease_allows(&self, entity_id: u32, actor_id: u64) -> bool {
        if entity_id == 0 || actor_id == 0 {
            return false;
        }
        self.soft_lease_conflict_in_subtree(entity_id, actor_id)
            .is_none()
    }

    /// Acquire or refresh a physical-Grab SoftLease on `entity_id` for `actor_id` (S14).
    pub fn refresh_grab_lease(
        &mut self,
        entity_id: u32,
        actor_id: u64,
    ) -> Result<(), SoftLeaseConflict> {
        if !self.grab_lease_allows(entity_id, actor_id) {
            return Err(SoftLeaseConflict);
        }
        self.soft_leases
            .try_acquire(entity_id, actor_id, self.lease_tick, SOFT_LEASE_TTL_TICKS)?;
        self.grab_leases.insert(entity_id, actor_id);
        Ok(())
    }

    /// Fast `O(1)` TTL renewal for an already-held Grab SoftLease on steady physics ticks (S14).
    ///
    /// Returns `true` if the lease is still owned by `actor_id` and was renewed.
    pub fn renew_held_grab_lease(&mut self, entity_id: u32, actor_id: u64) -> bool {
        if self.grab_leases.get(&entity_id).copied() != Some(actor_id) {
            return false;
        }
        self.soft_leases
            .try_acquire(entity_id, actor_id, self.lease_tick, SOFT_LEASE_TTL_TICKS)
            .is_ok()
    }

    /// Release a physical-Grab SoftLease on `entity_id` if currently held by `actor_id` (S14).
    pub fn release_grab_lease(&mut self, entity_id: u32, actor_id: u64) {
        if self.grab_leases.get(&entity_id).copied() == Some(actor_id) {
            self.grab_leases.remove(&entity_id);
            if self
                .soft_leases
                .get(entity_id)
                .is_some_and(|l| l.holder_actor_id == actor_id)
            {
                self.soft_leases.clear(entity_id);
            }
        }
    }

    /// SoftLease acquire/refresh after a **successful** sparse apply.
    ///
    /// Failed decode / CYCLE / etc. must not call this (avoids TTL extension
    /// without a scene change). Barrier / APPLY rollback intentionally leaves
    /// the lease so the same actor can retry.
    pub fn try_acquire_soft_lease(
        &mut self,
        entity_id: u32,
        actor_id: u64,
    ) -> Result<(), SoftLeaseConflict> {
        self.soft_lease_allows(entity_id, actor_id)?;
        self.soft_leases
            .try_acquire(entity_id, actor_id, self.lease_tick, SOFT_LEASE_TTL_TICKS)
    }

    /// Active SoftLease effective for `entity_id` (self first, then nearest leased ancestor; x00f3 / S14).
    #[inline]
    pub fn soft_lease_of(&self, entity_id: u32) -> Option<SoftLease> {
        let mut cur = entity_id;
        for _ in 0..=alchemy_shared_sim::MAX_PARENT_HOPS {
            if let Some(lease) = self
                .soft_leases
                .get(cur)
                .filter(|l| l.is_active(self.lease_tick))
            {
                return Some(lease);
            }
            match self.store.parent(cur) {
                Some(p) if p != 0 && p != cur && !is_trash_entity_id(p) => cur = p,
                _ => break,
            }
        }
        None
    }

    /// Test helper: drop SoftLease without despawn (same-tick race with accept Commit).
    #[cfg(test)]
    pub(crate) fn clear_soft_lease_for_test(&mut self, entity_id: u32) {
        self.soft_leases.clear(entity_id);
    }

    #[inline]
    fn next_ts(&self) -> OpTimestamp {
        OpTimestamp::new(self.store.max_lamport().saturating_add(1), HOST_ACTOR_ID)
    }

    /// World-root parent is `0` on the wire / Save body.
    pub fn parent_of(&self, child: u32) -> u32 {
        self.store.parent(child).unwrap_or(0)
    }

    /// Live (editable) entity — present and **not** under trash.
    #[inline]
    pub fn contains_entity(&self, entity_id: u32) -> bool {
        self.store.is_live(entity_id)
    }

    /// Dense sparse ids (**includes trashed** rows still awaiting GC / Save clear).
    ///
    /// For editable / Save live diffs use [`Self::contains_entity`] (`is_live`)
    /// as a filter — this slice keeps one packed walk; a dedicated live-only
    /// API is deferred.
    #[inline]
    pub fn entity_ids(&self) -> &[u32] {
        self.store.entity_ids()
    }

    pub fn flags_of(&self, entity_id: u32) -> Option<u32> {
        match self.store.property(entity_id, edit_field_id::FLAGS)? {
            PropValue::U32(v) => Some(*v),
            _ => None,
        }
    }

    /// Collect all live entity IDs in the subtree rooted at `root` without cloning
    /// node properties or components (O(subtree size) via `SceneStore::children_of` · S16).
    pub fn subtree_entity_ids(&self, root: u32) -> Vec<u32> {
        self.store.subtree_entity_ids(root)
    }

    /// `true` if `root` or any live descendant in its subtree has `SCENE_FLAG_LOCKED` (S11).
    pub fn subtree_has_locked(&self, root: u32) -> bool {
        let ids = self.subtree_entity_ids(root);
        if ids.is_empty() {
            return self
                .flags_of(root)
                .is_some_and(alchemy_protocol::scene_entry_locked);
        }
        ids.into_iter().any(|eid| {
            self.flags_of(eid)
                .is_some_and(alchemy_protocol::scene_entry_locked)
        })
    }

    pub fn color_of(&self, entity_id: u32) -> Option<[f32; 4]> {
        match self.store.property(entity_id, edit_field_id::COLOR_RGBA)? {
            PropValue::F32x4(v) => Some(*v),
            _ => None,
        }
    }

    /// UTF-8 blake3 hex bytes in the store (no alloc).
    pub fn blake3_bytes(&self, entity_id: u32) -> Option<&[u8]> {
        match self.store.property(entity_id, edit_field_id::BLAKE3)? {
            PropValue::Bytes(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    /// Raw sparse `PropValue` lookup for Material / Light fields (R1-4).
    pub fn property_of(&self, entity_id: u32, field_id: u32) -> Option<&PropValue> {
        self.store.property(entity_id, field_id)
    }

    /// Raw sparse `PropValue` lookup for an attached component's field (S6).
    pub fn component_property_of(&self, component_id: u64, field_id: u32) -> Option<&PropValue> {
        self.store.component_property(component_id, field_id)
    }

    fn encode_lower_hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    fn decode_lower_hex(hex: &str) -> Option<Vec<u8>> {
        let bytes = hex.as_bytes();
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let nibble = |c: u8| -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            }
        };
        let mut out = Vec::with_capacity(bytes.len() / 2);
        for pair in bytes.as_chunks::<2>().0 {
            out.push((nibble(pair[0])? << 4) | nibble(pair[1])?);
        }
        Some(out)
    }

    /// Export all attached components as canonical JSON records for Save (S8).
    ///
    /// Sorted by `component_id` ascending (and props by `prop_key` ascending) so
    /// comparing against `scene.components` keeps empty Save idempotent.
    pub fn export_component_records(&self) -> Vec<crate::room_token::SceneComponentRecord> {
        let snap = self.room_snapshot();
        snap.components
            .into_iter()
            .map(|c| {
                let props = c
                    .props
                    .into_iter()
                    .filter_map(|(prop_key, val)| {
                        let spec = alchemy_shared_sim::lookup_field_spec(prop_key)?;
                        let bytes = (spec.wire_encode)(&val)?;
                        Some(crate::room_token::SceneComponentPropRecord {
                            prop_key,
                            value_hex: Self::encode_lower_hex(&bytes),
                        })
                    })
                    .collect();
                crate::room_token::SceneComponentRecord {
                    component_id: c.component_id,
                    owner_entity_id: c.owner,
                    kind: c.kind.as_u16(),
                    enabled: c.enabled,
                    props,
                }
            })
            .collect()
    }

    /// Seed persisted components from canonical `RoomScene.components` at host boot (S8).
    ///
    /// Unknown component kinds, missing owners, or invalid property payloads are skipped fail-closed.
    pub fn seed_components(&mut self, records: &[crate::room_token::SceneComponentRecord]) {
        for rec in records {
            let Some(kind) = alchemy_shared_sim::ComponentKind::from_u16(rec.kind) else {
                log::warn!(
                    "LiveEditLedger seed_components: unknown kind={} component_id={}",
                    rec.kind,
                    rec.component_id
                );
                continue;
            };
            if !self
                .apply_attach_component(rec.owner_entity_id, rec.component_id, kind)
                .is_success()
            {
                log::warn!(
                    "LiveEditLedger seed_components: attach failed component_id={} owner={}",
                    rec.component_id,
                    rec.owner_entity_id
                );
                continue;
            }
            if !rec.enabled {
                let _ = self.apply_set_component_enabled(rec.component_id, false);
            }
            for prop in &rec.props {
                let Some(spec) =
                    alchemy_shared_sim::ComponentSpec::lookup(kind).field(prop.prop_key)
                else {
                    continue;
                };
                let Some(bytes) = Self::decode_lower_hex(&prop.value_hex) else {
                    continue;
                };
                let Some(val) = spec.decode_and_validate(&bytes) else {
                    continue;
                };
                let _ = self.apply_set_component_field(rec.component_id, prop.prop_key, val);
            }
        }
    }

    /// Apply one host-authoritative Ring 1 [`alchemy_shared_sim::LogicEffect`] to `SceneStore`
    /// and return the wire [`alchemy_protocol::EditOp`] to broadcast via `EditCommit` (S15).
    pub fn apply_logic_ring1_effect(
        &mut self,
        effect: &alchemy_shared_sim::LogicEffect,
    ) -> Option<alchemy_protocol::EditOp> {
        use alchemy_protocol::{
            edit_field_id, edit_op::Op, encode_bool_u8, encode_color_rgba, encode_component_ref,
            encode_entity_ref, encode_f32, encode_flags, EditOp, EditSetComponentEnabled,
            EditSetField,
        };
        use alchemy_shared_sim::{LogicEffect, PropValue};

        match effect {
            LogicEffect::SetComponentEnabled {
                component_id,
                enabled,
            } => {
                let comp = self.store.component(*component_id)?;
                if !comp.attached || !self.store.is_live(comp.owner) || comp.enabled == *enabled {
                    return None;
                }
                if self
                    .apply_set_component_enabled(*component_id, *enabled)
                    .is_success()
                {
                    Some(EditOp {
                        op: Some(Op::SetComponentEnabled(EditSetComponentEnabled {
                            component_id: *component_id,
                            enabled: *enabled,
                        })),
                    })
                } else {
                    None
                }
            }
            LogicEffect::SetComponentProp {
                component_id,
                field_id,
                value,
            } => {
                let comp = self.store.component(*component_id)?;
                if !comp.attached
                    || !self.store.is_live(comp.owner)
                    || comp.property(*field_id) == Some(value)
                {
                    return None;
                }
                let owner = comp.owner;
                let bytes = match value {
                    PropValue::Bool(b) => encode_bool_u8(*b).to_vec(),
                    PropValue::U32(u) => encode_flags(*u).to_vec(),
                    PropValue::F32(f) => encode_f32(*f).to_vec(),
                    PropValue::F32x4(c) => encode_color_rgba(*c).to_vec(),
                    PropValue::EntityRef(id) => encode_entity_ref(*id).to_vec(),
                    PropValue::ComponentRef(id) => encode_component_ref(*id).to_vec(),
                    PropValue::Bytes(b) => b.clone(),
                    PropValue::F32x3(_) | PropValue::Blake3(_) => return None,
                };
                if self
                    .apply_set_component_field(*component_id, *field_id, value.clone())
                    .is_success()
                {
                    Some(EditOp {
                        op: Some(Op::SetField(EditSetField {
                            entity_id: owner,
                            component_id: *component_id,
                            field_id: *field_id,
                            value: bytes,
                            expected_value_hash: vec![],
                        })),
                    })
                } else {
                    None
                }
            }
            LogicEffect::SetNodeActive { entity_id, active } => {
                if !self.store.is_live(*entity_id)
                    || self.store.property(*entity_id, edit_field_id::NODE_ACTIVE)
                        == Some(&PropValue::Bool(*active))
                {
                    return None;
                }
                if self
                    .apply_set_field(
                        *entity_id,
                        edit_field_id::NODE_ACTIVE,
                        PropValue::Bool(*active),
                    )
                    .is_success()
                {
                    Some(EditOp {
                        op: Some(Op::SetField(EditSetField {
                            entity_id: *entity_id,
                            component_id: 0,
                            field_id: edit_field_id::NODE_ACTIVE,
                            value: encode_bool_u8(*active).to_vec(),
                            expected_value_hash: vec![],
                        })),
                    })
                } else {
                    None
                }
            }
            LogicEffect::SetEntityTransformDelta { .. } => None,
        }
    }

    /// Export a deterministic [`alchemy_shared_sim::RoomSnapshot`] from the host sparse SceneStore (S8 / S16).
    pub fn room_snapshot(&self) -> alchemy_shared_sim::RoomSnapshot {
        alchemy_shared_sim::RoomSnapshot::from_scene_store(
            &self.store,
            self.host_epoch,
            self.tip,
            self.op_chain_hash,
        )
    }

    /// True when `entity_id` is an unsaved session-local duplicate (S12).
    #[inline]
    pub fn is_session_duplicate(&self, entity_id: u32) -> bool {
        self.session_duplicates.contains_key(&entity_id)
    }

    /// True when `entity_id` is an unsaved session-local created node (Empty/Primitive/mesh-less Prefab; S13).
    #[inline]
    pub fn is_session_created(&self, entity_id: u32) -> bool {
        self.session_created_nodes.contains(&entity_id)
    }

    /// True when any live unsaved session duplicate currently references `source_entity_id`
    /// as its provenance source (S12).
    pub fn has_live_duplicate_from_source(&self, source_entity_id: u32) -> bool {
        self.session_duplicates
            .iter()
            .any(|(&eid, &src)| src == source_entity_id && self.store.is_live(eid))
    }

    /// True while any `EditDuplicate` is still awaiting `HostLoop` physics barrier confirmation (S12).
    #[inline]
    pub fn has_in_flight_duplicates(&self) -> bool {
        !self.in_flight_duplicate_ids.is_empty()
    }

    /// Mark duplicated entity ids as barrier-confirmed and record their physics poses (S12).
    pub fn confirm_duplicate_barrier(
        &mut self,
        entity_map: &[(u32, u32)],
        committed_poses: Vec<alchemy_protocol::Entity>,
    ) {
        for &(_, new_eid) in entity_map {
            self.in_flight_duplicate_ids.remove(&new_eid);
        }
        for pose in committed_poses {
            self.duplicate_committed_poses.insert(pose.id, pose);
        }
    }

    /// Last barrier-confirmed physics pose for an unsaved session duplicate, if any (S12).
    #[inline]
    pub fn duplicate_committed_pose(&self, entity_id: u32) -> Option<&alchemy_protocol::Entity> {
        self.duplicate_committed_poses.get(&entity_id)
    }

    /// Canonical provenance `source_entity_id` for an unsaved session duplicate (S12).
    #[inline]
    pub fn duplicate_source_of(&self, entity_id: u32) -> Option<u32> {
        self.session_duplicates.get(&entity_id).copied()
    }

    /// Cuboid half-extent (meters) stored on `entity_id`, or `0.0` if non-box (S12).
    #[inline]
    pub fn half_extent_of(&self, entity_id: u32) -> f32 {
        self.store.node_half_extent(entity_id).unwrap_or(0.0)
    }

    /// Export deterministic `SimDuplicateOrigin` entries for `…/sim_state` / `…/snapshot` (S12).
    pub fn export_duplicate_origins(&self) -> Vec<alchemy_protocol::SimDuplicateOrigin> {
        let mut pairs: Vec<(u32, u32)> = self
            .session_duplicates
            .iter()
            .filter(|&(&eid, _)| self.store.is_live(eid))
            .map(|(&eid, &src)| (eid, src))
            .collect();
        pairs.sort_unstable_by_key(|&(eid, _)| eid);
        pairs
            .into_iter()
            .map(
                |(entity_id, source_entity_id)| alchemy_protocol::SimDuplicateOrigin {
                    entity_id,
                    source_entity_id,
                },
            )
            .collect()
    }

    /// Restore host sparse SceneStore + trashed canonical despawns + unsaved duplicate origins
    /// (and initial duplicate poses) after planned handover or crash snapshot promotion (S12).
    pub fn restore_from_sim_state(
        &mut self,
        snap: &alchemy_shared_sim::RoomSnapshot,
        duplicate_origins: &[alchemy_protocol::SimDuplicateOrigin],
        canonical_ids: &HashSet<u32>,
        sim_entities: &[alchemy_protocol::SimEntity],
    ) {
        self.store = snap.to_scene_store();
        self.raise_tip_to(snap.room_seq);
        self.op_chain_hash = snap.op_chain_hash;
        self.commit_log.clear();
        self.session_duplicates.clear();
        self.in_flight_duplicate_ids.clear();
        self.duplicate_committed_poses.clear();
        self.pending_despawns.clear();
        self.trash = TrashStore::default();
        // Rebuild TrashStore + Save `pending_despawns` for canonical entries trashed before handover.
        let mut trashed_ids: Vec<u32> = self
            .store
            .entity_ids()
            .iter()
            .copied()
            .filter(|&eid| self.store.is_trashed(eid) && canonical_ids.contains(&eid))
            .collect();
        trashed_ids.sort_unstable();
        for eid in trashed_ids {
            self.pending_despawns.insert(eid);
            self.trash.note(eid, self.lease_tick);
        }
        for origin in duplicate_origins {
            if origin.entity_id != 0
                && origin.source_entity_id != 0
                && origin.entity_id != origin.source_entity_id
                && !canonical_ids.contains(&origin.entity_id)
                && !alchemy_protocol::scene_entry_is_user_root(origin.entity_id)
                && !alchemy_protocol::scene_entry_is_user_root(origin.source_entity_id)
                && self.store.is_live(origin.entity_id)
            {
                self.session_duplicates
                    .insert(origin.entity_id, origin.source_entity_id);
            }
        }
        // Seed committed poses for restored duplicates so an immediate EditSave before the
        // first 30Hz snapshot tick preserves exact handover poses.
        for e in sim_entities {
            if self.session_duplicates.contains_key(&e.id) {
                let color = self.color_of(e.id).unwrap_or([0.85, 0.85, 0.9, 1.0]);
                self.duplicate_committed_poses.insert(
                    e.id,
                    alchemy_protocol::Entity {
                        id: e.id,
                        x: e.x,
                        y: e.y,
                        z: e.z,
                        r: color[0],
                        g: color[1],
                        b: color[2],
                        a: color[3],
                        qx: f64::from(e.qx),
                        qy: f64::from(e.qy),
                        qz: f64::from(e.qz),
                        qw: f64::from(e.qw),
                        sx: f64::from(if e.sx > 0.0 { e.sx } else { 1.0 }),
                        sy: f64::from(if e.sy > 0.0 { e.sy } else { 1.0 }),
                        sz: f64::from(if e.sz > 0.0 { e.sz } else { 1.0 }),
                        holder: e.holder,
                    },
                );
            }
        }
        let max_cid = snap
            .components
            .iter()
            .map(|c| c.component_id)
            .max()
            .unwrap_or(0);
        self.next_component_id = self.next_component_id.max(max_cid.saturating_add(1));
    }

    /// Apply quarantined Reparent into scene_store (optimistic; tip unchanged).
    ///
    /// Uses [`SceneStore::apply_sparse`] so Move does not enqueue `SimPatch`
    /// (FrameBridge dense path). Cycle / depth / stale / missing come from the store.
    /// `new_parent == TRASH_ENTITY_ID` / non-live ids are rejected — use
    /// [`Self::note_live_despawn`] for logical delete.
    pub fn apply_reparent(&mut self, child: u32, new_parent: u32) -> ApplyOutcome {
        if is_trash_entity_id(new_parent) || is_trash_entity_id(child) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !self.store.is_live(child) {
            return ApplyOutcome::RejectedMissing;
        }
        if new_parent != 0 && !self.store.is_live(new_parent) {
            return ApplyOutcome::RejectedMissing;
        }
        self.store.apply_sparse(CrdtOp::MoveNode {
            ts: self.next_ts(),
            node: child,
            new_parent: wire_parent(new_parent),
        })
    }

    /// Apply quarantined SetField into scene_store (optimistic; tip unchanged).
    ///
    /// Non-live / trashed targets → [`ApplyOutcome::RejectedMissing`].
    pub fn apply_set_field(
        &mut self,
        entity_id: u32,
        field_id: u32,
        value: PropValue,
    ) -> ApplyOutcome {
        if is_trash_entity_id(entity_id) || !self.store.is_live(entity_id) {
            return ApplyOutcome::RejectedMissing;
        }
        self.store.apply_sparse(CrdtOp::SetProperty {
            ts: self.next_ts(),
            node: entity_id,
            prop_key: field_id,
            value,
        })
    }

    /// Look up the owning live `EntityId` of an attached `component_id` (S5).
    pub fn component_owner(&self, component_id: u64) -> Option<u32> {
        self.component_owner_and_kind(component_id)
            .map(|(owner, _)| owner)
    }

    /// Look up the owning live `EntityId` and [`ComponentKind`] of an attached `component_id` (S6).
    pub fn component_owner_and_kind(
        &self,
        component_id: u64,
    ) -> Option<(u32, alchemy_shared_sim::ComponentKind)> {
        let rec = self.store.component(component_id)?;
        (rec.attached && self.store.is_live(rec.owner)).then_some((rec.owner, rec.kind))
    }

    /// Apply quarantined AttachComponent into scene_store (S5 / s-715).
    ///
    /// Uses [`SceneStore::apply`] so summary-bit kinds enqueue `SimPatch::SetAttachedBits`
    /// / `SetEnabledBits` / `SetProceduralBox` for Arena + host cuboid sync.
    pub fn apply_attach_component(
        &mut self,
        entity_id: u32,
        component_id: u64,
        kind: alchemy_shared_sim::ComponentKind,
    ) -> ApplyOutcome {
        if component_id == 0 || is_trash_entity_id(entity_id) || !self.store.is_live(entity_id) {
            return ApplyOutcome::RejectedMissing;
        }
        let out = self.store.apply(CrdtOp::AttachComponent {
            ts: self.next_ts(),
            component_id,
            owner: entity_id,
            kind,
        });
        if out.is_success() && (component_id >> 32) == 0 {
            self.next_component_id = self.next_component_id.max(component_id.saturating_add(1));
        }
        out
    }

    /// Allocate the next deterministic session `EntityId` strictly below `USER_ROOT_ENTITY_FIRST` (S13).
    pub fn alloc_next_entity_id(&self, max_scene_entity_id: u32) -> Option<u32> {
        let mut next_eid = max_scene_entity_id.saturating_add(1).max(1);
        for &eid in self.store.entity_ids() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.reserved {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.pending_despawns {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.session_created_nodes {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        while next_eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
            let cand = next_eid;
            next_eid = next_eid.saturating_add(1);
            if cand == 0
                || is_trash_entity_id(cand)
                || self.store.contains(cand)
                || self.reserved.contains(&cand)
                || self.pending_despawns.contains(&cand)
            {
                continue;
            }
            return Some(cand);
        }
        None
    }

    /// True if `entity_id` is currently logically deleted in Trash (S13).
    #[cfg(test)]
    #[inline]
    pub fn is_trashed(&self, entity_id: u32) -> bool {
        self.store.is_trashed(entity_id)
    }

    /// Optimistically create a new Empty / Box / Sphere node in sparse `SceneStore` (S13).
    pub fn prepare_create_node(
        &mut self,
        parent_entity_id: u32,
        name: &str,
        flags: u32,
        half_extent: f32,
        primitive_kind: u32,
        max_scene_entity_id: u32,
    ) -> Option<u32> {
        if parent_entity_id != 0 && !self.store.is_live(parent_entity_id) {
            return None;
        }
        let new_eid = self.alloc_next_entity_id(max_scene_entity_id)?;
        let ts = self.next_ts();
        let outcome = self.store.apply_sparse(CrdtOp::SpawnNode {
            ts,
            node: new_eid,
            parent: wire_parent(parent_entity_id),
        });
        if !outcome.is_success() {
            return None;
        }
        let mut ok = true;
        if !name.is_empty() {
            ok &= self
                .apply_set_field(
                    new_eid,
                    edit_field_id::NODE_NAME,
                    PropValue::Bytes(name.as_bytes().to_vec()),
                )
                .is_success();
        }
        ok &= self
            .apply_set_field(new_eid, edit_field_id::NODE_ACTIVE, PropValue::Bool(true))
            .is_success();
        if flags != 0 {
            ok &= self
                .apply_set_field(new_eid, edit_field_id::FLAGS, PropValue::U32(flags))
                .is_success();
        }
        if half_extent > 0.0 && half_extent.is_finite() {
            ok &= self
                .apply_set_field(
                    new_eid,
                    edit_field_id::HALF_EXTENT,
                    PropValue::F32(half_extent),
                )
                .is_success();
        }
        if primitive_kind != alchemy_protocol::primitive_kind::EMPTY {
            ok &= self
                .apply_set_field(
                    new_eid,
                    edit_field_id::PRIMITIVE_KIND,
                    PropValue::U32(primitive_kind),
                )
                .is_success();
        }
        if !ok {
            let _ = self.store.remove_node_sparse(new_eid);
            return None;
        }
        self.session_created_nodes.insert(new_eid);
        Some(new_eid)
    }

    /// Optimistically restore a logically deleted (trashed) node back to `restore_parent` (S13).
    pub fn prepare_restore_from_trash(
        &mut self,
        entity_id: u32,
        restore_parent: u32,
    ) -> Result<(), u32> {
        use alchemy_protocol::edit_reject;
        if !self.store.contains(entity_id) {
            return Err(edit_reject::NOT_FOUND);
        }
        if !self.store.is_trashed(entity_id) {
            return Err(edit_reject::STALE_PRECONDITION);
        }
        if restore_parent != 0 && !self.store.is_live(restore_parent) {
            return Err(edit_reject::STALE_PRECONDITION);
        }
        let ts = self.next_ts();
        let outcome =
            self.store
                .restore_from_trash_sparse(entity_id, wire_parent(restore_parent), ts);
        if !outcome.is_success() {
            return Err(edit_reject_for_apply(outcome));
        }
        self.trash.forget(entity_id);
        self.pending_despawns.remove(&entity_id);
        Ok(())
    }

    /// Deterministically remap (`ExternalRefPolicy::Clear`) and optimistically materialize a
    /// [`SubtreePrefabDocument`] into sparse `SceneStore` (S13).
    ///
    /// `fixed_mesh_ids` maps `local_entity_id -> world-assigned entity_id` for nodes carrying a
    /// mesh `blake3` (already validated via `SpawnTicket` against `world-server`).
    pub fn prepare_spawn_prefab(
        &mut self,
        doc: &SubtreePrefabDocument,
        parent_entity_id: u32,
        fixed_mesh_ids: &HashMap<u32, u32>,
        max_scene_entity_id: u32,
    ) -> Option<DuplicatePlan> {
        if parent_entity_id != 0 && !self.store.is_live(parent_entity_id) {
            return None;
        }
        let mut next_eid = max_scene_entity_id.saturating_add(1).max(1);
        for &eid in self.store.entity_ids() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.reserved {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.pending_despawns {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.session_created_nodes {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in fixed_mesh_ids.values() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        let mut next_cid = self.next_component_id.max(1);
        let ts = self.next_ts();
        let mut entity_map: Vec<(u32, u32)> = Vec::with_capacity(doc.prefab.nodes.len());
        let mut used_new_eids: HashSet<u32> = HashSet::with_capacity(doc.prefab.nodes.len());
        for node in &doc.prefab.nodes {
            let new_eid = if let Some(&fixed) = fixed_mesh_ids.get(&node.entity_id) {
                if fixed == 0
                    || is_trash_entity_id(fixed)
                    || self.store.contains(fixed)
                    || used_new_eids.contains(&fixed)
                {
                    return None;
                }
                fixed
            } else {
                let mut found = None;
                while next_eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                    let cand = next_eid;
                    next_eid = next_eid.saturating_add(1);
                    if cand == 0
                        || is_trash_entity_id(cand)
                        || self.store.contains(cand)
                        || self.reserved.contains(&cand)
                        || self.pending_despawns.contains(&cand)
                        || used_new_eids.contains(&cand)
                    {
                        continue;
                    }
                    found = Some(cand);
                    break;
                }
                found?
            };
            if !used_new_eids.insert(new_eid) {
                return None;
            }
            entity_map.push((node.entity_id, new_eid));
        }
        let mut component_map: Vec<(u64, u64)> = Vec::with_capacity(doc.prefab.components.len());
        for comp in &doc.prefab.components {
            let mut found = None;
            while next_cid < u64::MAX {
                let cand = next_cid;
                next_cid = next_cid.saturating_add(1);
                if cand == 0 || self.store.component(cand).is_some() {
                    continue;
                }
                found = Some(cand);
                break;
            }
            component_map.push((comp.component_id, found?));
        }

        let plan = remap_subtree_with_fixed_map(
            &doc.prefab,
            Some(wire_parent(parent_entity_id)),
            &entity_map,
            &component_map,
            ExternalRefPolicy::Clear,
            ts,
        )?;
        if !apply_duplicate_plan_sparse(&mut self.store, &plan) {
            for &(_, new_cid) in &plan.remap.component_map {
                let _ = self.apply_detach_component(new_cid);
            }
            for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                let _ = self.store.remove_node_sparse(new_eid);
            }
            return None;
        }
        self.next_component_id = self.next_component_id.max(next_cid);
        for &(old_id, new_eid) in &plan.remap.entity_map {
            if fixed_mesh_ids.contains_key(&old_id) {
                self.overlay_entity_ids.insert(new_eid);
            } else {
                self.session_created_nodes.insert(new_eid);
            }
        }
        Some(plan)
    }

    /// Capture sparse ledger state before an atomic multi-op batch (S13).
    pub fn capture_batch_snapshot(&self) -> BatchRollbackSnapshot {
        BatchRollbackSnapshot {
            store: Box::new(self.store.clone()),
            pending_despawns: self.pending_despawns.clone(),
            session_created_nodes: self.session_created_nodes.clone(),
            session_duplicates: self.session_duplicates.clone(),
            trash: self.trash.clone(),
            next_component_id: self.next_component_id,
            grab_leases: self.grab_leases.clone(),
        }
    }

    /// Restore sparse ledger state after a failed multi-op batch (tip unchanged; S13).
    pub fn restore_batch_snapshot(&mut self, snap: &BatchRollbackSnapshot) {
        self.store = (*snap.store).clone();
        self.pending_despawns = snap.pending_despawns.clone();
        self.session_created_nodes = snap.session_created_nodes.clone();
        self.session_duplicates = snap.session_duplicates.clone();
        self.trash = snap.trash.clone();
        self.next_component_id = snap.next_component_id;
        self.grab_leases = snap.grab_leases.clone();
    }

    /// Export, deterministically remap, and optimistically apply a subtree duplicate
    /// into the host sparse `SceneStore` (S11; tip unchanged until barrier Ok).
    pub fn prepare_duplicate_subtree(
        &mut self,
        source_entity_id: u32,
        max_scene_entity_id: u32,
    ) -> Option<DuplicatePlan> {
        let prefab = export_subtree_prefab(&self.store, source_entity_id)?;
        let mut next_eid = max_scene_entity_id.saturating_add(1).max(1);
        for &eid in self.store.entity_ids() {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.reserved {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        for &eid in &self.pending_despawns {
            if eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                next_eid = next_eid.max(eid.saturating_add(1));
            }
        }
        let mut next_cid = self.next_component_id.max(1);
        let ts = self.next_ts();
        let store_ref = &self.store;
        let reserved_ref = &self.reserved;
        let despawns_ref = &self.pending_despawns;

        let plan = remap_subtree_prefab(
            &prefab,
            None,
            || {
                while next_eid < alchemy_protocol::USER_ROOT_ENTITY_FIRST {
                    let cand = next_eid;
                    next_eid = next_eid.saturating_add(1);
                    if cand == 0
                        || is_trash_entity_id(cand)
                        || store_ref.contains(cand)
                        || reserved_ref.contains(&cand)
                        || despawns_ref.contains(&cand)
                    {
                        continue;
                    }
                    return Some(cand);
                }
                None
            },
            || {
                while next_cid < u64::MAX {
                    let cand = next_cid;
                    next_cid = next_cid.saturating_add(1);
                    if cand == 0 || store_ref.component(cand).is_some() {
                        continue;
                    }
                    return Some(cand);
                }
                None
            },
            ExternalRefPolicy::Keep,
            ts,
        )?;

        if !apply_duplicate_plan_sparse(&mut self.store, &plan) {
            for &(_, new_cid) in &plan.remap.component_map {
                let _ = self.apply_detach_component(new_cid);
            }
            for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                let _ = self.store.remove_node_sparse(new_eid);
            }
            return None;
        }
        self.next_component_id = self.next_component_id.max(next_cid);
        for &(old_id, new_eid) in &plan.remap.entity_map {
            let root_source = self
                .session_duplicates
                .get(&old_id)
                .copied()
                .unwrap_or(old_id);
            self.session_duplicates.insert(new_eid, root_source);
            self.in_flight_duplicate_ids.insert(new_eid);
        }
        Some(plan)
    }

    /// Apply quarantined DetachComponent into scene_store (S5 / s-715).
    pub fn apply_detach_component(&mut self, component_id: u64) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        self.store.apply(CrdtOp::DetachComponent {
            ts: self.next_ts(),
            component_id,
        })
    }

    /// Apply quarantined SetComponentEnabled into scene_store (S5 / s-715).
    pub fn apply_set_component_enabled(
        &mut self,
        component_id: u64,
        enabled: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        self.store.apply(CrdtOp::SetComponentEnabled {
            ts: self.next_ts(),
            component_id,
            enabled,
        })
    }

    /// Apply quarantined component-level SetField into scene_store (S6 / s-715).
    pub fn apply_set_component_field(
        &mut self,
        component_id: u64,
        field_id: u32,
        value: PropValue,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        self.store.apply(CrdtOp::SetComponentProperty {
            ts: self.next_ts(),
            component_id,
            prop_key: field_id,
            value,
        })
    }

    /// Drop trash index + Save projection (and hard-remove if still under trash)
    /// so [`SceneStore::seed_node`] can insert cleanly (no silent un-trash /
    /// no stale `pending_despawns` after GC).
    fn clear_trashed_for_reseed(&mut self, entity_id: u32) {
        let under_trash = self.store.is_trashed(entity_id);
        let pending = self.pending_despawns.contains(&entity_id);
        if !under_trash && !pending {
            return;
        }
        self.trash.forget(entity_id);
        self.pending_despawns.remove(&entity_id);
        self.soft_leases.clear(entity_id);
        if under_trash {
            let _ = self.store.remove_node_sparse(entity_id);
        }
    }

    /// Record a newly spawned entity. Preserves an existing live parent if already set
    /// (`seed` with root only when absent — does not clobber a prior Reparent on re-note).
    /// Returns `false` if seed or props apply fails.
    ///
    /// Rollback on props failure: **fresh** insert → `remove_node_sparse` (no half-write).
    /// **Re-note** (`!fresh`): any props already applied in this call are **left
    /// as-is** (no snapshot undo); caller sees `false` and must not treat the note
    /// as fully successful. Same contract as [`Self::note_spawn_with_parent`].
    /// Trashed / pending-despawn ids are cleared (forget + optional hard remove)
    /// before seed — including GC'd rows that only linger in `pending_despawns`.
    #[must_use = "seed/props failure; do not ignore"]
    pub fn note_spawn(
        &mut self,
        entity_id: u32,
        flags: u32,
        color: [f32; 4],
        blake3: String,
    ) -> bool {
        self.clear_trashed_for_reseed(entity_id);
        let fresh = !self.store.contains(entity_id);
        if fresh && !self.store.seed_node(entity_id, None) {
            return false;
        }
        if !self.write_spawn_props(entity_id, flags, color, blake3) {
            if fresh {
                let _ = self.store.remove_node_sparse(entity_id);
            }
            return false;
        }
        true
    }

    /// Seed a full [`SceneEntry`] (including `half_extent` for cuboid proxies; S12).
    #[must_use = "seed/props failure; do not ignore"]
    pub fn note_spawn_entry(&mut self, entry: &SceneEntry) -> bool {
        let was_live = self.store.is_live(entry.entity_id);
        let color = [
            entry.r,
            entry.g,
            entry.b,
            if entry.a == 0.0 { 1.0 } else { entry.a },
        ];
        if !self.note_spawn_with_parent(
            entry.entity_id,
            entry.parent_entity_id,
            entry.flags,
            color,
            entry.blake3.clone(),
        ) {
            return false;
        }
        if entry.half_extent.is_finite()
            && entry.half_extent > 0.0
            && !self
                .apply_set_field(
                    entry.entity_id,
                    edit_field_id::HALF_EXTENT,
                    PropValue::F32(entry.half_extent),
                )
                .is_success()
        {
            if !was_live {
                let _ = self.store.remove_node_sparse(entry.entity_id);
            }
            return false;
        }
        true
    }

    /// Seed or overwrite including creative parent (x00b8 boot / scene install).
    /// Returns `false` if seed or props apply fails.
    ///
    /// Rollback on props failure: **fresh** insert → `remove_node_sparse` (no half-write).
    /// **Re-seed** (`was_live`): parent link from `seed_node` and any props already
    /// applied in this call are **left as-is** (no snapshot undo); caller sees
    /// `false` and must not treat the note as fully successful.
    /// Trashed / pending-despawn ids are cleared before seed (see [`Self::note_spawn`]).
    #[must_use = "seed/props failure; do not ignore"]
    pub fn note_spawn_with_parent(
        &mut self,
        entity_id: u32,
        parent_entity_id: u32,
        flags: u32,
        color: [f32; 4],
        blake3: String,
    ) -> bool {
        self.clear_trashed_for_reseed(entity_id);
        let was_live = self.store.is_live(entity_id);
        if !self
            .store
            .seed_node(entity_id, wire_parent(parent_entity_id))
        {
            return false;
        }
        if !self.write_spawn_props(entity_id, flags, color, blake3) {
            if !was_live {
                let _ = self.store.remove_node_sparse(entity_id);
            }
            return false;
        }
        true
    }

    /// Write FLAGS / COLOR / BLAKE3. Returns `false` on the first SetProperty failure
    /// (does not continue applying later fields — limits lamport advance / partial write).
    fn write_spawn_props(
        &mut self,
        entity_id: u32,
        flags: u32,
        color: [f32; 4],
        blake3: String,
    ) -> bool {
        if !self
            .apply_set_field(entity_id, edit_field_id::FLAGS, PropValue::U32(flags))
            .is_success()
        {
            return false;
        }
        if !self
            .apply_set_field(
                entity_id,
                edit_field_id::COLOR_RGBA,
                PropValue::F32x4(color),
            )
            .is_success()
        {
            return false;
        }
        if !blake3.is_empty()
            && !self
                .apply_set_field(
                    entity_id,
                    edit_field_id::BLAKE3,
                    PropValue::Bytes(blake3.into_bytes()),
                )
                .is_success()
        {
            return false;
        }
        true
    }

    /// Logical delete: MoveNode to trash (no FreeSlot; FrameBridge owns dense free).
    ///
    /// On **first** success returns the restore parent for Undo (`None` = world
    /// root) and records [`TrashStore`]. Does **not** prune undo (use
    /// [`Self::note_despawn_undo`]). Caller owns [`Self::pending_despawns`].
    ///
    /// **Idempotent re-entry** (already trashed): returns `Some(None)` — this is
    /// **not** a restore parent. Intent wiring must keep `from_parent` from the
    /// first trash (or `note_despawn_undo`), never from a later re-entry.
    ///
    /// On failure the store is left unchanged (child 退避 is atomic). Missing /
    /// invalid ids only clear SoftLease / trash index — **no** hard remove of a
    /// still-present node after a failed evacuate.
    #[must_use = "prev_parent needed for note_despawn_undo (first trash only)"]
    pub fn note_despawn(&mut self, entity_id: u32) -> Option<Option<u32>> {
        if is_trash_entity_id(entity_id) || entity_id == u32::MAX {
            return None;
        }
        // Idempotent: already trashed — keep index / SoftLease clear; no Ok(TRASH).
        // `Some(None)` ≠ "was world-rooted"; do not feed Undo from_parent.
        if self.store.is_trashed(entity_id) {
            self.trash.note(entity_id, self.lease_tick);
            self.soft_leases.clear(entity_id);
            return Some(None);
        }
        let ts = self.next_ts();
        match self.store.move_to_trash_sparse(entity_id, ts) {
            Ok(restore_parent) => {
                self.trash.note(entity_id, self.lease_tick);
                self.soft_leases.clear(entity_id);
                Some(restore_parent)
            }
            Err(ApplyOutcome::RejectedMissing) | Err(ApplyOutcome::RejectedInvalidId) => {
                if !self.store.contains(entity_id) {
                    self.trash.forget(entity_id);
                    self.soft_leases.clear(entity_id);
                }
                None
            }
            Err(_) => None,
        }
    }

    /// Record a barrier-confirmed Reparent for the operator's undo stack (x00e1).
    ///
    /// `from_parent` / `to_parent` are wire parents (`0` = world root).
    /// Recording only — applying inverse still requires Intent / edit lane
    /// (tip + EditCommit + FrameBridge) before production use.
    ///
    /// No-op when `child` is no longer live (e.g. trash / GC raced ahead of
    /// barrier Ok) so missing ids do not re-enter the stack.
    pub fn note_reparent_undo(
        &mut self,
        operator: &[u8],
        child: u32,
        from_parent: u32,
        to_parent: u32,
    ) {
        if !self.store.is_live(child) {
            return;
        }
        if is_trash_entity_id(to_parent) {
            // Despawn undo uses [`Self::note_despawn_undo`].
            return;
        }
        let t = SlotTransition {
            child,
            from: wire_parent(from_parent),
            to: wire_parent(to_parent),
        };
        if let Some(stack) = self.undo_stacks.get_mut(operator) {
            stack.push(t);
        } else {
            let mut stack = SlotUndoStack::default();
            stack.push(t);
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
    }

    /// Record logical delete for undo (MoveNode → [`TRASH_ENTITY_ID`]).
    ///
    /// Call after a successful [`Self::note_despawn`] / [`Self::note_live_despawn`]
    /// while the node is still under trash (before GC). `from_parent` is the wire
    /// parent before trash (`0` = world root).
    ///
    /// **Test / Intent peel only** — HostLoop does not call this yet; drop
    /// `cfg(test)` when Undo Intent wires operator + first-trash `from_parent`.
    #[cfg(test)]
    pub fn note_despawn_undo(&mut self, operator: &[u8], child: u32, from_parent: u32) {
        if !self.store.is_trashed(child) {
            return;
        }
        let t = SlotTransition {
            child,
            from: wire_parent(from_parent),
            to: Some(TRASH_ENTITY_ID),
        };
        if let Some(stack) = self.undo_stacks.get_mut(operator) {
            stack.push(t);
        } else {
            let mut stack = SlotUndoStack::default();
            stack.push(t);
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
    }

    /// Drop undo/redo entries whose **`child`** is `entity_id` (session spawn cancel).
    ///
    /// Does **not** strip entries that only mention the id as `from` / `to`
    /// (parent role). Canonical trash deletes keep stack entries for restore /
    /// GC No-op.
    fn prune_undo_for_entity(&mut self, entity_id: u32) {
        self.undo_stacks.retain(|_, stack| {
            stack.discard_child(entity_id);
            stack.undo_len() > 0 || stack.redo_len() > 0
        });
    }

    /// **Test / library peel only** — sparse Move without tip / EditCommit /
    /// FrameBridge. Production must not call this until Undo Intent is wired
    /// (§3.3). Uses host-sequenced `actor_id` (0); operator key is `session_pub`.
    #[cfg(test)]
    pub fn undo_reparent(&mut self, operator: &[u8]) -> Result<Option<SlotTransition>, UndoError> {
        self.undo_reparent_sparse_peel(operator, HOST_ACTOR_ID)
    }

    /// **Test / library peel only** — see [`Self::undo_reparent`].
    #[cfg(test)]
    pub fn redo_reparent(&mut self, operator: &[u8]) -> Result<Option<SlotTransition>, UndoError> {
        self.redo_reparent_sparse_peel(operator, HOST_ACTOR_ID)
    }

    #[cfg(test)]
    fn undo_reparent_sparse_peel(
        &mut self,
        operator: &[u8],
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(mut stack) = self.undo_stacks.remove(operator) else {
            return Ok(None);
        };
        let result = stack.undo_checked_store_sparse(&mut self.store, actor_id);
        if let Ok(Some(inv)) = &result {
            // Restore-from-trash: drop Save projection + trash index.
            if self.store.is_live(inv.child) {
                self.trash.forget(inv.child);
                self.pending_despawns.remove(&inv.child);
            }
        }
        if stack.undo_len() > 0 || stack.redo_len() > 0 {
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
        result
    }

    #[cfg(test)]
    fn redo_reparent_sparse_peel(
        &mut self,
        operator: &[u8],
        actor_id: u64,
    ) -> Result<Option<SlotTransition>, UndoError> {
        let Some(mut stack) = self.undo_stacks.remove(operator) else {
            return Ok(None);
        };
        let result = stack.redo_store_sparse(&mut self.store, actor_id);
        if stack.undo_len() > 0 || stack.redo_len() > 0 {
            self.undo_stacks.insert(operator.to_vec(), stack);
        }
        result
    }

    #[cfg(test)]
    fn undo_len_for(&self, operator: &[u8]) -> usize {
        self.undo_stacks
            .get(operator)
            .map(|s| s.undo_len())
            .unwrap_or(0)
    }

    /// Record a session spawn for Save body `spawns` (overlay live path skips; tests / fold residual).
    #[allow(dead_code)]
    pub fn note_pending_spawn(&mut self, pending: PendingSpawn) {
        let eid = pending.entry.entity_id;
        self.reserved.remove(&eid);
        self.pending_despawns.remove(&eid);
        self.pending_spawns.insert(eid, pending);
    }

    /// Mark an overlay CAS success (before physics). Save merges overlay, not `spawns`.
    pub fn note_overlay_spawn(&mut self, entity_id: u32) {
        self.reserved.remove(&entity_id);
        self.pending_despawns.remove(&entity_id);
        self.pending_spawns.remove(&entity_id);
        // A fresh CAS supersedes any older resync memory; a forget *after* this re-inserts.
        self.resync_forgot_overlay.remove(&entity_id);
        self.overlay_entity_ids.insert(entity_id);
    }

    pub fn is_overlay_entity(&self, entity_id: u32) -> bool {
        self.overlay_entity_ids.contains(&entity_id)
    }

    /// Drop overlay membership after world DELETE compensate / failed spawn cleanup.
    pub fn clear_overlay_entity(&mut self, entity_id: u32) {
        self.overlay_entity_ids.remove(&entity_id);
        self.resync_forgot_overlay.remove(&entity_id);
    }

    /// Drop a reserved id when spawn never reaches physics-ok (x00b9); return to freelist.
    pub fn release_reserved(&mut self, entity_id: u32) {
        if self.reserved.remove(&entity_id) {
            self.freelist.push(entity_id);
        }
    }

    /// Whether [`Self::note_live_despawn`] would succeed without mutating (x0110).
    ///
    /// Overlay / pending-spawn cancel and already-trashed re-entry are `true`.
    /// Canonical trash uses [`SceneStore::preflight_move_to_trash_sparse`] with
    /// the same host `next_ts` the mutating path would take. Call **before**
    /// overlay DELETE / XPBD remove so a would-be [`NoteLiveDespawn::Failed`]
    /// never follows irreversible side effects.
    #[must_use]
    pub fn preflight_live_despawn(&self, entity_id: u32) -> bool {
        if is_trash_entity_id(entity_id) || entity_id == u32::MAX {
            return false;
        }
        if self.pending_spawns.contains_key(&entity_id)
            || self.overlay_entity_ids.contains(&entity_id)
            || self.session_duplicates.contains_key(&entity_id)
        {
            return true;
        }
        if self.store.is_trashed(entity_id) {
            return true;
        }
        let ts = self.next_ts();
        self.store
            .preflight_move_to_trash_sparse(entity_id, ts)
            .is_ok()
    }

    /// Live despawn: overlay / pending spawn cancel → freelist hard remove; canonical →
    /// trash MoveNode + Save `pending_despawns` projection.
    ///
    /// Already-trashed re-entry keeps `pending_despawns` (idempotent
    /// [`NoteLiveDespawn::Trashed`]). Production HostLoop does **not** record
    /// despawn Undo yet (non-guarantee; Intent).
    ///
    /// Prefer [`Self::preflight_live_despawn`] before physics/overlay side
    /// effects. Overlay HTTP may still race after prepare; HostLoop restores
    /// XPBD from `ReadyDespawn.compensate_entry` when
    /// [`NoteLiveDespawn::Failed`] leaves sparse live.
    #[must_use = "outcome distinguishes trash / recycle / failure for tip Accept"]
    pub fn note_live_despawn(&mut self, entity_id: u32) -> NoteLiveDespawn {
        self.note_live_despawn_inner(entity_id, false)
    }

    /// Variant for `DespawnPrepare::Overlay` where world-server already deleted the overlay row;
    /// never records `pending_despawns` even if a concurrent `EditDuplicate` raced between HTTP
    /// DELETE and physics apply (S12).
    #[must_use = "outcome distinguishes trash / recycle / failure for tip Accept"]
    pub fn note_live_despawn_overlay_deleted(&mut self, entity_id: u32) -> NoteLiveDespawn {
        self.note_live_despawn_inner(entity_id, true)
    }

    fn note_live_despawn_inner(
        &mut self,
        entity_id: u32,
        overlay_already_deleted: bool,
    ) -> NoteLiveDespawn {
        self.reserved.remove(&entity_id);
        self.resync_forgot_overlay.remove(&entity_id);
        for desc_id in self.subtree_entity_ids(entity_id) {
            self.grab_leases.remove(&desc_id);
        }
        // S12: if a pending_spawn source is despawned while barrier-confirmed live duplicates
        // still depend on it, transfer its SpawnTicket to the lowest confirmed duplicate and
        // repoint sibling duplicates so Room Save keeps full SpawnTicket provenance.
        // Never promote `in_flight_duplicate_ids` (not yet confirmed in physics; may roll back).
        let removed_pending = self.pending_spawns.remove(&entity_id);
        if let Some(mut pending) = removed_pending {
            let mut dependents: Vec<u32> = self
                .session_duplicates
                .iter()
                .filter_map(|(&dup_id, &src_id)| {
                    (src_id == entity_id
                        && self.store.is_live(dup_id)
                        && !self.in_flight_duplicate_ids.contains(&dup_id))
                    .then_some(dup_id)
                })
                .collect();
            dependents.sort_unstable();
            if let Some(&promoted_id) = dependents.first() {
                self.session_duplicates.remove(&promoted_id);
                if let Some(pose) = self.duplicate_committed_poses.remove(&promoted_id) {
                    pending.entry.x = pose.x;
                    pending.entry.y = pose.y;
                    pending.entry.z = pose.z;
                    pending.entry.qx = pose.qx;
                    pending.entry.qy = pose.qy;
                    pending.entry.qz = pose.qz;
                    pending.entry.qw = pose.qw;
                    if pose.sx > 0.0 && pose.sx.is_finite() {
                        pending.entry.sx = pose.sx;
                    }
                    if pose.sy > 0.0 && pose.sy.is_finite() {
                        pending.entry.sy = pose.sy;
                    }
                    if pose.sz > 0.0 && pose.sz.is_finite() {
                        pending.entry.sz = pose.sz;
                    }
                }
                pending.entry.entity_id = promoted_id;
                self.pending_spawns.insert(promoted_id, pending);
                for &sibling_id in &dependents[1..] {
                    self.session_duplicates.insert(sibling_id, promoted_id);
                }
            }
            self.freelist.push(entity_id);
            let _ = self.store.remove_node_sparse(entity_id);
            self.trash.forget(entity_id);
            self.soft_leases.clear(entity_id);
            self.prune_undo_for_entity(entity_id);
            return NoteLiveDespawn::SessionRecycled;
        }
        // S12: if an overlay source still exists in world-server (`!overlay_already_deleted`)
        // and has barrier-confirmed live duplicates, defer deletion to Save (`pending_despawns`)
        // so world-server verifies duplicates against pre-despawn `merged_entries`.
        let keep_overlay_for_dup_save = !overlay_already_deleted
            && self.overlay_entity_ids.contains(&entity_id)
            && self.has_live_duplicate_from_source(entity_id);
        let session_cancel = if keep_overlay_for_dup_save {
            self.overlay_entity_ids.remove(&entity_id);
            false
        } else {
            self.overlay_entity_ids.remove(&entity_id)
                || self.session_duplicates.remove(&entity_id).is_some()
                || overlay_already_deleted
        };
        self.in_flight_duplicate_ids.remove(&entity_id);
        self.duplicate_committed_poses.remove(&entity_id);
        if session_cancel {
            self.freelist.push(entity_id);
            let _ = self.store.remove_node_sparse(entity_id);
            self.trash.forget(entity_id);
            self.soft_leases.clear(entity_id);
            self.prune_undo_for_entity(entity_id);
            NoteLiveDespawn::SessionRecycled
        } else if self.session_created_nodes.contains(&entity_id) {
            // S13: session-created nodes move to Trash (supporting Despawn Undo) without
            // emitting a world-server `pending_despawns` entry (canonical scene has no row).
            match self.note_despawn(entity_id) {
                Some(restore_parent) => NoteLiveDespawn::Trashed { restore_parent },
                None => {
                    if self.store.is_trashed(entity_id) {
                        NoteLiveDespawn::Trashed {
                            restore_parent: None,
                        }
                    } else {
                        NoteLiveDespawn::Failed
                    }
                }
            }
        } else {
            self.pending_despawns.insert(entity_id);
            match self.note_despawn(entity_id) {
                Some(restore_parent) => NoteLiveDespawn::Trashed { restore_parent },
                None => {
                    if self.store.is_trashed(entity_id) {
                        // Race: still trashed — keep Save projection.
                        NoteLiveDespawn::Trashed {
                            restore_parent: None,
                        }
                    } else {
                        // Never left the live tree — do not claim a Save delete.
                        self.pending_despawns.remove(&entity_id);
                        NoteLiveDespawn::Failed
                    }
                }
            }
        }
    }

    /// Drop every session trace of an id that the **world already lacks** (overlay DELETE
    /// committed; P2-6 resync). Never records a Save `pending_despawns` projection — the
    /// canonical world has nothing to delete, so projecting one would make Save fail.
    ///
    /// Overlay / pending-spawn ids take the [`Self::note_live_despawn`] session path
    /// (freelist recycle). If the overlay mark was already lost (concurrent Save /
    /// compensate), the row is hard-removed without touching the freelist.
    pub fn forget_world_absent_entity(&mut self, entity_id: u32) {
        let was_overlay = self.overlay_entity_ids.contains(&entity_id);
        if was_overlay {
            // World already lacks this overlay row — never defer to `pending_despawns` (S12).
            let _ = self.note_live_despawn_overlay_deleted(entity_id);
            // After the despawn (which clears stale memory): remember this forget.
            self.resync_forgot_overlay.insert(entity_id);
            return;
        }
        if self.pending_spawns.contains_key(&entity_id) {
            let _ = self.note_live_despawn(entity_id);
            return;
        }
        self.reserved.remove(&entity_id);
        self.pending_despawns.remove(&entity_id);
        self.session_duplicates.remove(&entity_id);
        let _ = self.store.remove_node_sparse(entity_id);
        self.trash.forget(entity_id);
        self.soft_leases.clear(entity_id);
        self.prune_undo_for_entity(entity_id);
    }

    /// Re-mark an overlay spawn **only if** a resync forgot its mark between CAS and physics
    /// apply (world-reused id, P2-6). Unlike an unconditional [`Self::note_overlay_spawn`] this
    /// never revives a mark that Save legitimately cleared (the row became canonical).
    pub fn reassert_overlay_if_forgotten(&mut self, entity_id: u32) {
        if self.resync_forgot_overlay.remove(&entity_id) {
            self.note_overlay_spawn(entity_id);
        }
    }
    /// True when Failed-path must put the mesh back so SceneStore live ↔ XPBD
    /// existence stay aligned (x0110). Pure decision for HostLoop + tests.
    #[inline]
    #[must_use]
    pub fn despawn_failed_needs_physics_restore(
        physics_removed: bool,
        sparse_still_live: bool,
    ) -> bool {
        physics_removed && sparse_still_live
    }

    /// Clear only the Save-folded pending ids actually sent in `patches` (and the overlay ids
    /// snapshotted at Save start) so concurrent spawns/duplicates/despawns added during the HTTP
    /// round-trip are never lost (S12).
    pub fn clear_save_pending_matching(
        &mut self,
        patches: &crate::room_token::SceneSavePatches,
        saved_overlays: &[u32],
    ) {
        for s in &patches.spawns {
            self.pending_spawns.remove(&s.entry.entity_id);
        }
        for d in &patches.duplicates {
            self.session_duplicates.remove(&d.entry.entity_id);
            self.duplicate_committed_poses.remove(&d.entry.entity_id);
        }
        for &eid in saved_overlays {
            self.overlay_entity_ids.remove(&eid);
            self.resync_forgot_overlay.remove(&eid);
        }
        for &entity_id in &patches.despawns {
            if self.pending_despawns.remove(&entity_id) {
                let _ = self.store.remove_node_sparse(entity_id);
                self.trash.forget(entity_id);
                self.soft_leases.clear(entity_id);
            }
        }
    }

    /// Clear all Save-folded pending state (used in tests / full room reset).
    #[cfg(test)]
    pub fn clear_save_pending(&mut self) {
        self.pending_spawns.clear();
        self.overlay_entity_ids.clear();
        self.session_duplicates.clear();
        self.in_flight_duplicate_ids.clear();
        self.duplicate_committed_poses.clear();
        self.resync_forgot_overlay.clear();
        for entity_id in self.pending_despawns.drain() {
            let _ = self.store.remove_node_sparse(entity_id);
            self.trash.forget(entity_id);
            self.soft_leases.clear(entity_id);
        }
    }

    /// Restore store after a live op that never completed barrier (tip unchanged).
    ///
    /// Returns `false` if the compensating apply failed (SSoT may remain optimistic).
    /// Callers that rolled forward several ops must invoke this in **reverse** order.
    #[must_use = "rollback failure leaves optimistic SSoT; callers must not ignore"]
    pub fn rollback_mirrors(&mut self, ready: &ReadyLiveEdit) -> bool {
        let ok = match ready {
            ReadyLiveEdit::Reparent {
                op, prev_parent, ..
            } => self
                .apply_reparent(op.child_entity_id, *prev_parent)
                .is_success(),
            ReadyLiveEdit::SetField {
                ops, prev_values, ..
            } => {
                // Reverse order so multi-axis POS / multi-field batches undo LIFO.
                if ops.len() != prev_values.len() {
                    log::error!(
                        "live edit rollback: ops/prev_values len mismatch {} vs {}",
                        ops.len(),
                        prev_values.len()
                    );
                    return false;
                }
                let mut ok = true;
                for (op, prev_value) in ops.iter().zip(prev_values.iter()).rev() {
                    // None = POS SoftLease-only (no-op) or unset sparse field (remove on rollback).
                    let Some(prev_bytes) = prev_value.as_deref() else {
                        if !alchemy_protocol::is_transform_field_id(op.field_id) {
                            let _ = self.store.remove_property(op.entity_id, op.field_id);
                        }
                        continue;
                    };
                    let Some(value) = prop_from_field_bytes(op.field_id, prev_bytes) else {
                        log::error!(
                            "live edit rollback: cannot decode prev_value field_id={} entity={}",
                            op.field_id,
                            op.entity_id
                        );
                        return false;
                    };
                    if !self
                        .apply_set_field(op.entity_id, op.field_id, value)
                        .is_success()
                    {
                        ok = false;
                    }
                }
                ok
            }
            ReadyLiveEdit::Duplicate { plan, .. } => {
                let mut ok = true;
                for &(_, new_cid) in &plan.remap.component_map {
                    if self.store.component(new_cid).is_some()
                        && !self.apply_detach_component(new_cid).is_success()
                    {
                        ok = false;
                    }
                }
                for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                    self.soft_leases.clear(new_eid);
                    self.session_duplicates.remove(&new_eid);
                    self.in_flight_duplicate_ids.remove(&new_eid);
                    self.duplicate_committed_poses.remove(&new_eid);
                    if self.store.contains(new_eid) && !self.store.remove_node_sparse(new_eid) {
                        ok = false;
                    }
                }
                ok
            }
            ReadyLiveEdit::CreateNode { entity_id, .. } => {
                self.soft_leases.clear(*entity_id);
                self.session_created_nodes.remove(entity_id);
                if self.store.contains(*entity_id) {
                    self.store.remove_node_sparse(*entity_id)
                } else {
                    true
                }
            }
            ReadyLiveEdit::RestoreFromTrash {
                entity_id,
                was_canonical,
                ..
            } => {
                if *was_canonical {
                    self.pending_despawns.insert(*entity_id);
                }
                self.note_despawn(*entity_id).is_some()
            }
            ReadyLiveEdit::SpawnPrefab { plan, .. } => {
                let mut ok = true;
                for &(_, new_cid) in &plan.remap.component_map {
                    if self.store.component(new_cid).is_some()
                        && !self.apply_detach_component(new_cid).is_success()
                    {
                        ok = false;
                    }
                }
                for &(_, new_eid) in plan.remap.entity_map.iter().rev() {
                    self.soft_leases.clear(new_eid);
                    self.session_created_nodes.remove(&new_eid);
                    self.overlay_entity_ids.remove(&new_eid);
                    if self.store.contains(new_eid) && !self.store.remove_node_sparse(new_eid) {
                        ok = false;
                    }
                }
                ok
            }
            ReadyLiveEdit::Batch { rollback, .. } => {
                self.restore_batch_snapshot(rollback);
                true
            }
        };
        if !ok {
            log::error!(
                "live edit rollback failed (tip unchanged; SSoT may stay optimistic): {:?}",
                ready.proposal().op_id
            );
        }
        ok
    }
}

/// Map [`ApplyOutcome`] → wire `edit_reject` (facade quarantine already covered
/// expected_parent / presence; this is the store residual).
pub fn edit_reject_for_apply(outcome: ApplyOutcome) -> u32 {
    use alchemy_protocol::edit_reject;
    match outcome {
        ApplyOutcome::Applied | ApplyOutcome::AppliedAsReparent => edit_reject::NONE,
        ApplyOutcome::RejectedCycle => edit_reject::CYCLE,
        ApplyOutcome::RejectedStale => edit_reject::STALE_PRECONDITION,
        ApplyOutcome::RejectedMissing => edit_reject::NOT_FOUND,
        // `u32::MAX` / corrupt id: edit quarantine usually blocks earlier; still
        // map if a residual reaches apply_sparse (defense-in-depth → PAYLOAD).
        ApplyOutcome::RejectedInvalidId => edit_reject::PAYLOAD,
        // Depth / clock are store gates, not graph CYCLE.
        ApplyOutcome::RejectedDepthExceeded | ApplyOutcome::RejectedClockDrift => {
            edit_reject::APPLY
        }
    }
}

#[inline]
fn wire_parent(parent_entity_id: u32) -> Option<u32> {
    if parent_entity_id == 0 {
        None
    } else {
        Some(parent_entity_id)
    }
}

fn prop_from_field_bytes(field_id: u32, bytes: &[u8]) -> Option<PropValue> {
    lookup_field_spec(field_id)?.decode_and_validate(bytes)
}

/// Snapshot of sparse [`LiveEditLedger`] state for atomic multi-op batch rollback (S13).
#[derive(Clone, Debug)]
pub struct BatchRollbackSnapshot {
    pub store: Box<SceneStore>,
    pub pending_despawns: HashSet<u32>,
    pub session_created_nodes: HashSet<u32>,
    pub session_duplicates: HashMap<u32, u32>,
    pub trash: TrashStore,
    pub next_component_id: u64,
    pub grab_leases: HashMap<u32, u64>,
}

/// One physics-facing sub-operation inside [`ReadyLiveEdit::Batch`] (S13).
#[derive(Clone, Debug)]
pub enum BatchPhysicsOp {
    Reparent(EditReparent),
    SetField(EditSetField),
    CreateNode {
        entity_id: u32,
        parent_entity_id: u32,
        pose: [f64; 10],
        flags: u32,
        half_extent: f32,
        primitive_kind: u32,
    },
    Despawn {
        entity_id: u32,
        to_trash: bool,
        restore_parent: u32,
    },
}

/// Per-node physics materialization metadata for [`ReadyLiveEdit::SpawnPrefab`] (S13).
#[derive(Clone, Copy, Debug)]
pub struct PrefabSpawnPhysicsMeta {
    pub entity_id: u32,
    pub flags: u32,
    pub half_extent: f32,
    pub primitive_kind: u32,
    pub is_mesh: bool,
    pub color: [f32; 4],
}

/// Accepted live op awaiting FrameBridge queue + barrier before tip/Commit.
#[derive(Clone, Debug)]
pub enum ReadyLiveEdit {
    Reparent {
        proposal: EditProposal,
        op: EditReparent,
        prev_parent: u32,
        /// Acquiring actor fixed on Ready (x00f3 accept Commit; not table re-lookup).
        lease_holder_actor_id: u64,
    },
    SetField {
        proposal: EditProposal,
        /// One or more SetField ops (x00f4: POS batch 1..=3 same entity).
        ops: Vec<EditSetField>,
        /// Parallel to `ops`; `None` for POS SoftLease-only (x00f2) or previously unset sparse fields.
        prev_values: Vec<Option<Vec<u8>>>,
        /// Acquiring actor fixed on Ready (x00f3 accept Commit; not table re-lookup).
        lease_holder_actor_id: u64,
    },
    /// Subtree duplicate awaiting physics clone + barrier before tip/Commit (S11).
    Duplicate {
        proposal: EditProposal,
        offset: [f64; 3],
        plan: DuplicatePlan,
        lease_holder_actor_id: u64,
    },
    /// Live empty/primitive node creation awaiting physics spawn + barrier (S13).
    CreateNode {
        proposal: EditProposal,
        entity_id: u32,
        parent_entity_id: u32,
        pose: [f64; 10],
        flags: u32,
        half_extent: f32,
        primitive_kind: u32,
        lease_holder_actor_id: u64,
    },
    /// Despawn Undo (Trash restore) awaiting physics restore + barrier (S13).
    RestoreFromTrash {
        proposal: EditProposal,
        entity_id: u32,
        restore_parent: u32,
        was_canonical: bool,
        lease_holder_actor_id: u64,
    },
    /// Subtree Prefab Take Out awaiting physics materialize + barrier (S13).
    SpawnPrefab {
        proposal: EditProposal,
        plan: DuplicatePlan,
        poses: Vec<(u32, PrefabNodeTrs)>,
        offset: [f64; 3],
        metas: Vec<PrefabSpawnPhysicsMeta>,
        /// World-server overlay entity IDs registered for mesh nodes; compensated on queue/barrier fail.
        registered_world_ids: Vec<u32>,
        lease_holder_actor_id: u64,
    },
    /// Atomic multi-op transaction applied in one `scene_rev` (S13).
    Batch {
        proposal: EditProposal,
        physics_ops: Vec<BatchPhysicsOp>,
        rollback: BatchRollbackSnapshot,
        lease_holder_actor_id: u64,
    },
}

impl ReadyLiveEdit {
    pub fn proposal(&self) -> &EditProposal {
        match self {
            Self::Reparent { proposal, .. }
            | Self::SetField { proposal, .. }
            | Self::Duplicate { proposal, .. }
            | Self::CreateNode { proposal, .. }
            | Self::RestoreFromTrash { proposal, .. }
            | Self::SpawnPrefab { proposal, .. }
            | Self::Batch { proposal, .. } => proposal,
        }
    }

    /// Acquiring actor fixed when Ready is built (barrier accept; not SoftLease table re-lookup).
    #[inline]
    pub fn lease_holder_actor_id(&self) -> u64 {
        match self {
            Self::Reparent {
                lease_holder_actor_id,
                ..
            }
            | Self::SetField {
                lease_holder_actor_id,
                ..
            }
            | Self::Duplicate {
                lease_holder_actor_id,
                ..
            }
            | Self::CreateNode {
                lease_holder_actor_id,
                ..
            }
            | Self::RestoreFromTrash {
                lease_holder_actor_id,
                ..
            }
            | Self::SpawnPrefab {
                lease_holder_actor_id,
                ..
            }
            | Self::Batch {
                lease_holder_actor_id,
                ..
            } => *lease_holder_actor_id,
        }
    }
}

pub struct LiveEditInbox {
    rx: Mutex<Receiver<ReadyLiveEdit>>,
}

impl LiveEditInbox {
    pub fn pair() -> (Sender<ReadyLiveEdit>, Self) {
        let (tx, rx) = mpsc::channel();
        (tx, Self { rx: Mutex::new(rx) })
    }

    pub fn try_recv(&self) -> Option<ReadyLiveEdit> {
        self.rx.lock().ok()?.try_recv().ok()
    }

    pub fn try_recv_n(&self, max: usize) -> Vec<ReadyLiveEdit> {
        let mut out = Vec::new();
        for _ in 0..max {
            match self.try_recv() {
                Some(r) => out.push(r),
                None => break,
            }
        }
        out
    }

    #[cfg(test)]
    pub fn empty_for_test() -> Self {
        let (_tx, rx) = mpsc::channel();
        Self { rx: Mutex::new(rx) }
    }
}

/// Publishes accept `EditCommit` after barrier (host physics tick).
pub struct LiveCommitPublisher {
    session: zenoh::Session,
    edit_key: String,
    room_id: String,
    room_aead: SharedRoomAead,
    host_key: SigningKey,
}

impl LiveCommitPublisher {
    pub fn new(
        session: zenoh::Session,
        edit_key: String,
        room_id: String,
        room_aead: SharedRoomAead,
        host_key: SigningKey,
    ) -> Self {
        Self {
            session,
            edit_key,
            room_id,
            room_aead,
            host_key,
        }
    }

    /// Publish an already-signed `EditCommit` (used after atomic lock-scoped sign & log · S16).
    pub fn put_signed_commit(&self, commit: &EditCommit) {
        let plain = if commit.host_sig.is_empty() {
            let mut signed = commit.clone();
            sign_edit_commit(&self.host_key, &mut signed);
            signed.encode_to_vec()
        } else {
            commit.encode_to_vec()
        };
        match room_aead::seal_shared(&self.room_aead, &self.room_id, AeadKind::EditCommit, &plain) {
            Ok(env) => {
                if let Err(e) = self.session.put(&self.edit_key, env).wait() {
                    log::warn!("live EditCommit put failed: {e}");
                }
            }
            Err(e) => log::warn!("live EditCommit seal failed: {e}"),
        }
    }

    /// Build an unsigned host-originated `EditCommit` for Dual-AST Ring 1 ops (S15 / S16).
    pub fn make_host_ops_commit(&self, ops: &[alchemy_protocol::EditOp]) -> EditCommit {
        EditCommit {
            scene_rev: 0,
            op_id: 0,
            author_session_pub: alchemy_protocol::wire_crypto::public_key_bytes(&self.host_key)
                .to_vec(),
            accepted: true,
            reject_reason: alchemy_protocol::edit_reject::NONE,
            ops: ops.to_vec(),
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: vec![],
            host_epoch: 0,
        }
    }

    /// Build an unsigned accepted `EditCommit` from a client proposal (S16).
    pub fn make_accept_commit(proposal: &EditProposal, lease_holder_actor_id: u64) -> EditCommit {
        EditCommit {
            scene_rev: 0,
            op_id: proposal.op_id,
            author_session_pub: proposal.session_pub.clone(),
            accepted: true,
            reject_reason: alchemy_protocol::edit_reject::NONE,
            ops: proposal.ops.clone(),
            host_sig: vec![],
            lease_holder_actor_id,
            op_chain_hash: vec![],
            host_epoch: 0,
        }
    }

    /// Queue / barrier / inbox failure NACK (tip unchanged).
    pub fn publish_reject(&self, proposal: &EditProposal, reason: u32, scene_rev: u64) {
        let mut commit = EditCommit {
            scene_rev,
            op_id: proposal.op_id,
            author_session_pub: proposal.session_pub.clone(),
            accepted: false,
            reject_reason: reason,
            ops: proposal.ops.clone(),
            host_sig: vec![],
            lease_holder_actor_id: 0,
            op_chain_hash: vec![],
            host_epoch: 0,
        };
        sign_edit_commit(&self.host_key, &mut commit);
        let plain = commit.encode_to_vec();
        match room_aead::seal_shared(&self.room_aead, &self.room_id, AeadKind::EditCommit, &plain) {
            Ok(env) => {
                if let Err(e) = self.session.put(&self.edit_key, env).wait() {
                    log::warn!("live EditCommit reject put failed: {e}");
                }
            }
            Err(e) => log::warn!("live EditCommit reject seal failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::wire_crypto::{
        generate_signing_key, public_key_bytes, sign_edit_proposal,
    };

    fn proposal() -> EditProposal {
        let key = generate_signing_key();
        let mut p = EditProposal {
            session_pub: public_key_bytes(&key),
            control_seq: 1,
            base_scene_rev: 0,
            op_id: 1,
            ops: vec![],
            sig: vec![],
            room_id: "local".into(),
        };
        sign_edit_proposal(&key, &mut p);
        p
    }

    #[test]
    fn rollback_mirrors_does_not_touch_tip() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        led.tip = 7;
        let ready = ReadyLiveEdit::Reparent {
            proposal: proposal(),
            op: EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 1,
                new_parent_entity_id: 2,
            },
            prev_parent: 1,
            lease_holder_actor_id: 1,
        };
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.apply_reparent(10, 2).is_success());
        assert!(led.store().pending_patches().is_empty());
        assert!(led.rollback_mirrors(&ready));
        assert_eq!(led.tip, 7);
        assert_eq!(led.parent_of(10), 1);
        assert!(led.store().pending_patches().is_empty());
    }

    #[test]
    fn rollback_set_field_restores_flags() {
        use alchemy_protocol::encode_flags;
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        led.tip = 3;
        let prev = encode_flags(0).to_vec();
        assert!(led
            .apply_set_field(10, edit_field_id::FLAGS, PropValue::U32(7))
            .is_success());
        let ready = ReadyLiveEdit::SetField {
            proposal: proposal(),
            ops: vec![EditSetField {
                entity_id: 10,
                field_id: edit_field_id::FLAGS,
                value: encode_flags(7).to_vec(),
                expected_value_hash: vec![],
                component_id: 0,
            }],
            prev_values: vec![Some(prev)],
            lease_holder_actor_id: 1,
        };
        assert!(led.rollback_mirrors(&ready));
        assert_eq!(led.tip, 3);
        assert_eq!(led.flags_of(10), Some(0));
    }

    #[test]
    fn queue_fail_policy_lifo_rolls_failed_and_drain_tail() {
        // Mirrors host_loop: on queue fail at index i, LIFO-rollback batch[i..]
        // while keeping earlier successfully-queued ops' ledger state.
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(3, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.apply_reparent(10, 2).is_success());
        let r1 = ReadyLiveEdit::Reparent {
            proposal: proposal(),
            op: EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 1,
                new_parent_entity_id: 2,
            },
            prev_parent: 1,
            lease_holder_actor_id: 1,
        };
        assert!(led.apply_reparent(10, 3).is_success());
        let r2 = ReadyLiveEdit::Reparent {
            proposal: proposal(),
            op: EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 2,
                new_parent_entity_id: 3,
            },
            prev_parent: 2,
            lease_holder_actor_id: 1,
        };
        // Simulate: r1 queued OK; r2 queue fails → rollback tail [r2] only.
        let batch = [r1, r2];
        let fail_idx = 1;
        for ready in batch[fail_idx..].iter().rev() {
            assert!(led.rollback_mirrors(ready));
        }
        assert_eq!(led.parent_of(10), 2);
        // If fail were at 0, LIFO [r2,r1] restores root parent 1.
        assert!(led.apply_reparent(10, 3).is_success());
        for ready in batch[0..].iter().rev() {
            assert!(led.rollback_mirrors(ready));
        }
        assert_eq!(led.parent_of(10), 1);
    }

    #[test]
    fn rollback_mirrors_lifo_restores_final_parent() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(3, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        // 10: 1 → 2 → 3
        assert!(led.apply_reparent(10, 2).is_success());
        let r1 = ReadyLiveEdit::Reparent {
            proposal: proposal(),
            op: EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 1,
                new_parent_entity_id: 2,
            },
            prev_parent: 1,
            lease_holder_actor_id: 1,
        };
        assert!(led.apply_reparent(10, 3).is_success());
        let r2 = ReadyLiveEdit::Reparent {
            proposal: proposal(),
            op: EditReparent {
                child_entity_id: 10,
                expected_parent_entity_id: 2,
                new_parent_entity_id: 3,
            },
            prev_parent: 2,
            lease_holder_actor_id: 1,
        };
        assert_eq!(led.parent_of(10), 3);
        // FIFO would leave parent=2; LIFO restores 1.
        let awaiting = [r1, r2];
        for ready in awaiting.iter().rev() {
            assert!(led.rollback_mirrors(ready));
        }
        assert_eq!(led.parent_of(10), 1);
    }

    #[test]
    fn depth_exceeded_is_apply_not_cycle() {
        use alchemy_shared_sim::MAX_PARENT_HOPS;
        let mut led = LiveEditLedger::default();
        // Same topology as scene_store::move_under_deeper_than_max_parent_hops_rejects_depth:
        // chain 0→1→…→MAX (MAX edges leaf→root); attach outsider under leaf.
        let mut lamport = 1u64;
        let spawn =
            |led: &mut LiveEditLedger, lamport: &mut u64, node: u32, parent: Option<u32>| {
                let outcome = led.store_mut().apply_sparse(CrdtOp::SpawnNode {
                    ts: OpTimestamp::new(*lamport, HOST_ACTOR_ID),
                    node,
                    parent,
                });
                assert!(outcome.is_success(), "spawn {node}: {outcome:?}");
                *lamport += 1;
            };
        spawn(&mut led, &mut lamport, 0, None);
        for i in 1..=MAX_PARENT_HOPS as u32 {
            spawn(&mut led, &mut lamport, i, Some(i - 1));
        }
        let leaf = MAX_PARENT_HOPS as u32;
        let outsider = leaf + 1;
        spawn(&mut led, &mut lamport, outsider, None);
        let outcome = led.apply_reparent(outsider, leaf);
        assert_eq!(outcome, ApplyOutcome::RejectedDepthExceeded);
        assert_eq!(
            edit_reject_for_apply(outcome),
            alchemy_protocol::edit_reject::APPLY
        );
        assert_ne!(
            edit_reject_for_apply(outcome),
            alchemy_protocol::edit_reject::CYCLE
        );
    }

    #[test]
    fn facade_has_no_hashmap_mirrors() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(5, 0, 3, [0.1, 0.2, 0.3, 1.0], "ab".repeat(32)));
        assert!(led.contains_entity(5));
        assert_eq!(led.flags_of(5), Some(3));
        assert_eq!(led.color_of(5), Some([0.1, 0.2, 0.3, 1.0]));
        let hex = "ab".repeat(32);
        assert_eq!(
            led.blake3_bytes(5)
                .and_then(|b| std::str::from_utf8(b).ok()),
            Some(hex.as_str())
        );
        assert_eq!(led.parent_of(5), 0);
        // SSoT is the store only; facade Move/Set leave no SimPatch backlog.
        assert_eq!(led.store().len(), 1);
        assert!(led.store().pending_patches().is_empty());
    }

    #[test]
    fn facade_reparent_undo_redo_restores_parent() {
        let op_a = b"operator-a";
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.apply_reparent(10, 2).is_success());
        led.note_reparent_undo(op_a, 10, 1, 2);
        assert_eq!(led.parent_of(10), 2);
        assert_eq!(led.undo_len_for(op_a), 1);

        let applied = led.undo_reparent(op_a).unwrap().unwrap();
        assert_eq!(applied.to, Some(1));
        assert_eq!(led.parent_of(10), 1);
        assert!(led.store().pending_patches().is_empty());

        let applied = led.redo_reparent(op_a).unwrap().unwrap();
        assert_eq!(applied.to, Some(2));
        assert_eq!(led.parent_of(10), 2);
    }

    #[test]
    fn facade_undo_stale_after_foreign_reparent() {
        let op_a = b"operator-a";
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(3, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.apply_reparent(10, 2).is_success());
        led.note_reparent_undo(op_a, 10, 1, 2);
        // Foreign operator wins parent.
        assert!(led.apply_reparent(10, 3).is_success());
        assert_eq!(led.undo_reparent(op_a), Err(UndoError::Stale));
        assert_eq!(led.parent_of(10), 3);
        assert_eq!(led.undo_len_for(op_a), 0);
    }

    #[test]
    fn facade_despawn_moves_to_trash_and_keeps_pending_despawns() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        // Canonical id (not in pending_spawns) → trash + pending_despawns for Save.
        assert_eq!(
            led.note_live_despawn(100),
            NoteLiveDespawn::Trashed {
                restore_parent: None
            }
        );
        assert!(!led.contains_entity(100));
        assert!(led.store().is_trashed(100));
        assert!(led.pending_despawns.contains(&100));
        assert!(led.store().pending_patches().is_empty());
        // Idempotent re-despawn keeps Save projection.
        assert_eq!(
            led.note_live_despawn(100),
            NoteLiveDespawn::Trashed {
                restore_parent: None
            }
        );
        assert!(led.pending_despawns.contains(&100));
        assert!(led.store().is_trashed(100));
        // Session spawn cancel recycles freelist instead of trash / pending_despawns.
        assert!(led.note_spawn_with_parent(200, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        led.note_pending_spawn(PendingSpawn {
            entry: SceneEntry {
                entity_id: 200,
                blake3: String::new(),
                x: 0.0,
                y: 0.0,
                z: 0.0,
                half_extent: 0.0,
                flags: 0,
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                parent_entity_id: 0,
            },
            spawn_ticket: "t".into(),
        });
        assert_eq!(led.note_live_despawn(200), NoteLiveDespawn::SessionRecycled);
        assert!(!led.pending_despawns.contains(&200));
        assert!(led.freelist.contains(&200));
        assert!(!led.store().contains(200));
        // Overlay session spawn cancel also recycles (no Save despawns).
        assert!(led.note_spawn_with_parent(201, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        led.note_overlay_spawn(201);
        assert!(led.is_overlay_entity(201));
        assert_eq!(led.note_live_despawn(201), NoteLiveDespawn::SessionRecycled);
        assert!(!led.is_overlay_entity(201));
        assert!(!led.pending_despawns.contains(&201));
        assert!(led.freelist.contains(&201));
    }

    #[test]
    fn facade_despawn_undo_restores_then_gc_is_noop() {
        let op_a = b"operator-a";
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        let NoteLiveDespawn::Trashed {
            restore_parent: prev,
        } = led.note_live_despawn(10)
        else {
            panic!("expected trash");
        };
        assert_eq!(prev, Some(1));
        led.note_despawn_undo(op_a, 10, prev.unwrap_or(0));
        assert_eq!(led.undo_len_for(op_a), 1);
        let restored = led.undo_reparent(op_a).expect("undo");
        assert!(restored.is_some());
        assert!(led.contains_entity(10));
        assert_eq!(led.parent_of(10), 1);
        assert!(!led.pending_despawns.contains(&10));
        // Re-trash, record undo, force GC → No-op.
        let NoteLiveDespawn::Trashed {
            restore_parent: prev2,
        } = led.note_live_despawn(10)
        else {
            panic!("expected re-trash");
        };
        led.note_despawn_undo(op_a, 10, prev2.unwrap_or(0));
        led.gc_trash_with_limits(0, 0);
        assert!(!led.store().contains(10));
        assert_eq!(led.undo_reparent(op_a), Ok(None));
        assert_eq!(led.undo_len_for(op_a), 0);
    }

    #[test]
    fn facade_reseed_after_trash_clears_pending_and_trash_index() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(matches!(
            led.note_live_despawn(10),
            NoteLiveDespawn::Trashed { .. }
        ));
        assert!(led.pending_despawns.contains(&10));
        assert!(led.store().is_trashed(10));
        // Re-seed must not leave a live node that GC / clear_save would delete.
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.contains_entity(10));
        assert!(!led.store().is_trashed(10));
        assert!(!led.pending_despawns.contains(&10));
        led.gc_trash_with_limits(0, 0);
        assert!(led.contains_entity(10), "GC must not remove revived id");
    }

    #[test]
    fn facade_reseed_after_gc_clears_stale_pending_despawns() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(matches!(
            led.note_live_despawn(10),
            NoteLiveDespawn::Trashed { .. }
        ));
        led.gc_trash_with_limits(0, 0);
        assert!(!led.store().contains(10));
        assert!(
            led.pending_despawns.contains(&10),
            "Save projection until clear"
        );
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.contains_entity(10));
        assert!(
            !led.pending_despawns.contains(&10),
            "re-seed must drop GC'd pending projection"
        );
    }

    #[test]
    fn note_reparent_undo_skips_trashed_child_after_despawn_race() {
        let op_a = b"operator-a";
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(10, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(matches!(
            led.note_live_despawn(10),
            NoteLiveDespawn::Trashed { .. }
        ));
        // Barrier Ok after trash must not re-seed the stack.
        led.note_reparent_undo(op_a, 10, 1, 0);
        assert_eq!(led.undo_len_for(op_a), 0);
        assert!(led.undo_stacks.is_empty());
    }

    #[test]
    fn facade_cycle_reject_leaves_parent_unchanged() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 1, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(3, 2, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        // 1 → 2 → 3; moving 1 under 3 would cycle.
        let outcome = led.apply_reparent(1, 3);
        assert_eq!(outcome, ApplyOutcome::RejectedCycle);
        assert_eq!(
            edit_reject_for_apply(outcome),
            alchemy_protocol::edit_reject::CYCLE
        );
        assert_eq!(led.parent_of(1), 0);
        assert_eq!(led.parent_of(2), 1);
        assert_eq!(led.parent_of(3), 2);
    }

    #[test]
    fn soft_lease_blocks_other_actor_until_expiry() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.try_acquire_soft_lease(10, 1).is_ok());
        assert!(
            led.try_acquire_soft_lease(10, 1).is_ok(),
            "same actor refresh"
        );
        assert_eq!(
            led.try_acquire_soft_lease(10, 2),
            Err(SoftLeaseConflict),
            "other actor blocked while lease active"
        );
        for _ in 0..=SOFT_LEASE_TTL_TICKS {
            led.advance_lease_tick();
        }
        assert!(
            led.try_acquire_soft_lease(10, 2).is_ok(),
            "other actor may acquire after expiry"
        );
    }

    #[test]
    fn soft_lease_cleared_on_despawn() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.try_acquire_soft_lease(10, 1).is_ok());
        assert!(matches!(
            led.note_live_despawn(10),
            NoteLiveDespawn::Trashed { .. }
        ));
        // Entity trashed; lease row cleared — re-seed clears trash/pending first.
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(!led.pending_despawns.contains(&10));
        assert!(led.try_acquire_soft_lease(10, 2).is_ok());
    }

    #[test]
    fn soft_lease_allows_does_not_refresh_ttl() {
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(10, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.try_acquire_soft_lease(10, 1).is_ok());
        let expires = led.soft_lease_of(10).unwrap().lease_expires_tick;
        led.advance_lease_tick();
        assert!(led.soft_lease_allows(10, 1).is_ok());
        assert_eq!(
            led.soft_lease_of(10).unwrap().lease_expires_tick,
            expires,
            "allows must not extend TTL"
        );
    }

    #[test]
    fn fold_confirmed_op_after_bump_updates_chain_tip() {
        let mut led = LiveEditLedger::default();
        assert_eq!(led.op_chain_hash, [0u8; 32]);
        let tip = led.bump_tip();
        assert_eq!(tip, 1);
        let op = CrdtOp::SpawnNode {
            ts: OpTimestamp {
                lamport: 1,
                actor_id: HOST_ACTOR_ID,
            },
            node: 10,
            parent: None,
        };
        let seq1 = led.fold_confirmed_op(42, op.clone());
        assert_ne!(seq1.op_chain_hash, [0u8; 32]);
        assert_eq!(led.op_chain_hash, seq1.op_chain_hash);
        assert_eq!(seq1.host_epoch, 42);
        assert_eq!(seq1.room_seq, 1);
        assert_eq!(seq1.op, op);

        let tip2 = led.bump_tip();
        assert_eq!(tip2, 2);
        let op2 = CrdtOp::MoveNode {
            ts: OpTimestamp {
                lamport: 2,
                actor_id: HOST_ACTOR_ID,
            },
            node: 10,
            new_parent: Some(1),
        };
        let seq2 = led.fold_confirmed_op(42, op2.clone());
        assert_ne!(seq2.op_chain_hash, seq1.op_chain_hash);
        assert_eq!(seq2.room_seq, 2);
        assert_eq!(seq2.op, op2);
        assert_eq!(led.op_chain_hash, seq2.op_chain_hash);

        // Same inputs → same fold (deterministic).
        let mut led2 = LiveEditLedger::default();
        let _ = led2.bump_tip();
        assert_eq!(
            led2.fold_confirmed_op(42, op).op_chain_hash,
            seq1.op_chain_hash
        );
    }

    #[test]
    fn preflight_live_despawn_agrees_with_note_outcomes() {
        let mut led = LiveEditLedger::default();
        assert!(
            !led.preflight_live_despawn(999),
            "absent id must not pass preflight"
        );
        assert_eq!(led.note_live_despawn(999), NoteLiveDespawn::Failed);
        assert!(!led.contains_entity(999));
        assert!(!led.pending_despawns.contains(&999));

        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.preflight_live_despawn(100));
        assert!(matches!(
            led.note_live_despawn(100),
            NoteLiveDespawn::Trashed { .. }
        ));
        // Idempotent trash still preflights.
        assert!(led.preflight_live_despawn(100));

        assert!(led.note_spawn_with_parent(201, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        led.note_overlay_spawn(201);
        assert!(led.preflight_live_despawn(201));
        assert_eq!(led.note_live_despawn(201), NoteLiveDespawn::SessionRecycled);
    }

    #[test]
    fn forget_world_absent_entity_never_projects_save_despawn() {
        // overlay path
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
        led.note_overlay_spawn(100);
        led.forget_world_absent_entity(100);
        assert!(!led.contains_entity(100));
        assert!(!led.is_overlay_entity(100));
        assert!(!led.pending_despawns.contains(&100));

        // overlay mark already lost (Save / compensate raced): still hard-removed
        assert!(led.note_spawn_with_parent(101, 0, 0, [1.0; 4], String::new()));
        led.forget_world_absent_entity(101);
        assert!(!led.contains_entity(101));
        assert!(!led.pending_despawns.contains(&101));

        // unknown id is a no-op
        led.forget_world_absent_entity(999);
        assert!(!led.pending_despawns.contains(&999));
    }

    #[test]
    fn reassert_overlay_only_after_resync_forgot_it() {
        let mut led = LiveEditLedger::default();
        // Old holder's row, then new holder's CAS (world reused the id), then the old
        // holder's resync forgets, then the new holder's physics apply re-asserts.
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
        led.note_overlay_spawn(100);
        led.note_overlay_spawn(100); // new holder's CAS
        led.forget_world_absent_entity(100);
        assert!(!led.is_overlay_entity(100));
        assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
        led.reassert_overlay_if_forgotten(100);
        assert!(led.is_overlay_entity(100));

        // Never forgotten → no-op.
        led.reassert_overlay_if_forgotten(777);
        assert!(!led.is_overlay_entity(777));
    }

    #[test]
    fn reassert_does_not_revive_marks_cleared_by_save_or_other_paths() {
        // Save clears the mark after a forget: no revival.
        let mut led = LiveEditLedger::default();
        led.note_overlay_spawn(100);
        led.forget_world_absent_entity(100);
        led.clear_save_pending();
        led.reassert_overlay_if_forgotten(100);
        assert!(!led.is_overlay_entity(100));

        // A stale forget older than the next CAS is superseded by it.
        led.note_overlay_spawn(101);
        led.forget_world_absent_entity(101);
        led.note_overlay_spawn(101); // later CAS (new holder), no forget since
        led.clear_overlay_entity(101); // compensate DELETE legitimately dropped it
        led.reassert_overlay_if_forgotten(101);
        assert!(!led.is_overlay_entity(101));

        // Normal despawn also drops stale memory.
        led.note_overlay_spawn(102);
        led.forget_world_absent_entity(102);
        assert!(led.note_spawn_with_parent(102, 0, 0, [1.0; 4], String::new()));
        led.note_overlay_spawn(102);
        let _ = led.note_live_despawn(102);
        led.reassert_overlay_if_forgotten(102);
        assert!(!led.is_overlay_entity(102));
    }
    #[test]
    fn note_live_despawn_failed_leaves_store_existence_unchanged() {
        // Completion (x0110): Failed 後の SceneStore 存在集合は変わらない
        // （canonical sparse-first では XPBD 未着手 → EpochSheet も一致）。
        let mut led = LiveEditLedger::default();
        assert!(led.note_spawn_with_parent(1, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        assert!(led.note_spawn_with_parent(2, 0, 0, [1.0, 1.0, 1.0, 1.0], String::new()));
        let before: HashSet<u32> = led
            .entity_ids()
            .iter()
            .copied()
            .filter(|&id| led.contains_entity(id))
            .collect();
        assert_eq!(led.note_live_despawn(999), NoteLiveDespawn::Failed);
        let after: HashSet<u32> = led
            .entity_ids()
            .iter()
            .copied()
            .filter(|&id| led.contains_entity(id))
            .collect();
        assert_eq!(before, after);
        assert!(!LiveEditLedger::despawn_failed_needs_physics_restore(
            false,
            led.contains_entity(999)
        ));
        assert!(LiveEditLedger::despawn_failed_needs_physics_restore(
            true,
            led.contains_entity(1)
        ));
        assert!(!LiveEditLedger::despawn_failed_needs_physics_restore(
            true, false
        ));
    }

    #[test]
    fn save_reload_component_records_roundtrip() {
        let mut host = LiveEditLedger::default();
        assert!(host.note_spawn_with_parent(42, 0, 0, [1.0; 4], String::new()));
        assert!(host
            .apply_attach_component(42, 7001, alchemy_shared_sim::ComponentKind::Light)
            .is_success());
        assert!(host
            .apply_set_component_field(
                7001,
                alchemy_protocol::edit_field_id::LIGHT_RANGE,
                alchemy_shared_sim::PropValue::F32(19.5),
            )
            .is_success());
        assert!(host.apply_set_component_enabled(7001, false).is_success());

        let exported = host.export_component_records();
        assert_eq!(exported.len(), 1);
        let json = serde_json::to_string(&exported).expect("serialize");
        let parsed: Vec<crate::room_token::SceneComponentRecord> =
            serde_json::from_str(&json).expect("deserialize");

        let mut reloaded = LiveEditLedger::default();
        assert!(reloaded.note_spawn_with_parent(42, 0, 0, [1.0; 4], String::new()));
        reloaded.seed_components(&parsed);
        assert_eq!(reloaded.export_component_records(), exported);
    }

    #[test]
    fn despawn_pending_spawn_source_transfers_ticket_to_live_duplicate() {
        let mut led = LiveEditLedger::default();
        let entry = SceneEntry {
            entity_id: 20,
            blake3: "aa".repeat(32),
            x: 1.0,
            y: 2.0,
            z: 3.0,
            a: 1.0,
            ..Default::default()
        };
        assert!(led.note_spawn_entry(&entry));
        led.pending_spawns.insert(
            20,
            PendingSpawn {
                entry,
                spawn_ticket: "ticket-xyz".into(),
            },
        );
        let plan1 = led.prepare_duplicate_subtree(20, 20).expect("dup 1");
        let dup1 = plan1.remap.entity_map[0].1;
        led.confirm_duplicate_barrier(&plan1.remap.entity_map, Vec::new());
        let plan2 = led.prepare_duplicate_subtree(20, dup1).expect("dup 2");
        let dup2 = plan2.remap.entity_map[0].1;
        led.confirm_duplicate_barrier(&plan2.remap.entity_map, Vec::new());

        assert_eq!(led.note_live_despawn(20), NoteLiveDespawn::SessionRecycled);
        assert!(!led.pending_spawns.contains_key(&20));
        // Lowest live duplicate inherits the SpawnTicket; sibling repoints to it.
        assert_eq!(
            led.pending_spawns
                .get(&dup1)
                .map(|p| p.spawn_ticket.as_str()),
            Some("ticket-xyz")
        );
        assert!(!led.is_session_duplicate(dup1));
        assert_eq!(led.duplicate_source_of(dup2), Some(dup1));
    }

    #[test]
    fn despawn_pending_spawn_source_skips_in_flight_duplicate_and_overlay_deleted_never_pollutes_pending_despawns(
    ) {
        // 1) In-flight duplicate (barrier not yet confirmed) must NOT inherit pending_spawns.
        let mut led = LiveEditLedger::default();
        let entry = SceneEntry {
            entity_id: 25,
            blake3: "cc".repeat(32),
            a: 1.0,
            ..Default::default()
        };
        assert!(led.note_spawn_entry(&entry));
        led.pending_spawns.insert(
            25,
            PendingSpawn {
                entry,
                spawn_ticket: "ticket-inflight".into(),
            },
        );
        let plan = led
            .prepare_duplicate_subtree(25, 25)
            .expect("in-flight dup");
        let dup_id = plan.remap.entity_map[0].1;
        assert_eq!(led.note_live_despawn(25), NoteLiveDespawn::SessionRecycled);
        assert!(!led.pending_spawns.contains_key(&dup_id));

        // 2) Already-deleted overlay row must NEVER land in `pending_despawns` even if a
        // duplicate raced into `session_duplicates` before HostLoop finished apply.
        let mut led2 = LiveEditLedger::default();
        let ov_entry = SceneEntry {
            entity_id: 35,
            blake3: "dd".repeat(32),
            a: 1.0,
            ..Default::default()
        };
        assert!(led2.note_spawn_entry(&ov_entry));
        led2.note_overlay_spawn(35);
        let _ = led2.prepare_duplicate_subtree(35, 35).expect("raced dup");
        assert_eq!(
            led2.note_live_despawn_overlay_deleted(35),
            NoteLiveDespawn::SessionRecycled
        );
        assert!(!led2.pending_despawns.contains(&35));
    }

    #[test]
    fn despawn_overlay_source_with_live_duplicate_defers_to_pending_despawns() {
        let mut led = LiveEditLedger::default();
        let entry = SceneEntry {
            entity_id: 30,
            blake3: "bb".repeat(32),
            a: 1.0,
            ..Default::default()
        };
        assert!(led.note_spawn_entry(&entry));
        led.note_overlay_spawn(30);
        let plan = led.prepare_duplicate_subtree(30, 30).expect("dup");
        let dup = plan.remap.entity_map[0].1;
        assert!(led.has_live_duplicate_from_source(30));

        assert!(matches!(
            led.note_live_despawn(30),
            NoteLiveDespawn::Trashed { .. }
        ));
        assert!(led.pending_despawns.contains(&30));
        assert!(!led.is_overlay_entity(30));
        assert_eq!(led.duplicate_source_of(dup), Some(30));
    }

    #[test]
    fn clear_save_pending_matching_preserves_concurrent_entries() {
        let mut led = LiveEditLedger::default();
        let e1 = SceneEntry {
            entity_id: 40,
            half_extent: 0.25,
            a: 1.0,
            ..Default::default()
        };
        assert!(led.note_spawn_entry(&e1));
        let p1 = led.prepare_duplicate_subtree(40, 40).expect("dup 1");
        let dup1 = p1.remap.entity_map[0].1;
        let p2 = led.prepare_duplicate_subtree(40, dup1).expect("dup 2");
        let dup2 = p2.remap.entity_map[0].1;
        led.note_overlay_spawn(50);
        led.note_overlay_spawn(51);

        let patches = crate::room_token::SceneSavePatches {
            duplicates: vec![crate::room_token::SceneDuplicatePatch {
                entry: SceneEntry {
                    entity_id: dup1,
                    ..Default::default()
                },
                source_entity_id: 40,
            }],
            ..Default::default()
        };
        led.clear_save_pending_matching(&patches, &[50]);
        assert!(!led.is_session_duplicate(dup1));
        assert!(led.is_session_duplicate(dup2));
        assert!(!led.is_overlay_entity(50));
        assert!(led.is_overlay_entity(51));
    }

    #[test]
    fn s16_commit_log_incremental_catchup_and_ring_buffer_eviction() {
        let host_key = generate_signing_key();
        let mut led = LiveEditLedger {
            host_epoch: 7,
            ..Default::default()
        };

        let mut expected_hash = [0u8; 32];
        for seq in 1..=5u64 {
            let op = alchemy_protocol::EditOp {
                op: Some(alchemy_protocol::edit_op::Op::SetField(EditSetField {
                    entity_id: 10,
                    field_id: edit_field_id::NODE_NAME,
                    value: format!("name-{seq}").into_bytes(),
                    expected_value_hash: vec![],
                    component_id: 0,
                })),
            };
            let (tip, epoch, hash) = led.bump_tip_and_fold_ops(std::slice::from_ref(&op));
            assert_eq!(tip, seq);
            assert_eq!(epoch, 7);
            expected_hash = fold_edit_ops_chain(&expected_hash, 7, seq, std::slice::from_ref(&op));
            assert_eq!(hash, expected_hash);

            let mut commit = EditCommit {
                scene_rev: tip,
                op_id: seq,
                author_session_pub: public_key_bytes(&host_key).to_vec(),
                accepted: true,
                reject_reason: 0,
                ops: vec![op],
                host_sig: vec![],
                lease_holder_actor_id: 0,
                op_chain_hash: hash.to_vec(),
                host_epoch: epoch,
            };
            sign_edit_commit(&host_key, &mut commit);
            led.push_signed_commit(commit);
        }

        // Client at rev 2 receives incremental commits 3, 4, 5 without snapshot.
        let resp = led.query_commits_since(2);
        assert!(!resp.snapshot_required);
        assert_eq!(resp.latest_scene_rev, 5);
        assert_eq!(resp.latest_op_chain_hash, expected_hash.to_vec());
        let revs: Vec<u64> = resp.commits.iter().map(|c| c.scene_rev).collect();
        assert_eq!(revs, vec![3, 4, 5]);

        // Cold client (from_scene_rev == 0) must fall back to full snapshot.
        assert!(led.query_commits_since(0).snapshot_required);

        // Push beyond MAX_COMMIT_LOG_LEN -> rev 1 evicted -> fail-closed snapshot_required.
        for seq in 6..=(MAX_COMMIT_LOG_LEN as u64 + 10) {
            let (tip, epoch, hash) = led.bump_tip_and_fold_ops(&[]);
            let mut commit = EditCommit {
                scene_rev: tip,
                op_id: seq,
                author_session_pub: public_key_bytes(&host_key).to_vec(),
                accepted: true,
                reject_reason: 0,
                ops: vec![],
                host_sig: vec![],
                lease_holder_actor_id: 0,
                op_chain_hash: hash.to_vec(),
                host_epoch: epoch,
            };
            sign_edit_commit(&host_key, &mut commit);
            led.push_signed_commit(commit);
        }
        assert!(led.query_commits_since(1).snapshot_required);
        let recent = led.query_commits_since(led.tip - 3);
        assert!(!recent.snapshot_required);
        assert_eq!(recent.commits.len(), 3);
    }
}
