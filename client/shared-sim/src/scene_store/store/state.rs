//! State types, invariants, and internal index / validation helpers for [`SceneStore`].

use std::collections::HashMap;
use std::sync::Arc;

use super::super::cow_tables::{CowChildrenIndex, CowComponentTable, CowNodeTable};
use super::super::registry::ComponentKind;
use super::super::trash::is_trash_entity_id;
use super::super::{ComponentId, EntityId, OpTimestamp, PropValue, SimPatch};
use crate::ids::LocalSlotId;

/// Bound ancestor walks so a corrupt / ultra-deep parent chain cannot loop forever.
///
/// A **legitimate** tree deeper than this also yields
/// [`ApplyOutcome::RejectedDepthExceeded`] on Move/re-Spawn under that leaf
/// (defense-in-depth; Phase 1b rooms are expected well below this). Fixed by tests.
pub const MAX_PARENT_HOPS: usize = 256;

/// Outcome of [`SceneStore::apply`] (Reject = No-op on the store).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// Fresh insert ([`super::super::CrdtOp::SpawnNode`] on absent id) or successful
    /// [`super::super::CrdtOp::MoveNode`] / [`super::super::CrdtOp::SetProperty`].
    Applied,
    /// Live [`super::super::CrdtOp::SpawnNode`] with newer parent ts: parent LWW only
    /// (props kept; **not** a node regenerate). Same parent write as Move.
    AppliedAsReparent,
    /// Kleppmann-style: `new_parent` is `node` or a descendant of `node`.
    RejectedCycle,
    /// Incoming [`OpTimestamp`] lost Property-level / parent LWW (`<=` stored).
    RejectedStale,
    /// `lamport > max_lamport + MAX_LAMPORT_DRIFT` (future-clock LWW takeover).
    RejectedClockDrift,
    /// Target / parent entity is not live in the store.
    RejectedMissing,
    /// `entity_id == u32::MAX` (sparse ABSENT) or other id contract breach.
    RejectedInvalidId,
    /// Parent chain longer than [`MAX_PARENT_HOPS`] while checking cycles.
    RejectedDepthExceeded,
}

impl ApplyOutcome {
    /// `true` for store-mutating successes ([`Self::Applied`] **or**
    /// [`Self::AppliedAsReparent`]). Prefer this over `== Applied` so live
    /// re-Spawn is not treated as failure (facade / x00e0 callers).
    #[inline]
    pub const fn is_success(self) -> bool {
        matches!(self, Self::Applied | Self::AppliedAsReparent)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LwwValue {
    pub(super) ts: OpTimestamp,
    pub(super) value: PropValue,
}

/// First-class component instance stored in [`SceneStore`] (S1).
#[derive(Clone, Debug)]
pub struct ComponentRecord {
    pub id: ComponentId,
    pub owner: EntityId,
    pub kind: ComponentKind,
    /// Attach / Detach LWW state (`false` = logical tombstone).
    pub attached: bool,
    pub attach_ts: OpTimestamp,
    /// Component-level enabled toggle (Resonite-style).
    pub enabled: bool,
    pub enabled_ts: OpTimestamp,
    pub(super) props: HashMap<u32, LwwValue>,
}

impl ComponentRecord {
    /// Current LWW value for `prop_key`, if any.
    #[inline]
    pub fn property(&self, prop_key: u32) -> Option<&PropValue> {
        self.props.get(&prop_key).map(|p| &p.value)
    }

    /// All LWW props for this component, sorted by `prop_key` (deterministic export).
    pub fn properties(&self) -> Vec<(u32, PropValue)> {
        let mut out: Vec<(u32, PropValue)> = self
            .props
            .iter()
            .map(|(k, v)| (*k, v.value.clone()))
            .collect();
        out.sort_by_key(|(k, _)| *k);
        out
    }
}

#[derive(Clone, Debug)]
pub(super) struct NodeRecord {
    /// Parent link LWW clock (also set on Spawn).
    pub(super) parent_ts: OpTimestamp,
    pub(super) parent: Option<EntityId>,
    pub(super) props: HashMap<u32, LwwValue>,
    /// Deterministic attach-order list of component IDs owned by this node.
    pub(super) component_ids: Vec<ComponentId>,
}

/// Sparse Scene Store with Host-Sequenced CRDT apply + SimPatch queue.
///
/// Guarantees: Property-level LWW on [`super::super::CrdtOp::SetProperty`]; parent LWW on
/// Spawn/Move; cyclic [`super::super::CrdtOp::MoveNode`] → [`ApplyOutcome::RejectedCycle`]
/// (No-op); lamport beyond [`super::super::MAX_LAMPORT_DRIFT`] of [`Self::max_lamport`]
/// → [`ApplyOutcome::RejectedClockDrift`] (**reject**, not clamp — no drift
/// ladder). Live re-[`super::super::CrdtOp::SpawnNode`] is parent LWW only
/// ([`ApplyOutcome::AppliedAsReparent`]; props kept — **not** regenerate).
/// Successful Spawn / Move / reparent enqueue [`SimPatch`] for Arena Step 0
/// Drain; dense transform / bits / box go via [`Self::enqueue_patch`] (not CRDT).
/// Keys = [`EntityId`].
/// Non-guarantees: edit wire / Zenoh / Save I/O (host facade); wire carriage of
/// `op_chain_hash` (fold/types in [`super::super::op_chain`]; host tip-path fold is
/// facade); SoftLease acquisition (host gate; type in soft_lease); Dual-auth
/// JWT path; SlotUndo Intent wire (see [`crate::slot_undo`] + host facade).
#[derive(Clone, Debug)]
pub struct SceneStore {
    pub(super) nodes: CowNodeTable<NodeRecord>,
    /// First-class components keyed by globally unique [`ComponentId`].
    pub(super) components: CowComponentTable<ComponentRecord>,
    /// Incrementally maintained `parent -> sorted direct children` index (S16).
    /// `None` holds world-rooted entities; `Some(pid)` holds direct children of `pid`.
    pub(super) children_by_parent: CowChildrenIndex,
    /// Incrementally maintained `ComponentKind -> attached ComponentId` index (S17).
    pub(super) components_by_kind: [Arc<Vec<ComponentId>>; ComponentKind::COUNT],
    /// Highest lamport that successfully applied (drift gate base).
    /// Raised only on `Applied` / `AppliedAsReparent` — never on reject, never
    /// by clamping a far-future clock into the store.
    pub(super) max_lamport: u64,
    /// Monotonic local mutation counter incremented on every accepted state change (S15).
    /// Detects changes even when a valid LWW op carries `ts.lamport <= max_lamport`.
    pub(super) mutation_rev: u64,
    /// Monotonic counter bumped only on changes that can alter the Dual-AST Logic graph
    /// (Logic component CRUD/props/enabled or entity live/trash topology changes · S15).
    pub(super) logic_mutation_rev: u64,
    /// Monotonic counter bumped on any change that can alter spatial component projection
    /// (`is_spatial_authoring()` component Attach/Detach/Enabled, Mesh/Collider property
    /// updates, or live/trash parent topology changes · s-773).
    pub(super) component_projection_rev: u64,
    /// Monotonic counter bumped only on changes that can alter `ShaderRoot` / `ShaderNode`
    /// graphs (Shader component CRUD/props/enabled, `NODE_NAME` on Shader Slots, or
    /// `ShaderRoot` child Slot topology changes · s-1047).
    pub(super) shader_mutation_rev: u64,
    /// Dense diffs for Sim Arena Step 0 Drain (tick-boundary Lost Update barrier).
    pub(super) patches: Vec<SimPatch>,
}

impl Default for SceneStore {
    fn default() -> Self {
        Self {
            nodes: CowNodeTable::default(),
            components: CowComponentTable::default(),
            children_by_parent: CowChildrenIndex::default(),
            components_by_kind: std::array::from_fn(|_| Arc::new(Vec::new())),
            max_lamport: 0,
            mutation_rev: 0,
            logic_mutation_rev: 0,
            component_projection_rev: 0,
            shader_mutation_rev: 0,
            patches: Vec::new(),
        }
    }
}

impl SceneStore {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(super) fn index_insert_child(&mut self, parent: Option<EntityId>, child: EntityId) {
        self.children_by_parent.insert_child(parent, child);
    }

    #[inline]
    pub(super) fn index_remove_child(&mut self, parent: Option<EntityId>, child: EntityId) {
        self.children_by_parent.remove_child(parent, child);
    }

    #[inline]
    pub(super) fn kind_index_insert(&mut self, kind: ComponentKind, cid: ComponentId) {
        let slot = &mut self.components_by_kind[kind.index()];
        if let Err(pos) = slot.binary_search(&cid) {
            Arc::make_mut(slot).insert(pos, cid);
        }
    }

    #[inline]
    pub(super) fn kind_index_remove(&mut self, kind: ComponentKind, cid: ComponentId) {
        let slot = &mut self.components_by_kind[kind.index()];
        if let Ok(pos) = slot.binary_search(&cid) {
            Arc::make_mut(slot).remove(pos);
        }
    }

    #[inline]
    pub(super) fn index_move_child(
        &mut self,
        old_parent: Option<EntityId>,
        new_parent: Option<EntityId>,
        child: EntityId,
    ) {
        if old_parent == new_parent {
            return;
        }
        self.index_remove_child(old_parent, child);
        self.index_insert_child(new_parent, child);
    }

    pub(super) fn enqueue_summary_bit_diff(
        &mut self,
        owner: EntityId,
        before_attached: u64,
        before_enabled: u64,
    ) {
        let after_attached = self.summary_attached_bits(owner);
        let add_att = after_attached & !before_attached;
        let rem_att = before_attached & !after_attached;
        if add_att != 0 || rem_att != 0 {
            self.patches.push(SimPatch::SetAttachedBits {
                slot: owner,
                add: add_att,
                remove: rem_att,
            });
        }
        let after_enabled = self.summary_enabled_bits(owner);
        let add_en = after_enabled & !before_enabled;
        let rem_en = before_enabled & !after_enabled;
        if add_en != 0 || rem_en != 0 {
            self.patches.push(SimPatch::SetEnabledBits {
                slot: owner,
                add: add_en,
                remove: rem_en,
            });
        }
    }

    /// Enqueue [`SimPatch::SetProceduralBounds`] from enabled `Collider` / `Mesh` roles (s-715 / s-770 / s-883).
    ///
    /// When no enabled `Collider` or `Mesh` role provides bounds, clears Arena bounds columns to zero.
    pub(super) fn enqueue_procedural_bounds_projection(&mut self, owner: EntityId) {
        let (half_extents, offset, corner_radius) =
            super::super::projection::entity_procedural_bounds_with_offset_projection(self, owner)
                .unwrap_or(([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], 0.0));
        self.patches.push(SimPatch::SetProceduralBounds {
            slot: owner,
            half_extents,
            offset,
            corner_radius,
        });
    }

    /// Cycle iff `new_parent == node` or `node` is an ancestor of `new_parent`.
    pub(super) fn cycle_check(
        &self,
        node: EntityId,
        new_parent: EntityId,
    ) -> Result<(), ApplyOutcome> {
        if new_parent == node {
            return Err(ApplyOutcome::RejectedCycle);
        }
        let mut cur = new_parent;
        for _ in 0..MAX_PARENT_HOPS {
            let Some(next) = self.parent(cur) else {
                return Ok(());
            };
            if next == node {
                return Err(ApplyOutcome::RejectedCycle);
            }
            cur = next;
        }
        Err(ApplyOutcome::RejectedDepthExceeded)
    }

    #[inline]
    pub(super) fn note_lamport(&mut self, ts: OpTimestamp) {
        if ts.lamport > self.max_lamport {
            self.max_lamport = ts.lamport;
        }
        self.mutation_rev = self.mutation_rev.wrapping_add(1);
    }
}

/// Spawnable / movable node id (not ABSENT, not virtual trash).
#[inline]
pub(super) fn valid_spawn_id(id: EntityId) -> bool {
    id != u32::MAX && !is_trash_entity_id(id)
}

/// Split-borrow helper: `true` when `entity_id` is present and not under virtual trash.
#[inline]
pub(super) fn node_is_live(nodes: &CowNodeTable<NodeRecord>, entity_id: EntityId) -> bool {
    nodes
        .get(entity_id)
        .is_some_and(|n| !matches!(n.parent, Some(p) if is_trash_entity_id(p)))
}

/// Normal parent id (world root is `None`; trash is handled separately in Move).
#[inline]
pub(super) fn valid_parent_id(id: EntityId) -> bool {
    id != u32::MAX && !is_trash_entity_id(id)
}

/// Phase 1b / x00e4 coexistence: Arena slot == entity id (identity map).
#[inline]
pub(super) const fn entity_as_slot(id: EntityId) -> LocalSlotId {
    crate::ids::local_from_entity_id(id)
}
