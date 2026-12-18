//! Host-Sequenced apply engine: Property-level LWW + cycle MoveNode Reject (x00de)
//! + SimPatch queue generation (x00df) + FreeSlot on remove (x00e1)
//! + TRASH MoveNode logical delete (x00e3).

use std::collections::HashMap;
use std::sync::Arc;

use super::cow_tables::{CowChildrenIndex, CowComponentTable, CowNodeTable};
use super::registry::{ComponentKind, ComponentRole};
use super::trash::{is_trash_entity_id, TRASH_ENTITY_ID};
use super::{ComponentId, CrdtOp, EntityId, OpTimestamp, PropValue, SimPatch};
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
    /// Fresh insert ([`CrdtOp::SpawnNode`] on absent id) or successful
    /// [`CrdtOp::MoveNode`] / [`CrdtOp::SetProperty`].
    Applied,
    /// Live [`CrdtOp::SpawnNode`] with newer parent ts: parent LWW only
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
struct LwwValue {
    ts: OpTimestamp,
    value: PropValue,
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
    props: HashMap<u32, LwwValue>,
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
struct NodeRecord {
    /// Parent link LWW clock (also set on Spawn).
    parent_ts: OpTimestamp,
    parent: Option<EntityId>,
    props: HashMap<u32, LwwValue>,
    /// Deterministic attach-order list of component IDs owned by this node.
    component_ids: Vec<ComponentId>,
}

/// Sparse Scene Store with Host-Sequenced CRDT apply + SimPatch queue.
///
/// Guarantees: Property-level LWW on [`CrdtOp::SetProperty`]; parent LWW on
/// Spawn/Move; cyclic [`CrdtOp::MoveNode`] → [`ApplyOutcome::RejectedCycle`]
/// (No-op); lamport beyond [`super::MAX_LAMPORT_DRIFT`] of [`Self::max_lamport`]
/// → [`ApplyOutcome::RejectedClockDrift`] (**reject**, not clamp — no drift
/// ladder). Live re-[`CrdtOp::SpawnNode`] is parent LWW only
/// ([`ApplyOutcome::AppliedAsReparent`]; props kept — **not** regenerate).
/// Successful Spawn / Move / reparent enqueue [`SimPatch`] for Arena Step 0
/// Drain; dense transform / bits / box go via [`Self::enqueue_patch`] (not CRDT).
/// Keys = [`EntityId`].
/// Non-guarantees: edit wire / Zenoh / Save I/O (host facade); wire carriage of
/// `op_chain_hash` (fold/types in [`super::op_chain`]; host tip-path fold is
/// facade); SoftLease acquisition (host gate; type in soft_lease); Dual-auth
/// JWT path; SlotUndo Intent wire (see [`crate::slot_undo`] + host facade).
#[derive(Clone, Debug)]
pub struct SceneStore {
    nodes: CowNodeTable<NodeRecord>,
    /// First-class components keyed by globally unique [`ComponentId`].
    components: CowComponentTable<ComponentRecord>,
    /// Incrementally maintained `parent -> sorted direct children` index (S16).
    /// `None` holds world-rooted entities; `Some(pid)` holds direct children of `pid`.
    children_by_parent: CowChildrenIndex,
    /// Incrementally maintained `ComponentKind -> attached ComponentId` index (S17).
    components_by_kind: [Arc<Vec<ComponentId>>; ComponentKind::COUNT],
    /// Highest lamport that successfully applied (drift gate base).
    /// Raised only on `Applied` / `AppliedAsReparent` — never on reject, never
    /// by clamping a far-future clock into the store.
    max_lamport: u64,
    /// Monotonic local mutation counter incremented on every accepted state change (S15).
    /// Detects changes even when a valid LWW op carries `ts.lamport <= max_lamport`.
    mutation_rev: u64,
    /// Monotonic counter bumped only on changes that can alter the Dual-AST Logic graph
    /// (Logic component CRUD/props/enabled or entity live/trash topology changes · S15).
    logic_mutation_rev: u64,
    /// Monotonic counter bumped on any change that can alter spatial component projection
    /// (`is_spatial_authoring()` component Attach/Detach/Enabled, Mesh/Collider property
    /// updates, or live/trash parent topology changes · s-773).
    component_projection_rev: u64,
    /// Dense diffs for Sim Arena Step 0 Drain (tick-boundary Lost Update barrier).
    patches: Vec<SimPatch>,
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
            patches: Vec::new(),
        }
    }
}

impl SceneStore {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    #[inline]
    pub fn contains(&self, entity_id: EntityId) -> bool {
        self.nodes.contains(entity_id)
    }

    #[inline]
    pub fn max_lamport(&self) -> u64 {
        self.max_lamport
    }

    /// Monotonic counter bumped on every accepted mutation (even when `ts.lamport <= max_lamport`).
    #[inline]
    pub fn mutation_rev(&self) -> u64 {
        self.mutation_rev
    }

    /// Monotonic counter bumped only on mutations that can affect `ComponentKind::Logic` graphs (S15).
    #[inline]
    pub fn logic_mutation_rev(&self) -> u64 {
        self.logic_mutation_rev
    }

    /// Monotonic counter bumped on mutations that can affect spatial component projection
    /// (including `Material` / `ObjectRoot` Attach/Detach/Enabled that emit no `SimPatch` · s-773).
    #[inline]
    pub fn component_projection_rev(&self) -> u64 {
        self.component_projection_rev
    }

    /// Parent of `entity_id` (`None` if missing or world-rooted).
    ///
    /// Trashed nodes report [`TRASH_ENTITY_ID`] as parent.
    pub fn parent(&self, entity_id: EntityId) -> Option<EntityId> {
        self.nodes.get(entity_id).and_then(|n| n.parent)
    }

    /// Walk ancestors from `entity_id` up to `MAX_PARENT_HOPS` (64) and return the first
    /// non-empty `EDIT_SCOPE_OWNER_SUB` (S22 subtree partial ACL).
    ///
    /// Returns `Err` fail-closed if the ancestor chain exceeds `MAX_PARENT_HOPS` (cycle/corrupt).
    pub fn effective_edit_scope_owner(
        &self,
        entity_id: EntityId,
    ) -> Result<Option<&str>, &'static str> {
        const MAX_PARENT_HOPS: usize = 64;
        let mut cur = Some(entity_id);
        for _ in 0..=MAX_PARENT_HOPS {
            let Some(eid) = cur else {
                return Ok(None);
            };
            if let Some(PropValue::Bytes(raw)) =
                self.property(eid, alchemy_protocol::edit_field_id::EDIT_SCOPE_OWNER_SUB)
            {
                let owner = core::str::from_utf8(raw)
                    .map_err(|_| "invalid utf-8 in EDIT_SCOPE_OWNER_SUB")?;
                let trimmed = owner.trim();
                if !trimmed.is_empty() {
                    return Ok(Some(trimmed));
                }
            }
            cur = self.parent(eid).filter(|&p| !is_trash_entity_id(p));
        }
        Err("parent hop limit exceeded")
    }

    /// `true` when the node is present and parented under the virtual trash.
    #[inline]
    pub fn is_trashed(&self, entity_id: EntityId) -> bool {
        matches!(self.parent(entity_id), Some(p) if is_trash_entity_id(p))
    }

    /// Present in the sparse set **and** not under trash (edit / Save live walk).
    #[inline]
    pub fn is_live(&self, entity_id: EntityId) -> bool {
        self.nodes.contains(entity_id) && !self.is_trashed(entity_id)
    }

    /// Packed entity ids currently in the sparse set (includes trashed rows).
    /// Prefer [`Self::is_live`] when excluding logical deletes.
    #[inline]
    pub fn entity_ids(&self) -> &[EntityId] {
        self.nodes.dense_slots()
    }

    /// Direct children of `parent` (`None` = world roots), kept sorted by [`EntityId`] ascending (S16).
    ///
    /// Cost: O(1) lookup, zero allocations.
    #[inline]
    pub fn children_of(&self, parent: Option<EntityId>) -> &[EntityId] {
        self.children_by_parent.children_of(parent)
    }

    /// World-rooted entity IDs (`parent == None`), sorted by [`EntityId`] ascending (S16).
    #[inline]
    pub fn root_entity_ids(&self) -> &[EntityId] {
        self.children_of(None)
    }

    /// Collect all live entity IDs in the subtree rooted at `root` in deterministic BFS order (S16).
    ///
    /// Cost: O(subtree size) via [`Self::children_of`] (no O(N) full-store scan).
    pub fn subtree_entity_ids(&self, root: EntityId) -> Vec<EntityId> {
        if root == 0 || !self.is_live(root) {
            return Vec::new();
        }
        let mut visited = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut queue = std::collections::VecDeque::new();
        visited.insert(root);
        queue.push_back(root);
        while let Some(eid) = queue.pop_front() {
            out.push(eid);
            for &child in self.children_of(Some(eid)) {
                if self.is_live(child) && visited.insert(child) {
                    queue.push_back(child);
                }
            }
        }
        out
    }

    #[inline]
    fn index_insert_child(&mut self, parent: Option<EntityId>, child: EntityId) {
        self.children_by_parent.insert_child(parent, child);
    }

    #[inline]
    fn index_remove_child(&mut self, parent: Option<EntityId>, child: EntityId) {
        self.children_by_parent.remove_child(parent, child);
    }

    #[inline]
    fn kind_index_insert(&mut self, kind: ComponentKind, cid: ComponentId) {
        let slot = &mut self.components_by_kind[kind.index()];
        if let Err(pos) = slot.binary_search(&cid) {
            Arc::make_mut(slot).insert(pos, cid);
        }
    }

    #[inline]
    fn kind_index_remove(&mut self, kind: ComponentKind, cid: ComponentId) {
        let slot = &mut self.components_by_kind[kind.index()];
        if let Ok(pos) = slot.binary_search(&cid) {
            Arc::make_mut(slot).remove(pos);
        }
    }

    #[inline]
    fn index_move_child(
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

    /// Current LWW value for `(entity_id, prop_key)`, if any.
    pub fn property(&self, entity_id: EntityId, prop_key: u32) -> Option<&PropValue> {
        self.nodes
            .get(entity_id)
            .and_then(|n| n.props.get(&prop_key).map(|p| &p.value))
    }

    /// Legacy compatibility alias for [`super::legacy_compat::legacy_node_half_extent`] (S12 / s-773).
    ///
    /// Prefer calling [`super::legacy_compat::legacy_node_half_extent`] directly from
    /// compatibility-boundary code so mainline callers do not depend on legacy node shape fields.
    pub fn node_half_extent(&self, entity_id: EntityId) -> Option<f32> {
        super::legacy_compat::legacy_node_half_extent(self, entity_id)
    }

    /// Validated 64-char ASCII hex BLAKE3 mesh ref stored on `entity_id`, if any (S12).
    pub fn node_blake3_hex(&self, entity_id: EntityId) -> Option<String> {
        match self.property(entity_id, alchemy_protocol::edit_field_id::BLAKE3) {
            Some(PropValue::Bytes(b)) if b.len() == 64 && b.iter().all(u8::is_ascii_hexdigit) => {
                std::str::from_utf8(b).ok().map(str::to_ascii_lowercase)
            }
            _ => None,
        }
    }

    /// Scene flags (`SCENE_FLAG_*`) stored on `entity_id`, or `0` if unset (S12).
    ///
    /// Contains the canonical `SCENE_FLAG_LOCKED` edit-protection ACL bit (preserved across
    /// s-773). Legacy `SCENE_FLAG_GRABBABLE` interpretation lives in [`super::legacy_compat`].
    pub fn node_flags(&self, entity_id: EntityId) -> u32 {
        match self.property(entity_id, alchemy_protocol::edit_field_id::FLAGS) {
            Some(PropValue::U32(flags)) => *flags,
            _ => 0,
        }
    }

    /// RGBA tint stored on `entity_id`, if any (S12).
    pub fn node_color_rgba(&self, entity_id: EntityId) -> Option<[f32; 4]> {
        match self.property(entity_id, alchemy_protocol::edit_field_id::COLOR_RGBA) {
            Some(PropValue::F32x4(rgba)) if rgba.iter().all(|c| c.is_finite()) => Some(*rgba),
            _ => None,
        }
    }

    /// Remove a node property entry directly (compensating rollback of an
    /// optimistic first-write; not a CRDT op).
    pub fn remove_property(&mut self, entity_id: EntityId, prop_key: u32) -> bool {
        if !self
            .nodes
            .get(entity_id)
            .is_some_and(|n| n.props.contains_key(&prop_key))
        {
            return false;
        }
        let removed = self
            .nodes
            .get_mut(entity_id)
            .is_some_and(|n| n.props.remove(&prop_key).is_some());
        if removed {
            self.mutation_rev = self.mutation_rev.wrapping_add(1);
        }
        removed
    }

    /// All LWW props for `entity_id`, sorted by `prop_key` (RoomSnapshot export).
    ///
    /// Missing entity → empty vec. Values are cloned.
    pub fn properties(&self, entity_id: EntityId) -> Vec<(u32, PropValue)> {
        let Some(record) = self.nodes.get(entity_id) else {
            return Vec::new();
        };
        let mut out: Vec<(u32, PropValue)> = record
            .props
            .iter()
            .map(|(k, v)| (*k, v.value.clone()))
            .collect();
        out.sort_by_key(|(k, _)| *k);
        out
    }

    /// Look up a component record by [`ComponentId`] (includes detached tombstones).
    #[inline]
    pub fn component(&self, component_id: ComponentId) -> Option<&ComponentRecord> {
        self.components.get(&component_id)
    }

    /// Look up a live (attached) component's property value.
    pub fn component_property(
        &self,
        component_id: ComponentId,
        prop_key: u32,
    ) -> Option<&PropValue> {
        self.components
            .get(&component_id)
            .filter(|c| c.attached)
            .and_then(|c| c.property(prop_key))
    }

    /// Deterministic attach-order component IDs recorded on `entity_id`
    /// (may include detached tombstones until [`Self::gc_detached_components`]).
    pub fn entity_component_ids(&self, entity_id: EntityId) -> &[ComponentId] {
        self.nodes
            .get(entity_id)
            .map(|n| n.component_ids.as_slice())
            .unwrap_or(&[])
    }

    /// Iterate attached (non-tombstone) components owned by `entity_id` in attach order.
    pub fn entity_components(&self, entity_id: EntityId) -> impl Iterator<Item = &ComponentRecord> {
        self.entity_component_ids(entity_id)
            .iter()
            .filter_map(|cid| self.components.get(cid).filter(|c| c.attached))
    }

    /// Iterate all attached components belonging to live (non-trashed) entities (S15).
    pub fn live_components(&self) -> impl Iterator<Item = &ComponentRecord> {
        self.components
            .values()
            .filter(|c| c.attached && self.is_live(c.owner))
    }

    /// Attached component IDs of `kind`, sorted by [`ComponentId`] ascending (S17).
    ///
    /// Cost: O(1) slice borrow, zero allocations.
    #[inline]
    pub fn component_ids_of_kind(&self, kind: ComponentKind) -> &[ComponentId] {
        self.components_by_kind[kind.index()].as_slice()
    }

    /// Iterate attached components of `kind` in deterministic [`ComponentId`] ascending order (S17).
    ///
    /// Cost: O(components of `kind`), independent of total entity count.
    pub fn components_of_kind(
        &self,
        kind: ComponentKind,
    ) -> impl Iterator<Item = &ComponentRecord> {
        self.component_ids_of_kind(kind)
            .iter()
            .filter_map(|cid| self.components.get(cid).filter(|c| c.attached))
    }

    /// Total component records stored (including detached tombstones).
    #[inline]
    pub fn component_count(&self) -> usize {
        self.components.len()
    }

    /// Physically reclaim detached (`attached == false`) component tombstones.
    ///
    /// **Contract**: call only at a quiescence boundary (e.g. after Save / snapshot
    /// compaction) when delayed `AttachComponent` ops for those reclaimed IDs can no
    /// longer arrive; once removed, the tombstone no longer blocks ID reuse.
    ///
    /// Returns the number of reclaimed component records.
    pub fn gc_detached_components(&mut self) -> usize {
        let mut affected_owners: Vec<EntityId> = Vec::new();
        let mut count = 0usize;
        for c in self.components.values() {
            if !c.attached {
                count += 1;
                affected_owners.push(c.owner);
            }
        }
        if count == 0 {
            return 0;
        }
        self.components.retain(|_, c| c.attached);
        affected_owners.sort_unstable();
        affected_owners.dedup();
        for owner in affected_owners {
            if let Some(node) = self.nodes.get_mut(owner) {
                node.component_ids
                    .retain(|id| self.components.contains_key(id));
            }
        }
        count
    }

    /// Pending dense patches (not yet drained for Arena Step 0).
    #[inline]
    pub fn pending_patches(&self) -> &[SimPatch] {
        &self.patches
    }

    /// Host / boot insert: create or replace a live node **without** LWW or
    /// [`SimPatch`] enqueue. Parent may be absent (forward-ref seed order).
    ///
    /// When `parent` is already live, runs the same cycle / depth gate as
    /// [`CrdtOp::MoveNode`] (fresh or re-seed). Fresh insert can still cycle if
    /// an ancestor already forward-refs `node` as its parent. Missing parent
    /// skips the gate — caller must not leave a permanent cycle after the
    /// full seed pass. Rejects invalid ids (`u32::MAX`, [`TRASH_ENTITY_ID`],
    /// self-parent, parent = trash / trashed node, **already-trashed `node`**).
    ///
    /// Trashed rows must be hard-removed (or revived via host
    /// `trash.forget` + remove + re-seed) — silent un-trash is forbidden.
    pub fn seed_node(&mut self, node: EntityId, parent: Option<EntityId>) -> bool {
        if !valid_spawn_id(node) {
            return false;
        }
        if self.is_trashed(node) {
            return false;
        }
        if let Some(p) = parent {
            if !valid_parent_id(p) || p == node {
                return false;
            }
            if self.is_trashed(p) {
                return false;
            }
            if self.nodes.contains(p) && self.cycle_check(node, p).is_err() {
                return false;
            }
        }
        let ts = OpTimestamp::new(self.max_lamport.saturating_add(1), 0);
        let old_parent = self.nodes.get(node).map(|n| n.parent);
        if let Some(existing) = self.nodes.get_mut(node) {
            existing.parent_ts = ts;
            existing.parent = parent;
            // Props kept on re-seed (same as live re-Spawn contract).
            if let Some(old) = old_parent {
                self.index_move_child(old, parent, node);
            }
        } else {
            self.nodes.insert(
                node,
                NodeRecord {
                    parent_ts: ts,
                    parent,
                    props: HashMap::new(),
                    component_ids: Vec::new(),
                },
            );
            self.index_insert_child(parent, node);
        }
        self.note_lamport(ts);
        self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
        true
    }

    /// Remove a live node and enqueue [`SimPatch::FreeSlot`] (**Arena drain path**).
    ///
    /// Children that pointed at it become world-rooted (`parent = None`;
    /// `parent_ts` unchanged).
    ///
    /// # Who should call this
    ///
    /// Only callers that **drain** [`Self::drain_patches`] into Sim Arena (and do
    /// **not** also free via FrameBridge/physics). Host live despawn must use
    /// [`Self::remove_node_sparse`] — calling this from the facade while
    /// FrameBridge still owns dense free → **double FreeSlot**.
    ///
    /// Cost: O(direct children) via `children_by_parent` reverse index (S16).
    pub fn remove_node(&mut self, entity_id: EntityId) -> bool {
        self.remove_node_inner(entity_id, true)
    }

    /// Remove a live node **without** [`SimPatch::FreeSlot`].
    ///
    /// Trash GC / host hard-delete path: dense free stays with
    /// FrameBridge/physics until Arena drain is the sole free owner.
    pub fn remove_node_sparse(&mut self, entity_id: EntityId) -> bool {
        self.remove_node_inner(entity_id, false)
    }

    /// Logical delete: reparent direct children under a **live** restore parent
    /// (this node's live parent, else world root), then MoveNode under
    /// [`TRASH_ENTITY_ID`].
    ///
    /// Read-only gate for [`Self::move_to_trash_sparse`] (x0110).
    ///
    /// Same reject set as the mutating path's preflight (id / drift / missing /
    /// already-trashed / stale parent_ts / child evacuate cycle·depth). Does
    /// **not** mutate. On `Ok`, returns the Undo restore parent (`None` = root).
    pub fn preflight_move_to_trash_sparse(
        &self,
        entity_id: EntityId,
        ts: OpTimestamp,
    ) -> Result<Option<EntityId>, ApplyOutcome> {
        if !valid_spawn_id(entity_id) {
            return Err(ApplyOutcome::RejectedInvalidId);
        }
        if !ts.within_drift(self.max_lamport) {
            return Err(ApplyOutcome::RejectedClockDrift);
        }
        if !self.nodes.contains(entity_id) {
            return Err(ApplyOutcome::RejectedMissing);
        }
        if self.is_trashed(entity_id) {
            return Err(ApplyOutcome::RejectedStale);
        }

        let restore_parent = match self.parent(entity_id) {
            Some(p) if self.is_live(p) => Some(p),
            _ => None,
        };

        let Some(rec) = self.nodes.get(entity_id) else {
            return Err(ApplyOutcome::RejectedMissing);
        };
        if ts <= rec.parent_ts {
            return Err(ApplyOutcome::RejectedStale);
        }

        for &child in self.children_of(Some(entity_id)) {
            let Some(n) = self.nodes.get(child) else {
                continue;
            };
            if ts <= n.parent_ts {
                return Err(ApplyOutcome::RejectedStale);
            }
            if let Some(p) = restore_parent {
                self.cycle_check(child, p)?;
            }
        }
        Ok(restore_parent)
    }

    /// Child 退避 is **all-or-nothing**: preflight then apply; any failure rolls
    /// children back to `entity_id` (direct parent_ts restore — not a CRDT op).
    /// Already-trashed → [`ApplyOutcome::RejectedStale`] (no `Ok(TRASH)` misuse).
    ///
    /// Does **not** enqueue [`SimPatch`] (facade / FrameBridge dense free).
    ///
    /// Returns the parent to restore on Undo (`None` = world root). Dangling /
    /// trashed recorded parents collapse to `None` so Undo never targets a hole.
    pub fn move_to_trash_sparse(
        &mut self,
        entity_id: EntityId,
        ts: OpTimestamp,
    ) -> Result<Option<EntityId>, ApplyOutcome> {
        let restore_parent = self.preflight_move_to_trash_sparse(entity_id, ts)?;

        let snapshots: Vec<(EntityId, Option<EntityId>, OpTimestamp)> = self
            .children_of(Some(entity_id))
            .iter()
            .filter_map(|&id| self.nodes.get(id).map(|n| (id, n.parent, n.parent_ts)))
            .collect();

        let lamport_before = self.max_lamport;
        for &(child, _, _) in &snapshots {
            match self.apply_move(ts, child, restore_parent, false) {
                ApplyOutcome::Applied => {}
                other => {
                    self.restore_child_parents(&snapshots, lamport_before);
                    return Err(other);
                }
            }
        }

        match self.apply_move(ts, entity_id, Some(TRASH_ENTITY_ID), false) {
            ApplyOutcome::Applied => {
                self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
                self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
                Ok(restore_parent)
            }
            other => {
                self.restore_child_parents(&snapshots, lamport_before);
                Err(other)
            }
        }
    }

    /// Restore a logically deleted (trashed) node back to `restore_parent` (`None` = root) (S13).
    ///
    /// Fail-closed:
    /// - Missing node (e.g. GC'd) → `RejectedMissing`
    /// - Already live (e.g. restored by another peer) → `RejectedStale`
    /// - Missing / trashed / cyclic `restore_parent` → `RejectedMissing` / `RejectedCycle` / `RejectedInvalidId`
    pub fn restore_from_trash_sparse(
        &mut self,
        entity_id: EntityId,
        restore_parent: Option<EntityId>,
        ts: OpTimestamp,
    ) -> ApplyOutcome {
        if !valid_spawn_id(entity_id) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !ts.within_drift(self.max_lamport) {
            return ApplyOutcome::RejectedClockDrift;
        }
        let Some(rec) = self.nodes.get(entity_id) else {
            return ApplyOutcome::RejectedMissing;
        };
        if !self.is_trashed(entity_id) {
            return ApplyOutcome::RejectedStale;
        }
        if ts <= rec.parent_ts {
            return ApplyOutcome::RejectedStale;
        }
        if let Some(p) = restore_parent {
            if !valid_parent_id(p) || p == entity_id {
                return ApplyOutcome::RejectedInvalidId;
            }
            if !self.is_live(p) {
                return ApplyOutcome::RejectedMissing;
            }
            if let Err(outcome) = self.cycle_check(entity_id, p) {
                return outcome;
            }
        }
        let old_parent = self.nodes.get(entity_id).map(|r| r.parent);
        if let Some(rec) = self.nodes.get_mut(entity_id) {
            rec.parent = restore_parent;
            rec.parent_ts = ts;
            if let Some(old) = old_parent {
                self.index_move_child(old, restore_parent, entity_id);
            }
            self.note_lamport(ts);
            self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
            self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
            ApplyOutcome::Applied
        } else {
            ApplyOutcome::RejectedMissing
        }
    }

    /// Compensate a failed multi-child evacuate (parent / parent_ts / max_lamport).
    fn restore_child_parents(
        &mut self,
        snapshots: &[(EntityId, Option<EntityId>, OpTimestamp)],
        lamport_before: u64,
    ) {
        for &(child, old_parent, old_ts) in snapshots {
            let current_parent = self.nodes.get(child).map(|r| r.parent);
            if let Some(rec) = self.nodes.get_mut(child) {
                rec.parent = old_parent;
                rec.parent_ts = old_ts;
                if let Some(cur) = current_parent {
                    self.index_move_child(cur, old_parent, child);
                }
            }
        }
        self.max_lamport = lamport_before;
    }

    fn remove_node_inner(&mut self, entity_id: EntityId, enqueue_patches: bool) -> bool {
        if !self.nodes.contains(entity_id) {
            return false;
        }
        let orphans: Vec<EntityId> = self.children_by_parent.take_children(Some(entity_id));
        let removed = self.nodes.remove(entity_id);
        if let Some(rec) = removed {
            self.index_remove_child(rec.parent, entity_id);
            for &cid in &rec.component_ids {
                if let Some(comp) = self.components.remove(&cid) {
                    if comp.attached {
                        self.kind_index_remove(comp.kind, cid);
                    }
                }
            }
        }
        for id in orphans {
            if let Some(rec) = self.nodes.get_mut(id) {
                rec.parent = None;
                self.index_insert_child(None, id);
            }
        }
        if enqueue_patches {
            self.patches.push(SimPatch::FreeSlot {
                slot: entity_as_slot(entity_id),
            });
        }
        self.mutation_rev = self.mutation_rev.wrapping_add(1);
        self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
        self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
        true
    }

    /// Enqueue a dense patch (transform / bits / box / free). Does not touch
    /// sparse LWW state. Spawn/Move auto-enqueue; callers push the rest here.
    #[inline]
    pub fn enqueue_patch(&mut self, patch: SimPatch) {
        self.patches.push(patch);
    }

    /// Take the patch queue for Arena Drain (leaves the store queue empty).
    #[inline]
    pub fn drain_patches(&mut self) -> Vec<SimPatch> {
        std::mem::take(&mut self.patches)
    }

    /// Apply one host-ordered op. Successful Spawn / Move enqueue [`SimPatch`].
    /// Reject outcomes leave the store unchanged and do **not** enqueue.
    pub fn apply(&mut self, op: CrdtOp) -> ApplyOutcome {
        self.apply_inner(op, true)
    }

    /// Sparse LWW only — **no** [`SimPatch`] enqueue.
    ///
    /// Host LiveEdit facade uses this while FrameBridge owns the dense
    /// Reparent/SetField path. When Arena drain is wired from the ledger SSoT,
    /// switch facade callers to [`Self::apply`] (or drain this queue) so patches
    /// are not double-applied.
    pub fn apply_sparse(&mut self, op: CrdtOp) -> ApplyOutcome {
        self.apply_inner(op, false)
    }

    fn apply_inner(&mut self, op: CrdtOp, enqueue_patches: bool) -> ApplyOutcome {
        let ts = op.timestamp();
        if !ts.within_drift(self.max_lamport) {
            return ApplyOutcome::RejectedClockDrift;
        }
        let (out, affects_logic, affects_projection) = match op {
            CrdtOp::SpawnNode { node, parent, .. } => (
                self.apply_spawn(ts, node, parent, enqueue_patches),
                true,
                false,
            ),
            CrdtOp::MoveNode {
                node, new_parent, ..
            } => (
                self.apply_move(ts, node, new_parent, enqueue_patches),
                true,
                true,
            ),
            CrdtOp::SetProperty {
                node,
                prop_key,
                value,
                ..
            } => (
                self.apply_set_property(ts, node, prop_key, value),
                false,
                false,
            ),
            CrdtOp::AttachComponent {
                component_id,
                owner,
                kind,
                ..
            } => (
                self.apply_attach_component(ts, component_id, owner, kind, enqueue_patches),
                matches!(kind, ComponentKind::Logic | ComponentKind::UiButton),
                kind.role().is_spatial_authoring(),
            ),
            CrdtOp::DetachComponent { component_id, .. } => {
                let kind = self.components.get(&component_id).map(|c| c.kind);
                (
                    self.apply_detach_component(ts, component_id, enqueue_patches),
                    matches!(kind, Some(ComponentKind::Logic | ComponentKind::UiButton)),
                    kind.is_some_and(|k| k.role().is_spatial_authoring()),
                )
            }
            CrdtOp::SetComponentEnabled {
                component_id,
                enabled,
                ..
            } => {
                let kind = self.components.get(&component_id).map(|c| c.kind);
                (
                    self.apply_set_component_enabled(ts, component_id, enabled, enqueue_patches),
                    matches!(kind, Some(ComponentKind::Logic | ComponentKind::UiButton)),
                    kind.is_some_and(|k| k.role().is_spatial_authoring()),
                )
            }
            CrdtOp::SetComponentProperty {
                component_id,
                prop_key,
                value,
                ..
            } => {
                let kind = self.components.get(&component_id).map(|c| c.kind);
                (
                    self.apply_set_component_property(
                        ts,
                        component_id,
                        prop_key,
                        value,
                        enqueue_patches,
                    ),
                    matches!(kind, Some(ComponentKind::Logic))
                        || (matches!(kind, Some(ComponentKind::UiButton))
                            && prop_key == alchemy_protocol::edit_field_id::UI_BUTTON_PULSE),
                    kind.is_some_and(|k| {
                        matches!(
                            k.role(),
                            ComponentRole::Mesh
                                | ComponentRole::Collider
                                | ComponentRole::PhysicsBody
                        )
                    }),
                )
            }
        };
        if out.is_success() {
            if affects_logic {
                self.logic_mutation_rev = self.logic_mutation_rev.wrapping_add(1);
            }
            if affects_projection {
                self.component_projection_rev = self.component_projection_rev.wrapping_add(1);
            }
        }
        out
    }

    fn apply_spawn(
        &mut self,
        ts: OpTimestamp,
        node: EntityId,
        parent: Option<EntityId>,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if !valid_spawn_id(node) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if let Some(p) = parent {
            if !valid_parent_id(p) {
                return ApplyOutcome::RejectedInvalidId;
            }
            if p == node {
                return ApplyOutcome::RejectedCycle;
            }
            if !self.nodes.contains(p) || self.is_trashed(p) {
                return ApplyOutcome::RejectedMissing;
            }
        }

        if let Some(existing) = self.nodes.get(node) {
            if self.is_trashed(node) {
                return ApplyOutcome::RejectedMissing;
            }
            if ts <= existing.parent_ts {
                return ApplyOutcome::RejectedStale;
            }
            // Live re-Spawn ≠ regenerate: parent LWW only; props stay.
            // Phase 1b provisional (host resend / newer parent ts); dedicated
            // "already live" hard-error remains optional for a later slice.
            return match self.apply_move(ts, node, parent, enqueue_patches) {
                ApplyOutcome::Applied => ApplyOutcome::AppliedAsReparent,
                other => other,
            };
        }

        self.nodes.insert(
            node,
            NodeRecord {
                parent_ts: ts,
                parent,
                props: HashMap::new(),
                component_ids: Vec::new(),
            },
        );
        self.index_insert_child(parent, node);
        self.note_lamport(ts);
        if enqueue_patches {
            self.patches.push(SimPatch::AllocateSlot {
                slot: entity_as_slot(node),
                parent: parent.map(entity_as_slot),
            });
        }
        ApplyOutcome::Applied
    }

    fn apply_move(
        &mut self,
        ts: OpTimestamp,
        node: EntityId,
        new_parent: Option<EntityId>,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if !valid_spawn_id(node) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !self.nodes.contains(node) {
            return ApplyOutcome::RejectedMissing;
        }
        if let Some(p) = new_parent {
            if is_trash_entity_id(p) {
                // Virtual trash parent: no sparse row, no descendant cycle walk.
                if p == node {
                    return ApplyOutcome::RejectedCycle;
                }
            } else {
                if !valid_parent_id(p) {
                    return ApplyOutcome::RejectedInvalidId;
                }
                if !self.nodes.contains(p) {
                    return ApplyOutcome::RejectedMissing;
                }
                // Refuse parenting under a logically deleted node (GC would
                // orphan grandchildren to world root).
                if self.is_trashed(p) {
                    return ApplyOutcome::RejectedMissing;
                }
                match self.cycle_check(node, p) {
                    Ok(()) => {}
                    Err(outcome) => return outcome,
                }
            }
        }

        let old_parent = {
            let Some(record) = self.nodes.get(node) else {
                return ApplyOutcome::RejectedMissing;
            };
            if ts <= record.parent_ts {
                return ApplyOutcome::RejectedStale;
            }
            record.parent
        };
        if let Some(record) = self.nodes.get_mut(node) {
            record.parent_ts = ts;
            record.parent = new_parent;
        }
        self.index_move_child(old_parent, new_parent, node);
        self.note_lamport(ts);
        if enqueue_patches {
            // Arena has no trash slot — emit SetParent with None (detached) for
            // trash, matching logical hide until FreeSlot on GC.
            let patch_parent = new_parent.filter(|p| !is_trash_entity_id(*p));
            self.patches.push(SimPatch::SetParent {
                slot: entity_as_slot(node),
                parent: patch_parent.map(entity_as_slot),
            });
        }
        ApplyOutcome::Applied
    }

    fn apply_set_property(
        &mut self,
        ts: OpTimestamp,
        node: EntityId,
        prop_key: u32,
        value: PropValue,
    ) -> ApplyOutcome {
        if !valid_spawn_id(node) {
            return ApplyOutcome::RejectedInvalidId;
        }
        {
            let Some(record) = self.nodes.get(node) else {
                return ApplyOutcome::RejectedMissing;
            };
            if let Some(prev) = record.props.get(&prop_key) {
                if ts <= prev.ts {
                    return ApplyOutcome::RejectedStale;
                }
            }
        }
        if let Some(record) = self.nodes.get_mut(node) {
            record.props.insert(prop_key, LwwValue { ts, value });
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    /// Aggregate Ring 2 `attached_masks` summary bits for `entity_id` (S4 · §5.3).
    ///
    /// Bit is `1` iff at least one attached component of the mapped [`ComponentKind`] exists.
    pub fn summary_attached_bits(&self, entity_id: EntityId) -> u64 {
        let mut mask = 0u64;
        for rec in self.entity_components(entity_id) {
            if let Some(bit) = rec.kind.arena_summary_bit() {
                mask |= bit;
            }
        }
        mask
    }

    /// Aggregate Ring 2 `enabled_masks` summary bits for `entity_id` (S4 · §5.3).
    ///
    /// Bit is `1` iff at least one attached & enabled component of the mapped [`ComponentKind`] exists.
    pub fn summary_enabled_bits(&self, entity_id: EntityId) -> u64 {
        let mut mask = 0u64;
        for rec in self.entity_components(entity_id) {
            if rec.enabled {
                if let Some(bit) = rec.kind.arena_summary_bit() {
                    mask |= bit;
                }
            }
        }
        mask
    }

    fn enqueue_summary_bit_diff(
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

    fn apply_attach_component(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        owner: EntityId,
        kind: ComponentKind,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 || !valid_spawn_id(owner) {
            return ApplyOutcome::RejectedInvalidId;
        }
        if !self.is_live(owner) {
            return ApplyOutcome::RejectedMissing;
        }
        if let Some(existing) = self.components.get(&component_id) {
            // ComponentId is globally unique and never reused after Detach.
            if !existing.attached || existing.owner != owner || existing.kind != kind {
                return ApplyOutcome::RejectedInvalidId;
            }
            return ApplyOutcome::RejectedStale;
        }

        let (before_att, before_en) = if enqueue_patches {
            (
                self.summary_attached_bits(owner),
                self.summary_enabled_bits(owner),
            )
        } else {
            (0, 0)
        };

        let record = ComponentRecord {
            id: component_id,
            owner,
            kind,
            attached: true,
            attach_ts: ts,
            enabled: true,
            enabled_ts: ts,
            props: HashMap::new(),
        };
        self.components.insert(component_id, record);
        self.kind_index_insert(kind, component_id);
        if let Some(node) = self.nodes.get_mut(owner) {
            node.component_ids.push(component_id);
        }
        if enqueue_patches {
            self.enqueue_summary_bit_diff(owner, before_att, before_en);
            if matches!(kind.role(), ComponentRole::Mesh | ComponentRole::Collider) {
                self.enqueue_procedural_bounds_projection(owner);
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    fn apply_detach_component(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        let (owner, kind) = {
            let Some(record) = self.components.get(&component_id) else {
                return ApplyOutcome::RejectedMissing;
            };
            if !record.attached || !node_is_live(&self.nodes, record.owner) {
                return ApplyOutcome::RejectedMissing;
            }
            if ts <= record.attach_ts {
                return ApplyOutcome::RejectedStale;
            }
            (record.owner, record.kind)
        };
        let (before_att, before_en) = if enqueue_patches {
            (
                self.summary_attached_bits(owner),
                self.summary_enabled_bits(owner),
            )
        } else {
            (0, 0)
        };
        if let Some(record) = self.components.get_mut(&component_id) {
            record.attached = false;
            record.attach_ts = ts;
        }
        self.kind_index_remove(kind, component_id);
        if enqueue_patches {
            self.enqueue_summary_bit_diff(owner, before_att, before_en);
            if matches!(kind.role(), ComponentRole::Mesh | ComponentRole::Collider) {
                self.enqueue_procedural_bounds_projection(owner);
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    fn apply_set_component_enabled(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        enabled: bool,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        let owner = {
            let Some(record) = self.components.get(&component_id) else {
                return ApplyOutcome::RejectedMissing;
            };
            if !record.attached || !node_is_live(&self.nodes, record.owner) {
                return ApplyOutcome::RejectedMissing;
            }
            if ts <= record.enabled_ts {
                return ApplyOutcome::RejectedStale;
            }
            record.owner
        };
        let (before_att, before_en) = if enqueue_patches {
            (
                self.summary_attached_bits(owner),
                self.summary_enabled_bits(owner),
            )
        } else {
            (0, 0)
        };
        let kind = self.components.get(&component_id).map(|c| c.kind);
        if let Some(record) = self.components.get_mut(&component_id) {
            record.enabled = enabled;
            record.enabled_ts = ts;
        }
        if enqueue_patches {
            self.enqueue_summary_bit_diff(owner, before_att, before_en);
            if kind
                .is_some_and(|k| matches!(k.role(), ComponentRole::Mesh | ComponentRole::Collider))
            {
                self.enqueue_procedural_bounds_projection(owner);
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    fn apply_set_component_property(
        &mut self,
        ts: OpTimestamp,
        component_id: ComponentId,
        prop_key: u32,
        value: PropValue,
        enqueue_patches: bool,
    ) -> ApplyOutcome {
        if component_id == 0 {
            return ApplyOutcome::RejectedInvalidId;
        }
        let (owner, kind) = {
            let Some(record) = self.components.get(&component_id) else {
                return ApplyOutcome::RejectedMissing;
            };
            if !record.attached || !node_is_live(&self.nodes, record.owner) {
                return ApplyOutcome::RejectedMissing;
            }
            if let Some(prev) = record.props.get(&prop_key) {
                if ts <= prev.ts {
                    return ApplyOutcome::RejectedStale;
                }
            }
            (record.owner, record.kind)
        };
        let track_bounds =
            enqueue_patches && matches!(kind.role(), ComponentRole::Mesh | ComponentRole::Collider);
        let before_bounds = track_bounds
            .then(|| super::projection::entity_procedural_bounds_projection(self, owner));
        if let Some(record) = self.components.get_mut(&component_id) {
            record.props.insert(prop_key, LwwValue { ts, value });
        }
        if let Some(before) = before_bounds {
            let after = super::projection::entity_procedural_bounds_projection(self, owner);
            if after != before {
                self.enqueue_procedural_bounds_projection(owner);
            }
        }
        self.note_lamport(ts);
        ApplyOutcome::Applied
    }

    /// Enqueue [`SimPatch::SetProceduralBounds`] from enabled `Collider` / `Mesh` roles (s-715 / s-770).
    ///
    /// When no enabled `Collider` or `Mesh` role provides bounds, clears Arena bounds columns to zero.
    fn enqueue_procedural_bounds_projection(&mut self, owner: EntityId) {
        let (half_extents, corner_radius) =
            super::projection::entity_procedural_bounds_projection(self, owner)
                .unwrap_or(([0.0, 0.0, 0.0], 0.0));
        self.patches.push(SimPatch::SetProceduralBounds {
            slot: owner,
            half_extents,
            corner_radius,
        });
    }

    /// Cycle iff `new_parent == node` or `node` is an ancestor of `new_parent`.
    fn cycle_check(&self, node: EntityId, new_parent: EntityId) -> Result<(), ApplyOutcome> {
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
    fn note_lamport(&mut self, ts: OpTimestamp) {
        if ts.lamport > self.max_lamport {
            self.max_lamport = ts.lamport;
        }
        self.mutation_rev = self.mutation_rev.wrapping_add(1);
    }
}

/// Spawnable / movable node id (not ABSENT, not virtual trash).
#[inline]
fn valid_spawn_id(id: EntityId) -> bool {
    id != u32::MAX && !is_trash_entity_id(id)
}

/// Split-borrow helper: `true` when `entity_id` is present and not under virtual trash.
#[inline]
fn node_is_live(nodes: &CowNodeTable<NodeRecord>, entity_id: EntityId) -> bool {
    nodes
        .get(entity_id)
        .is_some_and(|n| !matches!(n.parent, Some(p) if is_trash_entity_id(p)))
}

/// Normal parent id (world root is `None`; trash is handled separately in Move).
#[inline]
fn valid_parent_id(id: EntityId) -> bool {
    id != u32::MAX && !is_trash_entity_id(id)
}

/// Phase 1b / x00e4 coexistence: Arena slot == entity id (identity map).
#[inline]
const fn entity_as_slot(id: EntityId) -> LocalSlotId {
    crate::ids::local_from_entity_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_store::MAX_LAMPORT_DRIFT;

    fn ts(lamport: u64, actor: u64) -> OpTimestamp {
        OpTimestamp::new(lamport, actor)
    }

    fn spawn(store: &mut SceneStore, lamport: u64, node: EntityId, parent: Option<EntityId>) {
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(lamport, 1),
                node,
                parent,
            }),
            ApplyOutcome::Applied
        );
    }

    #[test]
    fn move_rejects_cycle_kleppmann() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        spawn(&mut store, 3, 3, Some(2));
        // 1 → 2 → 3; moving 1 under 3 would cycle.
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(4, 1),
                node: 1,
                new_parent: Some(3),
            }),
            ApplyOutcome::RejectedCycle
        );
        assert_eq!(store.parent(1), None);
        assert_eq!(store.parent(2), Some(1));
        assert_eq!(store.parent(3), Some(2));

        // Self-parent.
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(5, 1),
                node: 2,
                new_parent: Some(2),
            }),
            ApplyOutcome::RejectedCycle
        );
        assert_eq!(store.parent(2), Some(1));
    }

    #[test]
    fn move_non_cycle_applies() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        spawn(&mut store, 3, 3, Some(2));
        // Move 3 under 1 (valid).
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(4, 1),
                node: 3,
                new_parent: Some(1),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.parent(3), Some(1));
        // Detach to root.
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(5, 1),
                node: 3,
                new_parent: None,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.parent(3), None);
    }

    #[test]
    fn property_lww_newer_wins_older_rejected() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 10, None);
        let key = 42u32;
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(2, 1),
                node: 10,
                prop_key: key,
                value: PropValue::U32(100),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.property(10, key), Some(&PropValue::U32(100)));

        // Older lamport → stale.
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(1, 99),
                node: 10,
                prop_key: key,
                value: PropValue::U32(999),
            }),
            ApplyOutcome::RejectedStale
        );
        assert_eq!(store.property(10, key), Some(&PropValue::U32(100)));

        // Same lamport, lower actor → stale; higher actor → win.
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(2, 0),
                node: 10,
                prop_key: key,
                value: PropValue::U32(1),
            }),
            ApplyOutcome::RejectedStale
        );
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(2, 2),
                node: 10,
                prop_key: key,
                value: PropValue::U32(200),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.property(10, key), Some(&PropValue::U32(200)));

        // Independent prop keys do not interfere.
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(1, 1),
                node: 10,
                prop_key: key + 1,
                value: PropValue::Bool(true),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.property(10, key + 1), Some(&PropValue::Bool(true)));
        assert_eq!(store.property(10, key), Some(&PropValue::U32(200)));
    }

    #[test]
    fn parent_lww_rejects_stale_move() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, None);
        spawn(&mut store, 3, 3, Some(1));
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(10, 1),
                node: 3,
                new_parent: Some(2),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.parent(3), Some(2));
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(5, 1),
                node: 3,
                new_parent: Some(1),
            }),
            ApplyOutcome::RejectedStale
        );
        assert_eq!(store.parent(3), Some(2));
    }

    #[test]
    fn lamport_drift_reject_blocks_lww_takeover() {
        let mut store = SceneStore::new();
        spawn(&mut store, 10, 1, None);
        assert_eq!(store.max_lamport(), 10);

        // Far-future clock is rejected (No-op); max does not ratchet.
        let far = OpTimestamp::new(u64::MAX, 1);
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: far,
                node: 1,
                prop_key: 0,
                value: PropValue::U32(1),
            }),
            ApplyOutcome::RejectedClockDrift
        );
        assert_eq!(store.max_lamport(), 10);
        assert!(store.property(1, 0).is_none());

        // Edge of the allowed window still applies.
        let edge = 10 + MAX_LAMPORT_DRIFT;
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(edge, 1),
                node: 1,
                prop_key: 0,
                value: PropValue::U32(2),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.property(1, 0), Some(&PropValue::U32(2)));
        assert_eq!(store.max_lamport(), edge);

        // One past the new window → drift reject again.
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(edge + MAX_LAMPORT_DRIFT + 1, 1),
                node: 1,
                prop_key: 0,
                value: PropValue::U32(3),
            }),
            ApplyOutcome::RejectedClockDrift
        );
        assert_eq!(store.property(1, 0), Some(&PropValue::U32(2)));
    }

    #[test]
    fn rejects_absent_sentinel_and_missing() {
        let mut store = SceneStore::new();
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(1, 1),
                node: u32::MAX,
                parent: None,
            }),
            ApplyOutcome::RejectedInvalidId
        );
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(1, 1),
                node: 99,
                prop_key: 0,
                value: PropValue::Bool(false),
            }),
            ApplyOutcome::RejectedMissing
        );
        spawn(&mut store, 1, 1, None);
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(2, 1),
                node: 1,
                new_parent: Some(99),
            }),
            ApplyOutcome::RejectedMissing
        );
    }

    #[test]
    fn spawn_self_parent_rejects_cycle() {
        let mut store = SceneStore::new();
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(1, 1),
                node: 7,
                parent: Some(7),
            }),
            ApplyOutcome::RejectedCycle
        );
        assert!(!store.contains(7));
    }

    #[test]
    fn live_respawn_is_parent_lww_keeps_props() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, None);
        spawn(&mut store, 3, 3, Some(1));
        assert_eq!(
            store.apply(CrdtOp::SetProperty {
                ts: ts(4, 1),
                node: 3,
                prop_key: 9,
                value: PropValue::U32(42),
            }),
            ApplyOutcome::Applied
        );

        // Equal ts → stale (not idempotent Applied).
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(3, 1),
                node: 3,
                parent: Some(2),
            }),
            ApplyOutcome::RejectedStale
        );
        assert_eq!(store.parent(3), Some(1));

        // Newer ts → AppliedAsReparent; props survive.
        let outcome = store.apply(CrdtOp::SpawnNode {
            ts: ts(5, 1),
            node: 3,
            parent: Some(2),
        });
        assert_eq!(outcome, ApplyOutcome::AppliedAsReparent);
        assert!(outcome.is_success());
        assert!(!ApplyOutcome::RejectedStale.is_success());
        assert_eq!(store.parent(3), Some(2));
        assert_eq!(store.property(3, 9), Some(&PropValue::U32(42)));
        assert_eq!(store.len(), 3);
    }

    #[test]
    fn empty_store_first_lamport_bounded_by_drift() {
        let mut store = SceneStore::new();
        assert_eq!(store.max_lamport(), 0);
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(MAX_LAMPORT_DRIFT + 1, 1),
                node: 1,
                parent: None,
            }),
            ApplyOutcome::RejectedClockDrift
        );
        assert!(store.is_empty());
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(MAX_LAMPORT_DRIFT, 1),
                node: 1,
                parent: None,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.max_lamport(), MAX_LAMPORT_DRIFT);
    }

    #[test]
    fn move_under_deeper_than_max_parent_hops_rejects_depth() {
        let mut store = SceneStore::new();
        // Chain 0 → 1 → … → MAX (MAX+1 nodes, MAX edges leaf→root).
        spawn(&mut store, 1, 0, None);
        for i in 1..=MAX_PARENT_HOPS as u32 {
            spawn(&mut store, u64::from(i) + 1, i, Some(i - 1));
        }
        let leaf = MAX_PARENT_HOPS as u32;
        let outsider = leaf + 1;
        spawn(&mut store, u64::from(outsider) + 1, outsider, None);
        // Walking leaf→… takes MAX_PARENT_HOPS hops without hitting root → depth.
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(u64::from(outsider) + 2, 1),
                node: outsider,
                new_parent: Some(leaf),
            }),
            ApplyOutcome::RejectedDepthExceeded
        );
        assert_eq!(store.parent(outsider), None);
    }

    #[test]
    fn seed_node_allows_missing_parent_and_skips_patches() {
        let mut store = SceneStore::new();
        assert!(store.seed_node(2, Some(1))); // parent 1 not live yet
        assert!(store.contains(2));
        assert_eq!(store.parent(2), Some(1));
        assert!(store.pending_patches().is_empty());
        assert!(store.seed_node(1, None));
        assert_eq!(store.entity_ids().len(), 2);
        assert!(!store.seed_node(u32::MAX, None));
        assert!(!store.seed_node(3, Some(3)));
    }

    #[test]
    fn seed_node_rejects_cycle_on_reseed_under_descendant() {
        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        assert!(store.seed_node(2, Some(1)));
        // Re-seed 1 under 2 would cycle.
        assert!(!store.seed_node(1, Some(2)));
        assert_eq!(store.parent(1), None);
    }

    #[test]
    fn seed_node_rejects_fresh_insert_cycle_via_forward_ref_parent() {
        let mut store = SceneStore::new();
        // A → B while B not live yet (forward-ref).
        assert!(store.seed_node(1, Some(2)));
        // Fresh B under A would close 1↔2.
        assert!(!store.seed_node(2, Some(1)));
        assert!(!store.contains(2));
        assert_eq!(store.parent(1), Some(2));
    }

    #[test]
    fn apply_sparse_mutates_without_enqueueing_patches() {
        let mut store = SceneStore::new();
        assert_eq!(
            store.apply_sparse(CrdtOp::SpawnNode {
                ts: ts(1, 1),
                node: 1,
                parent: None,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.apply_sparse(CrdtOp::SpawnNode {
                ts: ts(2, 1),
                node: 2,
                parent: Some(1),
            }),
            ApplyOutcome::Applied
        );
        assert!(store.pending_patches().is_empty());
        assert_eq!(
            store.apply_sparse(CrdtOp::MoveNode {
                ts: ts(3, 1),
                node: 2,
                new_parent: None,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.parent(2), None);
        assert!(store.pending_patches().is_empty());
    }

    #[test]
    fn remove_node_clears_orphan_parents_and_enqueues_free_slot() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        spawn(&mut store, 3, 3, Some(1));
        store.drain_patches();
        assert!(store.remove_node(1));
        assert!(!store.contains(1));
        assert_eq!(store.parent(2), None);
        assert_eq!(store.parent(3), None);
        assert_eq!(store.pending_patches(), &[SimPatch::FreeSlot { slot: 1 }]);
        assert!(!store.remove_node(1));
    }

    #[test]
    fn remove_node_sparse_skips_free_slot_patch() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        store.drain_patches();
        assert!(store.remove_node_sparse(1));
        assert!(!store.contains(1));
        assert_eq!(store.parent(2), None);
        assert!(store.pending_patches().is_empty());
    }

    #[test]
    fn successful_spawn_and_move_enqueue_sim_patches_reject_does_not() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        assert_eq!(
            store.pending_patches(),
            &[
                SimPatch::AllocateSlot {
                    slot: 1,
                    parent: None,
                },
                SimPatch::AllocateSlot {
                    slot: 2,
                    parent: Some(1),
                },
            ]
        );

        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(3, 1),
                node: 2,
                new_parent: None,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.pending_patches().last(),
            Some(&SimPatch::SetParent {
                slot: 2,
                parent: None,
            })
        );

        // Re-attach 2 under 1, then try to cycle 1 under 2.
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(4, 1),
                node: 2,
                new_parent: Some(1),
            }),
            ApplyOutcome::Applied
        );
        let before = store.pending_patches().len();
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(5, 1),
                node: 1,
                new_parent: Some(2),
            }),
            ApplyOutcome::RejectedCycle
        );
        assert_eq!(store.pending_patches().len(), before);

        let drained = store.drain_patches();
        assert_eq!(drained.len(), before);
        assert!(store.pending_patches().is_empty());
    }

    #[test]
    fn move_to_trash_sparse_reparents_children_and_marks_trashed() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        spawn(&mut store, 3, 3, Some(2));
        store.drain_patches();
        let prev = store.move_to_trash_sparse(2, ts(10, 1)).expect("trash ok");
        assert_eq!(prev, Some(1));
        assert!(store.is_trashed(2));
        assert!(!store.is_live(2));
        assert!(store.contains(2));
        assert_eq!(store.parent(2), Some(TRASH_ENTITY_ID));
        // Child 退避 under grandparent.
        assert_eq!(store.parent(3), Some(1));
        assert!(store.is_live(3));
        assert!(store.pending_patches().is_empty());
    }

    #[test]
    fn preflight_move_to_trash_sparse_rejects_without_mutate() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        assert_eq!(
            store.preflight_move_to_trash_sparse(99, ts(2, 1)),
            Err(ApplyOutcome::RejectedMissing)
        );
        assert!(store.is_live(1));
        assert_eq!(
            store.preflight_move_to_trash_sparse(1, ts(1, 1)),
            Err(ApplyOutcome::RejectedStale),
            "ts must beat parent_ts"
        );
        assert!(store.is_live(1), "failed preflight must not mutate");
        assert_eq!(store.preflight_move_to_trash_sparse(1, ts(2, 1)), Ok(None));
        assert!(store.is_live(1));
    }

    #[test]
    fn move_node_to_trash_virtual_parent_without_sparse_row() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(2, 1),
                node: 1,
                new_parent: Some(TRASH_ENTITY_ID),
            }),
            ApplyOutcome::Applied
        );
        assert!(store.is_trashed(1));
        // Patch parent filtered to None (no trash Arena slot).
        assert_eq!(
            store.pending_patches().last(),
            Some(&SimPatch::SetParent {
                slot: 1,
                parent: None,
            })
        );
    }

    #[test]
    fn spawn_rejects_trash_entity_id() {
        let mut store = SceneStore::new();
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(1, 1),
                node: TRASH_ENTITY_ID,
                parent: None,
            }),
            ApplyOutcome::RejectedInvalidId
        );
        spawn(&mut store, 1, 1, None);
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(2, 1),
                node: 2,
                parent: Some(TRASH_ENTITY_ID),
            }),
            ApplyOutcome::RejectedInvalidId
        );
    }

    #[test]
    fn move_rejects_trashed_node_as_parent() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        spawn(&mut store, 3, 3, None);
        assert!(store
            .move_to_trash_sparse(2, ts(10, 1))
            .expect("trash")
            .is_some());
        assert_eq!(
            store.apply(CrdtOp::MoveNode {
                ts: ts(11, 1),
                node: 3,
                new_parent: Some(2),
            }),
            ApplyOutcome::RejectedMissing
        );
        assert_eq!(store.parent(3), None);
    }

    #[test]
    fn move_to_trash_already_trashed_is_stale_not_ok_trash() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        assert_eq!(store.move_to_trash_sparse(1, ts(2, 1)), Ok(None));
        assert_eq!(
            store.move_to_trash_sparse(1, ts(3, 1)),
            Err(ApplyOutcome::RejectedStale)
        );
        assert!(store.is_trashed(1));
    }

    #[test]
    fn seed_node_rejects_trashed_target_and_trashed_parent() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, None);
        assert_eq!(store.move_to_trash_sparse(1, ts(3, 1)), Ok(None));
        assert!(!store.seed_node(1, None), "silent un-trash forbidden");
        assert!(store.is_trashed(1));
        assert!(!store.seed_node(3, Some(1)), "trashed parent forbidden");
        assert!(!store.contains(3));
    }

    #[test]
    fn spawn_rejects_trashed_parent() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        assert_eq!(store.move_to_trash_sparse(1, ts(2, 1)), Ok(None));
        assert_eq!(
            store.apply(CrdtOp::SpawnNode {
                ts: ts(3, 1),
                node: 2,
                parent: Some(1),
            }),
            ApplyOutcome::RejectedMissing
        );
    }

    #[test]
    fn move_to_trash_with_dangling_parent_evacuates_children_to_root() {
        // seed_node may leave parent == Some(missing); evacuate must not
        // partially apply then Err.
        let mut store = SceneStore::new();
        assert!(store.seed_node(10, Some(999))); // dangling parent
        assert!(store.seed_node(11, Some(10)));
        assert!(store.seed_node(12, Some(10)));
        let restore = store
            .move_to_trash_sparse(10, ts(5, 1))
            .expect("trash despite dangling parent");
        assert_eq!(restore, None);
        assert!(store.is_trashed(10));
        assert_eq!(store.parent(11), None);
        assert_eq!(store.parent(12), None);
    }

    #[test]
    fn move_to_trash_stale_ts_leaves_children_untouched() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 1, None);
        spawn(&mut store, 2, 2, Some(1));
        spawn(&mut store, 3, 3, Some(2));
        // ts=2 is stale vs node 2's parent_ts from spawn at lamport 2.
        assert_eq!(
            store.move_to_trash_sparse(2, ts(2, 1)),
            Err(ApplyOutcome::RejectedStale)
        );
        assert_eq!(store.parent(2), Some(1));
        assert_eq!(store.parent(3), Some(2));
        assert!(!store.is_trashed(2));
    }

    #[test]
    fn multiple_same_kind_components_independent_lww() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 10, None);
        // Attach two Light components to the same entity.
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(2, 1),
                component_id: 1001,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(3, 2),
                component_id: 1002,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );

        let lights: Vec<_> = store.entity_components(10).collect();
        assert_eq!(lights.len(), 2);
        assert_eq!(lights[0].id, 1001);
        assert_eq!(lights[1].id, 1002);

        // Independent property LWW on the same field_id (LIGHT_RANGE = 22).
        let range_key = alchemy_protocol::edit_field_id::LIGHT_RANGE;
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(4, 1),
                component_id: 1001,
                prop_key: range_key,
                value: PropValue::F32(12.0),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(4, 2),
                component_id: 1002,
                prop_key: range_key,
                value: PropValue::F32(25.0),
            }),
            ApplyOutcome::Applied
        );
        // Stale write to 1001 does not overwrite; 1002 is unaffected.
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(3, 9),
                component_id: 1001,
                prop_key: range_key,
                value: PropValue::F32(1.0),
            }),
            ApplyOutcome::RejectedStale
        );
        assert_eq!(
            store.component_property(1001, range_key),
            Some(&PropValue::F32(12.0))
        );
        assert_eq!(
            store.component_property(1002, range_key),
            Some(&PropValue::F32(25.0))
        );

        // Enabled toggle is also independent per component.
        assert_eq!(
            store.apply(CrdtOp::SetComponentEnabled {
                ts: ts(5, 1),
                component_id: 1001,
                enabled: false,
            }),
            ApplyOutcome::Applied
        );
        assert!(!store.component(1001).unwrap().enabled);
        assert!(store.component(1002).unwrap().enabled);
    }

    #[test]
    fn detach_tombstone_and_fresh_attach_never_resurrect_old_props() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 10, None);
        let range_key = alchemy_protocol::edit_field_id::LIGHT_RANGE;

        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(2, 1),
                component_id: 2001,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(10, 1),
                component_id: 2001,
                prop_key: range_key,
                value: PropValue::F32(99.0),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.apply(CrdtOp::DetachComponent {
                ts: ts(11, 1),
                component_id: 2001,
            }),
            ApplyOutcome::Applied
        );
        assert!(store.entity_components(10).next().is_none());
        assert!(store.component_property(2001, range_key).is_none());
        // Double Detach and re-Attach of the same detached ComponentId are rejected.
        assert_eq!(
            store.apply(CrdtOp::DetachComponent {
                ts: ts(12, 1),
                component_id: 2001,
            }),
            ApplyOutcome::RejectedMissing
        );
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(12, 1),
                component_id: 2001,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::RejectedInvalidId
        );
        // Detached component rejects further property writes.
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(12, 1),
                component_id: 2001,
                prop_key: range_key,
                value: PropValue::F32(5.0),
            }),
            ApplyOutcome::RejectedMissing
        );

        // Fresh Attach with a new ComponentId starts clean even with lower ts than old prop.
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(12, 1),
                component_id: 2002,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.component_property(2002, range_key), None);
        assert_eq!(
            store.apply(CrdtOp::SetComponentProperty {
                ts: ts(5, 1),
                component_id: 2002,
                prop_key: range_key,
                value: PropValue::F32(7.5),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(
            store.component_property(2002, range_key),
            Some(&PropValue::F32(7.5))
        );

        // GC reclaims only the detached tombstone.
        assert_eq!(store.gc_detached_components(), 1);
        assert!(store.component(2001).is_none());
        assert!(store.component(2002).is_some());
        assert_eq!(store.entity_component_ids(10), &[2002]);
    }

    #[test]
    fn node_trash_keeps_components_and_hard_remove_reclaims_them() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 10, None);
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(2, 1),
                component_id: 3001,
                owner: 10,
                kind: ComponentKind::Material,
            }),
            ApplyOutcome::Applied
        );

        // Logical delete (Trash) preserves components for Undo restore,
        // and blocks Detach / Enabled / Property writes while trashed.
        assert_eq!(store.move_to_trash_sparse(10, ts(3, 1)), Ok(None));
        assert!(store.is_trashed(10));
        assert!(store.component(3001).is_some());
        assert_eq!(store.entity_components(10).count(), 1);
        assert_eq!(
            store.apply(CrdtOp::DetachComponent {
                ts: ts(4, 1),
                component_id: 3001,
            }),
            ApplyOutcome::RejectedMissing
        );
        assert_eq!(
            store.apply(CrdtOp::SetComponentEnabled {
                ts: ts(4, 1),
                component_id: 3001,
                enabled: false,
            }),
            ApplyOutcome::RejectedMissing
        );

        // Hard remove reclaims all owned components.
        assert!(store.remove_node_sparse(10));
        assert!(store.component(3001).is_none());
        assert_eq!(store.component_count(), 0);
    }

    #[test]
    fn component_ops_reject_zero_id_and_missing_or_trashed_owner() {
        let mut store = SceneStore::new();
        spawn(&mut store, 1, 10, None);
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(2, 1),
                component_id: 0,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::RejectedInvalidId
        );
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(2, 1),
                component_id: 1,
                owner: 999,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::RejectedMissing
        );
        assert_eq!(store.move_to_trash_sparse(10, ts(3, 1)), Ok(None));
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(4, 1),
                component_id: 1,
                owner: 10,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::RejectedMissing
        );
    }

    #[test]
    fn summary_bits_survive_partial_detach_and_clear_on_last_detach_in_sim_arena() {
        use crate::sim_arena::{SimArena, COMP_LIGHT};

        let mut store = SceneStore::new();
        spawn(&mut store, 1, 2, None);
        let mut arena = SimArena::with_slots(8);
        arena.apply_patches(&store.drain_patches());
        assert_eq!(arena.attached_bits(2), 0);
        assert_eq!(arena.enabled_bits(2), 0);

        // Attach first Light -> 0 -> 1 emits SetAttachedBits + SetEnabledBits.
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(2, 1),
                component_id: 101,
                owner: 2,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        let p1 = store.drain_patches();
        assert_eq!(
            p1,
            vec![
                SimPatch::SetAttachedBits {
                    slot: 2,
                    add: COMP_LIGHT,
                    remove: 0,
                },
                SimPatch::SetEnabledBits {
                    slot: 2,
                    add: COMP_LIGHT,
                    remove: 0,
                },
            ]
        );
        arena.apply_patches(&p1);
        assert_eq!(arena.attached_bits(2), COMP_LIGHT);
        assert_eq!(arena.enabled_bits(2), COMP_LIGHT);

        // Attach second Light -> already 1 -> no redundant patch.
        assert_eq!(
            store.apply(CrdtOp::AttachComponent {
                ts: ts(3, 1),
                component_id: 102,
                owner: 2,
                kind: ComponentKind::Light,
            }),
            ApplyOutcome::Applied
        );
        assert!(store.drain_patches().is_empty());

        // Disable first Light -> second is still enabled -> enabled bit stays 1 (no patch).
        assert_eq!(
            store.apply(CrdtOp::SetComponentEnabled {
                ts: ts(4, 1),
                component_id: 101,
                enabled: false,
            }),
            ApplyOutcome::Applied
        );
        assert!(store.drain_patches().is_empty());
        assert_eq!(store.summary_enabled_bits(2), COMP_LIGHT);

        // Detach second (enabled) Light -> first is still attached (disabled) ->
        // attached bit stays 1, enabled bit drops 1 -> 0.
        assert_eq!(
            store.apply(CrdtOp::DetachComponent {
                ts: ts(5, 1),
                component_id: 102,
            }),
            ApplyOutcome::Applied
        );
        let p_mid = store.drain_patches();
        assert_eq!(
            p_mid,
            vec![SimPatch::SetEnabledBits {
                slot: 2,
                add: 0,
                remove: COMP_LIGHT,
            }]
        );
        arena.apply_patches(&p_mid);
        assert_eq!(arena.attached_bits(2), COMP_LIGHT);
        assert_eq!(arena.enabled_bits(2), 0);

        // Detach last Light -> attached bit drops 1 -> 0.
        assert_eq!(
            store.apply(CrdtOp::DetachComponent {
                ts: ts(6, 1),
                component_id: 101,
            }),
            ApplyOutcome::Applied
        );
        let p_end = store.drain_patches();
        assert_eq!(
            p_end,
            vec![SimPatch::SetAttachedBits {
                slot: 2,
                add: 0,
                remove: COMP_LIGHT,
            }]
        );
        arena.apply_patches(&p_end);
        assert_eq!(arena.attached_bits(2), 0);
        assert_eq!(arena.enabled_bits(2), 0);
    }

    #[test]
    fn s16_children_index_stays_consistent_across_spawn_move_trash_restore_remove() {
        let mut store = SceneStore::new();
        assert!(store.seed_node(1, None));
        assert!(store.seed_node(2, Some(1)));
        assert!(store.seed_node(3, Some(1)));
        assert!(store.seed_node(4, Some(2)));
        assert_eq!(store.root_entity_ids(), &[1]);
        assert_eq!(store.children_of(Some(1)), &[2, 3]);
        assert_eq!(store.children_of(Some(2)), &[4]);
        assert_eq!(store.subtree_entity_ids(1), vec![1, 2, 3, 4]);

        // Move 4 under 3
        assert_eq!(
            store.apply_sparse(CrdtOp::MoveNode {
                ts: ts(10, 1),
                node: 4,
                new_parent: Some(3),
            }),
            ApplyOutcome::Applied
        );
        assert_eq!(store.children_of(Some(2)), &[] as &[u32]);
        assert_eq!(store.children_of(Some(3)), &[4]);

        // Move 3 to trash -> child 4 evacuates to 1
        assert_eq!(store.move_to_trash_sparse(3, ts(20, 1)), Ok(Some(1)));
        assert_eq!(store.children_of(Some(1)), &[2, 4]);
        assert_eq!(store.children_of(Some(3)), &[] as &[u32]);
        assert_eq!(store.children_of(Some(TRASH_ENTITY_ID)), &[3]);

        // Restore 3 under 1
        assert_eq!(
            store.restore_from_trash_sparse(3, Some(1), ts(30, 1)),
            ApplyOutcome::Applied
        );
        assert_eq!(store.children_of(Some(1)), &[2, 3, 4]);
        assert_eq!(store.children_of(Some(TRASH_ENTITY_ID)), &[] as &[u32]);

        // Remove 1 -> children 2, 3, 4 become world roots
        assert!(store.remove_node_sparse(1));
        assert_eq!(store.root_entity_ids(), &[2, 3, 4]);
        assert_eq!(store.children_of(Some(1)), &[] as &[u32]);
    }

    #[test]
    fn s16_scale_5000_nodes_subtree_export_and_remove_within_budget() {
        let mut store = SceneStore::new();
        // 500 subtrees × 10 nodes each = 5,000 nodes
        let mut next_id = 1u32;
        let mut roots = Vec::with_capacity(500);
        for _ in 0..500 {
            let root = next_id;
            next_id += 1;
            roots.push(root);
            assert!(store.seed_node(root, None));
            let mut prev = root;
            for depth in 0..9 {
                let child = next_id;
                next_id += 1;
                let parent = if depth < 3 { root } else { prev };
                assert!(store.seed_node(child, Some(parent)));
                prev = child;
            }
        }
        assert_eq!(store.len(), 5_000);
        assert_eq!(store.root_entity_ids().len(), 500);

        let target_root = roots[250];
        let t0 = std::time::Instant::now();
        let sub = store.subtree_entity_ids(target_root);
        let prefab = crate::export_subtree_prefab(&store, target_root).expect("export subtree");
        let mut next_dup_eid = 6_000u32;
        let mut next_dup_cid = 100u64;
        let plan = crate::remap_subtree_prefab(
            &prefab,
            None,
            || {
                let id = next_dup_eid;
                next_dup_eid += 1;
                Some(id)
            },
            || {
                let id = next_dup_cid;
                next_dup_cid += 1;
                Some(id)
            },
            crate::ExternalRefPolicy::Keep,
            ts(100_000, 1),
        )
        .expect("remap subtree");
        let dup_applied = crate::apply_duplicate_plan_sparse(&mut store, &plan);
        assert!(dup_applied);
        let removed = store.remove_node_sparse(target_root);
        assert!(removed);
        let elapsed = t0.elapsed();

        assert_eq!(sub.len(), 10);
        assert_eq!(prefab.nodes.len(), 10);
        assert_eq!(store.len(), 5_009);
        // O(subtree) work on a 5,000-node store completes well within frame budget even in debug.
        assert!(
            elapsed < std::time::Duration::from_millis(200),
            "5,000-node subtree ops took {elapsed:?}"
        );
    }
}
