//! Manifest / Snapshot / SceneStore render-definition projection and edit mirroring.
//!
//! Guarantees: atomic `box_defs -> scene_meshes` lock order, monotonic snapshot watermark gating
//! (`last_edit_scene_rev -> last_op_chain_hash`), and non-destructive Manifest seeding into
//! `scene_store`.
//! Non-guarantees: mesh HTTP remount downloads (`remount`) or GPU upload (`gpu::frame_sync`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::scene::mesh_gpu::project_render_defs_from_scene_store;
use crate::scene::pose_uniforms::BoxDefs;

use super::state::SharedState;

impl SharedState {
    /// Atomically replace `scene_store` and advance `(last_edit_scene_rev, last_op_chain_hash)`
    /// from a verified Snapshot only when `snap_scene_rev` is not behind the live watermark (S16).
    ///
    /// Lock order: `last_edit_scene_rev` → `last_op_chain_hash` (with `scene_store` publish inside
    /// the same critical section). Returns `true` when `scene_store` was updated and callers should
    /// refresh render defs (`sync_render_defs_from_scene_store`).
    pub fn apply_snapshot_scene_and_watermark(
        &self,
        snap_scene_rev: u64,
        room_snap: Option<&alchemy_shared_sim::RoomSnapshot>,
    ) -> bool {
        let Ok(mut rev_slot) = self.last_edit_scene_rev.lock() else {
            return false;
        };
        let Ok(mut hash_slot) = self.last_op_chain_hash.lock() else {
            return false;
        };
        let is_fresh = match (*rev_slot, snap_scene_rev) {
            (Some(prev), rev) if rev > 0 && rev < prev => false,
            (Some(_), 0) => false,
            _ => true,
        };
        if !is_fresh {
            return false;
        }
        let mut updated_scene = false;
        if let Some(snap) = room_snap {
            self.scene_store.replace_from_room_snapshot(snap);
            updated_scene = true;
            if snap_scene_rev != 0 {
                *rev_slot = Some(snap_scene_rev);
            }
            *hash_slot = snap.op_chain_hash;
        } else if snap_scene_rev != 0 && rev_slot.is_none() {
            // Legacy snapshot without embedded RoomSnapshot: seed watermark only on cold join.
            *rev_slot = Some(snap_scene_rev);
        }
        updated_scene
    }

    pub fn mesh_entity_id(&self) -> u32 {
        self.mesh_entity_id.load(Ordering::Relaxed)
    }

    pub fn apply_manifest_defs(
        &self,
        grabbable: HashSet<u32>,
        half_extents: HashMap<u32, f32>,
        mesh_id: u32,
    ) {
        if let Ok(mut slot) = self.box_defs.lock() {
            *slot = Arc::new(BoxDefs {
                grabbable,
                half_extents,
                draw_shapes: HashMap::new(),
                grab_half_extents: HashMap::new(),
                grab_hit_obbs: HashMap::new(),
                static_meshes: HashMap::new(),
                planar_mirrors: HashMap::new(),
            });
        }
        self.mesh_entity_id.store(mesh_id, Ordering::Relaxed);
    }

    /// Non-destructively seed newly seen Manifest entries into [`Self::scene_store`] (S2).
    ///
    /// Existing live nodes (and any live-edited sparse properties / components /
    /// `pending_edits`) are preserved across same-generation Manifest refreshes;
    /// full resets happen only in [`Self::reset_scene_store_mirror`] on room leave
    /// or host generation change.
    pub fn seed_scene_store_from_manifest(&self, entries: &[alchemy_protocol::SceneEntry]) {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{
            lookup_field_spec, scene_entry_color_rgba, CrdtOp, OpTimestamp, PropValue,
        };

        // Fast-path: skip cloning the entire SceneStore when all entries are already seeded.
        let current = self.scene_store.load();
        if entries.iter().all(|e| current.contains(e.entity_id)) {
            return;
        }
        drop(current);

        let blake3_spec = lookup_field_spec(edit_field_id::BLAKE3);
        self.scene_store.update_if_changed(|store| {
            let mut changed = false;
            for e in entries {
                if store.contains(e.entity_id) {
                    continue;
                }
                let parent = (e.parent_entity_id != 0).then_some(e.parent_entity_id);
                if !store.seed_node(e.entity_id, parent) {
                    continue;
                }
                changed = true;
                let ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
                let _ = store.apply_sparse(CrdtOp::SetProperty {
                    ts,
                    node: e.entity_id,
                    prop_key: edit_field_id::FLAGS,
                    value: PropValue::U32(e.flags),
                });
                let _ = store.apply_sparse(CrdtOp::SetProperty {
                    ts,
                    node: e.entity_id,
                    prop_key: edit_field_id::COLOR_RGBA,
                    value: PropValue::F32x4(scene_entry_color_rgba(e).into()),
                });
                if let Some(value) =
                    blake3_spec.and_then(|spec| spec.decode_and_validate(e.blake3.as_bytes()))
                {
                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                        ts,
                        node: e.entity_id,
                        prop_key: edit_field_id::BLAKE3,
                        value,
                    });
                }
                if let Some((prop_key, value)) =
                    alchemy_shared_sim::legacy_compat::legacy_half_extent_prop(e.half_extent)
                {
                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                        ts,
                        node: e.entity_id,
                        prop_key,
                        value,
                    });
                }
            }
            changed
        });
    }

    /// Atomically apply Manifest fallback definitions merged with the live `SceneStore`
    /// projection so same-generation Manifest refreshes never flicker unsaved duplicates
    /// or transiently revive trashed entities (S12).
    pub fn apply_manifest_and_sync_render_defs(
        &self,
        grabbable: HashSet<u32>,
        half_extents: HashMap<u32, f32>,
        scene_meshes: Vec<(u32, String)>,
        mesh_id: u32,
    ) {
        let mut next_defs = BoxDefs {
            grabbable,
            half_extents,
            draw_shapes: HashMap::new(),
            grab_half_extents: HashMap::new(),
            grab_hit_obbs: HashMap::new(),
            static_meshes: HashMap::new(),
            planar_mirrors: HashMap::new(),
        };
        let mut next_meshes = scene_meshes;
        let store = self.scene_store.load();
        {
            // Lock order: `box_defs` -> `scene_meshes` (consistent with `sync_render_defs_from_scene_store`).
            let (Ok(mut box_slot), Ok(mut mesh_slot)) =
                (self.box_defs.lock(), self.scene_meshes.lock())
            else {
                return;
            };
            let first_mesh =
                project_render_defs_from_scene_store(&store, &mut next_defs, &mut next_meshes);
            let next_mesh_id = if next_meshes.iter().any(|(id, _)| *id == mesh_id) {
                mesh_id
            } else {
                first_mesh.unwrap_or(0)
            };
            *box_slot = Arc::new(next_defs);
            *mesh_slot = next_meshes;
            self.mesh_entity_id.store(next_mesh_id, Ordering::Relaxed);
        }
        self.enqueue_static_mesh_remounts_from_store(&store);
        self.enqueue_texture_2d_fetches_from_store(&store);
    }

    /// Project sparse `SceneStore` shape / mesh / grab definitions into `box_defs` and
    /// `scene_meshes` atomically so Late Join (`RoomSnapshot`) and live `EditCommit`
    /// preserve unsaved duplicates and drop trashed or recycled entities (S12 / s-814).
    pub fn sync_render_defs_from_scene_store(&self) {
        let store = self.scene_store.load();
        {
            // Lock order: `box_defs` -> `scene_meshes` (serialized across manifest/frame/edit threads).
            let (Ok(mut box_slot), Ok(mut mesh_slot)) =
                (self.box_defs.lock(), self.scene_meshes.lock())
            else {
                return;
            };
            let mut next_defs = (**box_slot).clone();
            let mut next_meshes = mesh_slot.clone();
            let first_mesh =
                project_render_defs_from_scene_store(&store, &mut next_defs, &mut next_meshes);
            let cur_mid = self.mesh_entity_id.load(Ordering::Relaxed);
            let next_mesh_id = if cur_mid != 0 && next_meshes.iter().any(|(id, _)| *id == cur_mid) {
                cur_mid
            } else {
                first_mesh.unwrap_or(0)
            };
            *box_slot = Arc::new(next_defs);
            *mesh_slot = next_meshes;
            self.mesh_entity_id.store(next_mesh_id, Ordering::Relaxed);
        }
        self.enqueue_static_mesh_remounts_from_store(&store);
        self.enqueue_texture_2d_fetches_from_store(&store);
    }

    /// Clear [`Self::scene_store`], [`Self::pending_edits`], and [`Self::undo_stack`] on room leave or host generation switch.
    pub fn reset_scene_store_mirror(&self) {
        self.scene_store
            .publish(alchemy_shared_sim::SceneStore::new());
        if let Ok(mut pending) = self.pending_edits.lock() {
            pending.clear();
        }
        if let Ok(mut undo) = self.undo_stack.lock() {
            undo.clear();
        }
        if let Ok(mut status) = self.undo_status.lock() {
            *status = None;
        }
        if let Ok(mut reqs) = self.undo_requests.lock() {
            reqs.clear();
        }
        if let Ok(mut reqs) = self.duplicate_requests.lock() {
            reqs.clear();
        }
        if let Ok(mut cmds) = self.spatial_lens_commands.lock() {
            cmds.clear();
        }
        if let Ok(mut commits) = self.xr_formula_apply_commits.lock() {
            commits.clear();
        }
        if let Ok(mut results) = self.xr_text_apply_publish_results.lock() {
            results.clear();
        }
        if let Ok(mut cmds) = self.context_radial_commands.lock() {
            cmds.clear();
        }
        if let Ok(mut ov) = self.volatile_visual_overrides.lock() {
            ov.clear();
        }
        if let Ok(mut ops) = self.pending_light_attach_ops.lock() {
            ops.clear();
        }
        if let Ok(mut ops) = self.pending_procedural_box_macro_ops.lock() {
            ops.clear();
        }
        if let Ok(mut ops) = self.pending_parent_create_ops.lock() {
            ops.clear();
        }
        if let Ok(mut ops) = self.pending_parent_reparent_ops.lock() {
            ops.clear();
        }
        if let Ok(mut sel) = self.pending_hierarchy_select.lock() {
            *sel = None;
        }
        self.avatar_wear.clear_room_state();
    }

    /// Replace scene mesh list used by Inventory put-back (x006e).
    pub fn set_scene_meshes(&self, meshes: Vec<(u32, String)>) {
        if let Ok(mut slot) = self.scene_meshes.lock() {
            *slot = meshes;
        }
    }

    /// Snapshot of Manifest mesh entries `(entity_id, blake3)`.
    pub fn scene_meshes(&self) -> Vec<(u32, String)> {
        self.scene_meshes
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Mirror duplicated entity render definitions (`box_defs` / `scene_meshes`) from
    /// an accepted `EditDuplicate` remap table so new clones render and grab immediately (S11).
    pub fn mirror_duplicate_render_defs(&self, entity_map: &[(u32, u32)]) {
        if entity_map.is_empty() {
            return;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            let mut next = (**slot).clone();
            let mut changed = false;
            for &(old_id, new_id) in entity_map {
                if old_id == 0 || new_id == 0 {
                    continue;
                }
                if let Some(&he) = next.half_extents.get(&old_id) {
                    next.half_extents.insert(new_id, he);
                    changed = true;
                }
                if let Some(&shape) = next.draw_shapes.get(&old_id) {
                    next.draw_shapes.insert(new_id, shape);
                    changed = true;
                } else if next.draw_shapes.remove(&new_id).is_some() {
                    changed = true;
                }
                if let Some(&he) = next.grab_half_extents.get(&old_id) {
                    next.grab_half_extents.insert(new_id, he);
                    changed = true;
                }
                if let Some(&obb) = next.grab_hit_obbs.get(&old_id) {
                    next.grab_hit_obbs.insert(new_id, obb);
                    changed = true;
                } else if next.grab_hit_obbs.remove(&new_id).is_some() {
                    changed = true;
                }
                if next.grabbable.contains(&old_id) {
                    next.grabbable.insert(new_id);
                    changed = true;
                }
                if let Some(hex) = next.static_meshes.get(&old_id).cloned() {
                    next.static_meshes.insert(new_id, hex);
                    changed = true;
                } else if next.static_meshes.remove(&new_id).is_some() {
                    changed = true;
                }
            }
            if changed {
                *slot = Arc::new(next);
            }
        }
        if let Ok(mut meshes) = self.scene_meshes.lock() {
            let mut to_add: Vec<(u32, String)> = Vec::new();
            for &(old_id, new_id) in entity_map {
                if old_id == 0
                    || new_id == 0
                    || meshes.iter().any(|(id, _)| *id == new_id)
                    || to_add.iter().any(|(id, _)| *id == new_id)
                {
                    continue;
                }
                if let Some((_, blake3)) = meshes.iter().find(|(id, _)| *id == old_id) {
                    to_add.push((new_id, blake3.clone()));
                }
            }
            meshes.extend(to_add);
        }
    }

    /// Mirror render definitions (`box_defs`) for an accepted `EditCreateNode` (S13).
    pub fn mirror_created_node_render_def(&self, entity_id: u32, half_extent: f32, flags: u32) {
        if entity_id == 0 || !(half_extent.is_finite() && half_extent > 0.0) {
            return;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            let mut next = (**slot).clone();
            next.half_extents.insert(entity_id, half_extent);
            next.draw_shapes.remove(&entity_id);
            if alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(flags) {
                next.grabbable.insert(entity_id);
            }
            *slot = Arc::new(next);
        }
    }

    /// Mirror render definitions (`box_defs` / `scene_meshes`) for an accepted `EditSpawnPrefab` (S13).
    pub fn mirror_spawn_prefab_render_defs(&self, p: &alchemy_protocol::EditSpawnPrefab) {
        let remap: HashMap<u32, u32> = p
            .entity_remap
            .iter()
            .map(|m| (m.old_entity_id, m.new_entity_id))
            .collect();
        if remap.is_empty() {
            return;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            let mut next = (**slot).clone();
            let mut changed = false;
            for n in &p.nodes {
                let Some(&new_id) = remap.get(&n.local_entity_id) else {
                    continue;
                };
                if new_id == 0 || !n.blake3.is_empty() {
                    continue;
                }
                let (he, is_grabbable) =
                    alchemy_shared_sim::legacy_compat::legacy_spawn_prefab_half_extent_and_grabbable(
                        &n.props,
                    );
                if he > 0.0 {
                    next.half_extents.insert(new_id, he);
                    next.draw_shapes.remove(&new_id);
                    if is_grabbable {
                        next.grabbable.insert(new_id);
                    }
                    changed = true;
                }
            }
            if changed {
                *slot = Arc::new(next);
            }
        }
        if let Ok(mut meshes) = self.scene_meshes.lock() {
            for n in &p.nodes {
                if n.blake3.len() != 64 {
                    continue;
                }
                let Some(&new_id) = remap.get(&n.local_entity_id) else {
                    continue;
                };
                if new_id != 0 && !meshes.iter().any(|(id, _)| *id == new_id) {
                    meshes.push((new_id, n.blake3.to_ascii_lowercase()));
                }
            }
        }
    }
}
