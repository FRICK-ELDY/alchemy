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
//! summary bits and `SetProceduralBounds` enqueue. [`Self::drain_sim_patches`] is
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

//! ## Submodules
//!
//! - `commit_log`: host-signed `EditCommit` ring buffer and `op_chain_hash` catchup
//! - `leases`: SoftLease, Grab lease sync, and Trash GC clock
//! - `snapshot`: read-only queries, component persistence, Logic Ring 1, and SimState restore
//! - `ops`: optimistic CRDT mutations, node/prefab/duplicate prep, and batch rollback snapshots
//! - `mirrors`: spawn/despawn mirrors, Undo/Redo stacks, overlay/save tracking, and rollback
//! - `transport`: `LiveEditInbox` and Zenoh `LiveCommitPublisher`

mod commit_log;
mod leases;
mod mirrors;
mod ops;
mod snapshot;
mod transport;

#[cfg(test)]
mod tests;

pub use transport::{LiveCommitPublisher, LiveEditInbox};

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{EditCommit, EditProposal, EditReparent, EditSetField, SceneEntry};
use alchemy_shared_sim::{
    lookup_field_spec, ApplyOutcome, DuplicatePlan, OpTimestamp, PrefabNodeTrs, PropValue,
    SceneStore, SlotUndoStack, SoftLeaseTable, TrashStore,
};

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

/// Authoritative last-writer identity for a `FormulaRoot` / `Logic` owner entity (s-940).
///
/// Used by [`LiveEditLedger::apply_logic_ring1_effect`] to evaluate Dual-AST
/// Ring 1 writes against the same ACLs as human `EditProposal`s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogicAuthor {
    pub editor_sub: String,
    pub is_privileged: bool,
}

/// Per-op LIFO undo log for optimistic `logic_authors` updates carried by [`ReadyLiveEdit`] (s-940).
pub type LogicAuthorUndo = Vec<(u32, Option<LogicAuthor>)>;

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
    /// Unsaved standalone asset SpawnTickets (`lowercase 64-hex blake3 -> spawn_ticket JWT`)
    /// collected from verified `EditSpawnPrefab` independent `Texture2D` blobs (s-1102).
    /// Forwarded in Room Save `asset_tickets` and cleared once Save succeeds.
    pub pending_asset_tickets: HashMap<String, String>,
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
    /// Last-writer actor identity per `FormulaRoot` / `Logic` owner entity for Ring 1 ACL (s-940).
    logic_authors: HashMap<u32, LogicAuthor>,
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

    /// Record or overwrite the last-writer actor identity for a `FormulaRoot` / `Logic` owner entity (s-940).
    pub fn set_logic_author(&mut self, entity_id: u32, editor_sub: String, is_privileged: bool) {
        if entity_id != 0 {
            self.logic_authors.insert(
                entity_id,
                LogicAuthor {
                    editor_sub,
                    is_privileged,
                },
            );
        }
    }

    /// Look up the recorded last-writer actor identity for a `FormulaRoot` / `Logic` owner entity (s-940).
    #[inline]
    pub fn logic_author(&self, entity_id: u32) -> Option<&LogicAuthor> {
        self.logic_authors.get(&entity_id)
    }

    #[inline]
    pub(self) fn next_ts(&self) -> OpTimestamp {
        OpTimestamp::new(self.store.max_lamport().saturating_add(1), HOST_ACTOR_ID)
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
    pub logic_authors: HashMap<u32, LogicAuthor>,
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
        logic_author_undo: LogicAuthorUndo,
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
        logic_author_undo: LogicAuthorUndo,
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
        logic_author_undo: LogicAuthorUndo,
    },
    /// Despawn Undo (Trash restore) awaiting physics restore + barrier (S13).
    RestoreFromTrash {
        proposal: EditProposal,
        entity_id: u32,
        restore_parent: u32,
        was_canonical: bool,
        lease_holder_actor_id: u64,
        logic_author_undo: LogicAuthorUndo,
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
        /// Per-op undo log for `pending_asset_tickets` inserted by standalone `Texture2D` prefabs (s-1102).
        asset_ticket_undo: Vec<(String, Option<String>)>,
        lease_holder_actor_id: u64,
        logic_author_undo: LogicAuthorUndo,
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

    /// Per-op `logic_authors` undo entries isolated to this staged op (s-940).
    #[inline]
    pub fn logic_author_undo(&self) -> &[(u32, Option<LogicAuthor>)] {
        match self {
            Self::Reparent {
                logic_author_undo, ..
            }
            | Self::Duplicate {
                logic_author_undo, ..
            }
            | Self::CreateNode {
                logic_author_undo, ..
            }
            | Self::RestoreFromTrash {
                logic_author_undo, ..
            }
            | Self::SpawnPrefab {
                logic_author_undo, ..
            } => logic_author_undo.as_slice(),
            Self::SetField { .. } | Self::Batch { .. } => &[],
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
