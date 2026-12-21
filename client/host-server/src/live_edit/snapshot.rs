//! Read-only sparse queries, component record persistence, Logic Ring 1 effect application,
//! RoomSnapshot / duplicate provenance export, and SimState restoration (S11 / S12 / S15).
//!
//! Guarantees: sparse queries and snapshots read directly from `SceneStore` (no second copy);
//! `restore_from_sim_state` re-aligns `tip_watch` and duplicate provenance.
//! Non-guarantees: CRDT edit admission or barrier rollback (see [`super::ops`] and [`super::mirrors`]).

use std::collections::HashSet;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{PropValue, TrashStore};

use super::LiveEditLedger;

impl LiveEditLedger {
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

    /// Apply one host-authoritative Ring 1 [`alchemy_shared_sim::LogicEffect`] originating from
    /// `source_entity_id` (`FormulaRoot` or legacy `Logic` owner entity; `0` fails closed as
    /// unrecorded non-privileged), gated by the same protection-lock, subtree ACL,
    /// `ContextRadialRoot` owner-only ACL, and SoftLease checks as human `EditProposal`s (S15 / s-940).
    pub fn apply_logic_ring1_effect(
        &mut self,
        effect: &alchemy_shared_sim::LogicEffect,
        source_entity_id: u32,
    ) -> Option<alchemy_protocol::EditOp> {
        use crate::edit::logic_ring1_target_allowed;
        use alchemy_protocol::{
            edit_field_id, edit_op::Op, encode_bool_u8, encode_color_rgba, encode_component_ref,
            encode_entity_ref, encode_f32, encode_f32x3, encode_flags, EditOp,
            EditSetComponentEnabled, EditSetField,
        };
        use alchemy_shared_sim::{LogicEffect, PropValue};

        let src = source_entity_id;
        match effect {
            LogicEffect::SetComponentEnabled {
                component_id,
                enabled,
            } => {
                let comp = self.store.component(*component_id)?;
                if !comp.attached
                    || !self.store.is_live(comp.owner)
                    || comp.enabled == *enabled
                    || !logic_ring1_target_allowed(self, src, comp.owner, Some(comp.kind), None)
                {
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
                let owner = comp.owner;
                if !comp.attached
                    || !self.store.is_live(owner)
                    || comp.property(*field_id) == Some(value)
                    || !logic_ring1_target_allowed(
                        self,
                        src,
                        owner,
                        Some(comp.kind),
                        Some(*field_id),
                    )
                {
                    return None;
                }
                let bytes = match value {
                    PropValue::Bool(b) => encode_bool_u8(*b).to_vec(),
                    PropValue::U32(u) => encode_flags(*u).to_vec(),
                    PropValue::F32(f) => encode_f32(*f).to_vec(),
                    PropValue::F32x3(v) => encode_f32x3(*v).to_vec(),
                    PropValue::F32x4(c) => encode_color_rgba(*c).to_vec(),
                    PropValue::EntityRef(id) => encode_entity_ref(*id).to_vec(),
                    PropValue::ComponentRef(id) => encode_component_ref(*id).to_vec(),
                    PropValue::Bytes(b) => b.clone(),
                    PropValue::Blake3(_) => return None,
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
                let fid = edit_field_id::NODE_ACTIVE;
                if !self.store.is_live(*entity_id)
                    || self.store.property(*entity_id, fid) == Some(&PropValue::Bool(*active))
                    || !logic_ring1_target_allowed(self, src, *entity_id, None, Some(fid))
                {
                    return None;
                }
                if self
                    .apply_set_field(*entity_id, fid, PropValue::Bool(*active))
                    .is_success()
                {
                    Some(EditOp {
                        op: Some(Op::SetField(EditSetField {
                            entity_id: *entity_id,
                            component_id: 0,
                            field_id: fid,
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

    /// Legacy cuboid half-extent (meters) stored on `entity_id`, or `0.0` if non-box (S12 / s-773).
    #[inline]
    pub fn half_extent_of(&self, entity_id: u32) -> f32 {
        alchemy_shared_sim::legacy_compat::legacy_node_half_extent(&self.store, entity_id)
            .unwrap_or(0.0)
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
        self.logic_authors.clear();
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
}
