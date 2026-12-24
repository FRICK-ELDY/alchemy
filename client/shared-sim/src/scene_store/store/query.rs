//! Read-only queries, indices, and summary-bit projections on [`SceneStore`].

use super::super::registry::ComponentKind;
use super::super::trash::is_trash_entity_id;
use super::super::{ComponentId, EntityId, PropValue, SimPatch};
use super::state::{ComponentRecord, SceneStore};

impl SceneStore {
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

    /// Monotonic counter bumped only on mutations that can affect `ShaderRoot` / `ShaderNode`
    /// graphs so steady-state frames skip redundant Shader IR re-extraction (s-1047).
    #[inline]
    pub fn shader_mutation_rev(&self) -> u64 {
        self.shader_mutation_rev
    }

    /// Parent of `entity_id` (`None` if missing or world-rooted).
    ///
    /// Trashed nodes report [`super::super::TRASH_ENTITY_ID`] as parent.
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

    /// True when `entity_id` has an attached [`ComponentKind::ContextRadialRoot`] marker (s-888).
    ///
    /// Matches regardless of `enabled` so disabling the marker cannot bypass owner-only ACL.
    #[inline]
    pub fn has_context_radial_root(&self, entity_id: EntityId) -> bool {
        self.entity_components(entity_id)
            .any(|c| c.kind == ComponentKind::ContextRadialRoot)
    }

    /// Walk ancestors from `entity_id` up to `MAX_PARENT_HOPS` (64) to determine whether
    /// `entity_id` lives inside a shared `ContextRadialRoot` subtree (s-888).
    ///
    /// - `Ok(None)`: not inside any `ContextRadialRoot` subtree.
    /// - `Ok(Some(owner_sub))`: inside a `ContextRadialRoot` subtree owned by `owner_sub`.
    /// - `Err(_)`: ancestor cycle/overflow, or `ContextRadialRoot` lacks a valid non-empty
    ///   `EDIT_SCOPE_OWNER_SUB` (fail-closed).
    pub fn effective_context_radial_owner(
        &self,
        entity_id: EntityId,
    ) -> Result<Option<&str>, &'static str> {
        const MAX_PARENT_HOPS: usize = 64;
        let mut cur = Some(entity_id);
        for _ in 0..=MAX_PARENT_HOPS {
            let Some(eid) = cur else {
                return Ok(None);
            };
            if self.has_context_radial_root(eid) {
                return match self.effective_edit_scope_owner(eid)? {
                    Some(owner) => Ok(Some(owner)),
                    None => Err("ContextRadialRoot missing EDIT_SCOPE_OWNER_SUB"),
                };
            }
            cur = self.parent(eid).filter(|&p| !is_trash_entity_id(p));
        }
        Err("parent hop limit exceeded")
    }

    /// Live `ContextRadialRoot` entity IDs owned by `owner_sub`, in deterministic ascending order (s-888).
    pub fn context_radial_roots_for_owner(&self, owner_sub: &str) -> Vec<EntityId> {
        if owner_sub.is_empty() {
            return Vec::new();
        }
        let mut roots: Vec<EntityId> = self
            .components_of_kind(ComponentKind::ContextRadialRoot)
            .filter_map(|comp| {
                if !self.is_live(comp.owner) {
                    return None;
                }
                match self.effective_edit_scope_owner(comp.owner) {
                    Ok(Some(owner)) if owner == owner_sub => Some(comp.owner),
                    _ => None,
                }
            })
            .collect();
        roots.sort_unstable();
        roots.dedup();
        roots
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

    /// Current LWW value for `(entity_id, prop_key)`, if any.
    pub fn property(&self, entity_id: EntityId, prop_key: u32) -> Option<&PropValue> {
        self.nodes
            .get(entity_id)
            .and_then(|n| n.props.get(&prop_key).map(|p| &p.value))
    }

    /// Legacy compatibility alias for [`super::super::legacy_compat::legacy_node_half_extent`] (S12 / s-773).
    ///
    /// Prefer calling [`super::super::legacy_compat::legacy_node_half_extent`] directly from
    /// compatibility-boundary code so mainline callers do not depend on legacy node shape fields.
    pub fn node_half_extent(&self, entity_id: EntityId) -> Option<f32> {
        super::super::legacy_compat::legacy_node_half_extent(self, entity_id)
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
    /// s-773). Legacy `SCENE_FLAG_GRABBABLE` interpretation lives in [`super::super::legacy_compat`].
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

    /// Pending dense patches (not yet drained for Arena Step 0).
    #[inline]
    pub fn pending_patches(&self) -> &[SimPatch] {
        &self.patches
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
}
