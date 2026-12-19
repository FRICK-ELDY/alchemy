//! Epoch / Arena sim path: construction, `step_dt`, FrameBridge barrier, hierarchy, ground / sanitize / frame delta.
//!
//! # Sheet sync × SimPatch（S26 / P2-3）
//!
//! Publish 経路では同一 Work 面へ **2 本の書き込み**が並走する。実行順と競合は下表が正本
//! （[`PhysicsWorld::step_dt`] 内・Carry-Over 直後）。引退条件は roadmap
//! `scene_store_sim_arena.md` §9。
//!
//! | 段階 | 書き手 | 対象列 | 同一列競合時 |
//! |:---|:---|:---|:---|
//! | 1 | `SimArena::carry_over` | dirty 窓の pos/rot/state_bits | 前 Published → Work の種 |
//! | 2 | `sync_dirty_sheet_to_arena_work` | dirty EpochSheet 行の pos/rot | Sheet（f64→f32）が Work を上書き |
//! | 3 | `pending_sim_patches` → `SimArena::apply_patches` | remapped `SimPatch` | **SimPatch が勝ち**（Sheet sync を上書き）。`SetLocalTransform.teleport` は sticky OR（`false` は消さない） |
//! | 4 | `pending_teleport_rows` / enabled rising | TELEPORT ビット | `write_teleport(..., true)` の再主張のみ |
//!
//! 保証: 未マップ / 高 wire ID の `SimPatch` は [`PhysicsWorld::apply_sim_patches`] で
//! fail-closed スキップ（Arena をリサイズしない）。Idle（`moved==false` かつ
//! pending 空）は Carry/Sync/Patch/Rotate を丸ごとスキップする。
//! 非保証: Facade の `apply_sparse` が SimPatch を積むこと（構造編集は FrameBridge
//! 密経路のまま）。`drain_sim_patches` 結線は S26 済み。

use super::*;

pub(super) fn parse_blake3_hex32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in hex.as_bytes().chunks(2).enumerate() {
        let hi = from_hex_nibble(chunk[0])?;
        let lo = from_hex_nibble(chunk[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

pub(super) fn from_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Pre-patch snapshot of `asset_atoms` for live `SetAssetAtom` (only patch kind live queues).
pub(super) fn backup_live_asset_atoms(
    sheet: &EpochSheet,
    patches: &[PendingPatch],
) -> Vec<(u32, [u8; 32])> {
    let mut out = Vec::new();
    for patch in patches {
        if let PendingPatch::SetAssetAtom { row_id, .. } = *patch {
            let idx = row_id as usize;
            if idx < sheet.asset_atoms.len() {
                out.push((row_id, sheet.asset_atoms[idx]));
            }
        }
    }
    out
}

pub(super) fn restore_live_asset_atoms(
    sheet: &mut EpochSheet,
    backup: &[(u32, [u8; 32])],
    epoch_before: u64,
) {
    for &(row_id, atom) in backup {
        let idx = row_id as usize;
        if idx < sheet.asset_atoms.len() {
            sheet.asset_atoms[idx] = atom;
        }
        sheet.clear_dirty_row(row_id);
    }
    // `apply_patches` bumps epoch even when some patches Err — rewind with the atoms.
    sheet.epoch_id = epoch_before;
}

pub(super) fn entry_quat_xyzw(entry: &SceneEntry) -> [f32; 4] {
    let [qx, qy, qz, qw] = scene_entry_quat_xyzw(entry);
    [qx as f32, qy as f32, qz as f32, qw as f32]
}

/// Bake FlatTopology from SceneEntry.parent_entity_id (x00b8 creative boot).
pub(super) fn seed_topo_from_scene_parents(
    entity_rows: &HashMap<u32, NodeHandle>,
    entries: &[SceneEntry],
    sheet_len: usize,
) -> FlatTopology {
    if sheet_len == 0 {
        return FlatTopology::default();
    }
    let mut parents = vec![u32::MAX; sheet_len];
    for entry in entries {
        let Some(child) = entity_rows.get(&entry.entity_id) else {
            continue;
        };
        let idx = child.row_id as usize;
        if idx >= parents.len() {
            continue;
        }
        parents[idx] = if entry.parent_entity_id == 0 {
            u32::MAX
        } else if let Some(parent) = entity_rows.get(&entry.parent_entity_id) {
            parent.row_id
        } else {
            u32::MAX
        };
    }
    match FlatTopology::from_parents(parents) {
        Ok(topo) => topo,
        Err(err) => {
            log::warn!("scene parent topo bake failed: {err:?}; using flat roots");
            FlatTopology::flat_roots(sheet_len)
        }
    }
}

pub(super) fn entry_scale_f32(entry: &SceneEntry) -> [f32; 3] {
    let [sx, sy, sz] = scene_entry_scale(entry);
    [sx as f32, sy as f32, sz as f32]
}

pub(super) fn boxed_zero_entity_of() -> Box<[u32; ENTITIES_PER_PAGE]> {
    vec![0u32; ENTITIES_PER_PAGE]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!("len == ENTITIES_PER_PAGE"))
}

pub(super) fn xf_at(
    pos: [f64; 3],
    rot: [f32; 4],
    scale: [f32; 3],
    inv_mass: f64,
) -> WorldTransformf64 {
    WorldTransformf64 {
        position: pos,
        inv_mass,
        rotation: rot,
        scale,
        frame_delta_xyz: [0.0, 0.0, 0.0],
        flags: 0,
        _pad0: 0,
        _pad1: [0; 4],
    }
}

pub(super) fn support_half_y(shape: &ColliderShape) -> f64 {
    match shape.shape_type {
        ColliderShape::SPHERE => shape.extents[0] as f64,
        ColliderShape::CAPSULE => (shape.extents[0] + shape.extents[1]) as f64,
        ColliderShape::BOX => shape.extents[1] as f64,
        _ => shape.extents[0] as f64,
    }
}

pub(super) fn alloc_dynamic_sphere(
    world: &mut XpbdWorld,
    pos: [f64; 3],
    rot: [f32; 4],
    scale: [f32; 3],
    entity_id: u32,
    radius: f32,
    mesh: bool,
) -> NodeHandle {
    let handle = world.curr.alloc_row();
    let xf = xf_at(pos, rot, scale, 1.0);
    let _ = world.curr.set_transform(handle.row_id, xf);
    world.curr.colliders[handle.row_id as usize] = ColliderShape {
        shape_type: ColliderShape::SPHERE,
        extents: [radius, 0.0, 0.0],
    };
    let mut mask = ReadinessMask(
        ReadinessMask::ALLOCATED
            | ReadinessMask::TRANSFORM
            | ReadinessMask::COLLIDER
            | ReadinessMask::DYNAMIC,
    );
    if mesh {
        mask = mask.with_bits(ReadinessMask::MESH);
    }
    world.curr.readiness[handle.row_id as usize] = mask;
    world.curr.owner_scope[handle.row_id as usize] = entity_id;
    handle
}

pub(super) fn user_root_slot_of(entity_id: u32) -> Option<usize> {
    if entity_id >= USER_ROOT_ENTITY_FIRST
        && entity_id < USER_ROOT_ENTITY_FIRST + USER_ROOT_SLOTS_MAX as u32
    {
        Some((entity_id - USER_ROOT_ENTITY_FIRST) as usize)
    } else {
        None
    }
}

impl PhysicsWorld {
    /// Build physics from world-authored Manifest entries (x0027 / x004d / x0093).
    /// Uses [`SimBackendKind::EpochXpbd`] (tests / callers that do not select a backend).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_entries(entries: &[SceneEntry], loco_mode: LocoMode, move_speed: f32) -> Self {
        Self::from_entries_with_backend(entries, loco_mode, move_speed, SimBackendKind::EpochXpbd)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    /// Like [`Self::from_entries`], with explicit [`SimBackendKind`] (x00ad).
    ///
    /// Failures (capacity / invalid Manifest roots) are `Err` — same class as bad
    /// `ALCHEMY_SIM_BACKEND` (startup failure, not silent fallback).
    pub fn from_entries_with_backend(
        entries: &[SceneEntry],
        loco_mode: LocoMode,
        move_speed: f32,
        backend: SimBackendKind,
    ) -> Result<Self, String> {
        let slots = user_root_slots_from_entries(entries).map_err(|e| e.to_string())?;

        let mut colors = HashMap::new();
        let mut scene_flags: HashMap<u32, u32> = HashMap::new();
        let mut scales: HashMap<u32, [f32; 3]> = HashMap::new();
        let mut boxes = CuboidBoxes::empty();
        let mut meshes: Vec<u32> = Vec::new();
        let mut empty_nodes: HashSet<u32> = HashSet::new();
        let mut user_root_spawns = [(0.0_f32, 1.6_f32, 6.0_f32); USER_ROOT_SLOTS_MAX];
        let mut user_root_quats = [[0.0_f32, 0.0, 0.0, 1.0]; USER_ROOT_SLOTS_MAX];
        let mut roots_seen = [false; USER_ROOT_SLOTS_MAX];

        let mut world = XpbdWorld::new(entries.len() + 8);
        world.gravity = [0.0, DEMO_GRAVITY_Y, 0.0];
        world.substeps = 4;
        let mut entity_rows = HashMap::new();

        for entry in entries {
            colors.insert(entry.entity_id, scene_entry_color_rgba(entry));
            scene_flags.insert(entry.entity_id, entry.flags);
            scales.insert(entry.entity_id, entry_scale_f32(entry));
            let rot = entry_quat_xyzw(entry);
            let scale = entry_scale_f32(entry);
            let pos = [entry.x, entry.y, entry.z];

            match classify_scene_entry(entry) {
                EntityKind::UserRoot => {
                    let slot = (entry.entity_id - USER_ROOT_ENTITY_FIRST) as usize;
                    if slot < slots {
                        user_root_spawns[slot] = (entry.x as f32, entry.y as f32, entry.z as f32);
                        user_root_quats[slot] = rot;
                        roots_seen[slot] = true;
                    }
                }
                EntityKind::Mesh => {
                    if entry.half_extent > 0.0 {
                        log::warn!(
                            "scene entry {} has blake3 + half_extent; mesh wins (box ignored)",
                            entry.entity_id
                        );
                    }
                    if entry.entity_id == 0
                        || meshes.contains(&entry.entity_id)
                        || entity_rows.contains_key(&entry.entity_id)
                    {
                        log::warn!(
                            "duplicate/zero mesh entity_id {}; skipping collider",
                            entry.entity_id
                        );
                        continue;
                    }
                    let handle = alloc_dynamic_sphere(
                        &mut world,
                        pos,
                        rot,
                        scale,
                        entry.entity_id,
                        PHYS_BALL_RADIUS,
                        true,
                    );
                    entity_rows.insert(entry.entity_id, handle);
                    meshes.push(entry.entity_id);
                }
                EntityKind::Box => {
                    if entry.entity_id == 0 || entity_rows.contains_key(&entry.entity_id) {
                        log::warn!(
                            "duplicate/zero box entity_id {}; skipping collider",
                            entry.entity_id
                        );
                        continue;
                    }
                    let he = entry.half_extent;
                    let can_grab = alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(
                        entry.flags,
                    );
                    let handle = world.curr.alloc_row();
                    let inv_mass = if can_grab { 1.0 } else { 0.0 };
                    let xf = xf_at(pos, rot, scale, inv_mass);
                    let _ = world.curr.set_transform(handle.row_id, xf);
                    world.curr.colliders[handle.row_id as usize] = ColliderShape {
                        shape_type: ColliderShape::BOX,
                        extents: [he, he, he],
                    };
                    let mut mask = ReadinessMask(
                        ReadinessMask::ALLOCATED
                            | ReadinessMask::TRANSFORM
                            | ReadinessMask::COLLIDER,
                    );
                    if can_grab {
                        mask = mask.with_bits(ReadinessMask::DYNAMIC);
                    }
                    world.curr.readiness[handle.row_id as usize] = mask;
                    world.curr.owner_scope[handle.row_id as usize] = entry.entity_id;
                    entity_rows.insert(entry.entity_id, handle);
                    boxes.entity_ids.push(entry.entity_id);
                    boxes.grabbable.push(can_grab);
                    boxes.half_extents.push(he);
                }
                EntityKind::Ignored => {
                    // Component-authored / empty transform nodes (no legacy `blake3` or
                    // `half_extent`; e.g. DemoScene procedural boxes in s-808 or saved
                    // component entities) allocate a transform-only row so
                    // `sync_procedural_box_projection` can promote them on boot.
                    if entry.entity_id != 0 && !entity_rows.contains_key(&entry.entity_id) {
                        let handle = world.curr.alloc_row();
                        let xf = xf_at(pos, rot, scale, 0.0);
                        let _ = world.curr.set_transform(handle.row_id, xf);
                        world.curr.colliders[handle.row_id as usize] = ColliderShape::default();
                        world.curr.readiness[handle.row_id as usize] =
                            ReadinessMask(ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM);
                        world.curr.owner_scope[handle.row_id as usize] = entry.entity_id;
                        entity_rows.insert(entry.entity_id, handle);
                        empty_nodes.insert(entry.entity_id);
                    }
                }
            }
        }

        let mut user_root_rows = [None; USER_ROOT_SLOTS_MAX];
        for slot in 0..slots {
            let (ux, uy, uz) = user_root_spawns[slot];
            let rot = user_root_quats[slot];
            let id = USER_ROOT_ENTITY_FIRST + slot as u32;
            let handle = world.curr.alloc_row();
            let scale = scales.get(&id).copied().unwrap_or([1.0, 1.0, 1.0]);
            let xf = xf_at([ux as f64, uy as f64, uz as f64], rot, scale, 0.0);
            let _ = world.curr.set_transform(handle.row_id, xf);
            world.curr.colliders[handle.row_id as usize] = ColliderShape {
                shape_type: ColliderShape::SPHERE,
                extents: [USER_ROOT_SENSOR_RADIUS, 0.0, 0.0],
            };
            world.curr.readiness[handle.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
            );
            world.curr.owner_scope[handle.row_id as usize] = id;
            entity_rows.insert(id, handle);
            user_root_rows[slot] = Some(handle);
            scales.entry(id).or_insert([1.0, 1.0, 1.0]);
            if !roots_seen[slot] {
                colors.insert(id, user_root_color(slot));
            }
        }

        xpbd::sync_prev_capacity(&mut world);
        world.prev = world.curr.clone();
        // Mesh rows start at rest (frame_delta = 0). A leftover demo kick of
        // ≈(0.10, 0, 0.05) m/s caused perpetual slide on the frictionless floor (#404).

        let speed = if move_speed > 0.0 {
            move_speed
        } else {
            DEFAULT_MOVE_SPEED
        };

        let snapshots = EpochSnapshotPair::new(world.prev.clone(), world.curr.clone());
        let scene_bounds = SceneBounds::default();
        let mvcc = match backend {
            SimBackendKind::EpochXpbd => None,
            SimBackendKind::MvccXpbd => {
                if world.curr.len() > ENTITIES_PER_PAGE {
                    return Err(format!(
                        "mvcc_xpbd requires sheet len ≤ {ENTITIES_PER_PAGE}, got {}",
                        world.curr.len()
                    ));
                }
                let mut adapter = PageXpbdAdapter::new(scene_bounds);
                adapter.set_gravity(world.gravity);
                adapter.set_substeps(world.substeps);
                // Page / entity_of allocated first so `Box::new(HostMvccState { … })`
                // does not also keep a by-value ~79KiB page in that temporary.
                let page = HotPhysicsPage::zeroed_boxed();
                let entity_of = boxed_zero_entity_of();
                Some(Box::new(HostMvccState {
                    adapter,
                    page,
                    // Single live page: capacity 1 (not snapshot cap 64).
                    wire_dirty: WireDirtyAccumulator::from_arena_capacity(1),
                    entity_of,
                    delta_scratch: Vec::with_capacity(64),
                }))
            }
        };
        // Creative hierarchy from SceneEntry.parent_entity_id (x00b8); fall back to flat roots.
        let topo = seed_topo_from_scene_parents(&entity_rows, entries, world.curr.len());

        let host_cap = world.curr.len().max(8);
        let mut arena = Box::new(SimArena::with_slots(world.curr.len()));
        seed_arena_from_sheet(&mut arena, &world.curr);

        let mut host = Self {
            world,
            topo,
            rigid_solver: ActiveRigidSolver::new(),
            rigid_body_rows: HashSet::new(),
            paused_rigid_scratch: Vec::new(),
            frame_bridge: FrameBridge::default(),
            snapshots,
            entity_rows,
            meshes,
            empty_nodes,
            component_projected_boxes: HashSet::new(),
            component_authored_entities: HashSet::new(),
            trashed_backups: HashMap::new(),
            user_root_rows,
            user_root_spawns,
            user_root_quats,
            slot_count: slots,
            scales,
            boxes,
            colors,
            scene_flags,
            pending_colors: Vec::new(),
            pending_flags: Vec::new(),
            pending_pos: Vec::new(),
            pending_rot: Vec::new(),
            pending_scale: Vec::new(),
            logic_base_poses: HashMap::new(),
            pending_teleport_rows: Vec::new(),
            local_transforms: Vec::new(),
            enabled_rising_scratch: Vec::new(),
            dirty_rows_scratch: Vec::new(),
            dirty_mask_scratch: Vec::new(),
            hierarchy_teleport_scratch: Vec::new(),
            loco_mode,
            move_speed: speed,
            grabs: [None; USER_ROOT_SLOTS_MAX],
            grab_aims: [[0.0; 3]; USER_ROOT_SLOTS_MAX],
            slots: SlotGraph::new(),
            publish_dirty: true,
            ground_scratch: HashSet::new(),
            sanitize_scratch: HashSet::new(),
            active_row_scratch: Vec::new(),
            tick_start_scratch: EpochSheet::with_capacity(host_cap),
            publish_prev_scratch: EpochSheet::with_capacity(host_cap),
            publish_curr_scratch: EpochSheet::with_capacity(host_cap),
            grab_targets_scratch: Vec::with_capacity(USER_ROOT_SLOTS_MAX),
            publish_recycle_misses: 0,
            last_sheet_arena_sync_ran: false,
            last_sheet_arena_sync_us: 0,
            last_sheet_arena_sync_rows: 0,
            backend,
            scene_bounds,
            mvcc,
            arena,
            pending_sim_patches: Vec::new(),
            barrier_ticks: 0,
            publishes: 0,
        };
        // x00ef: seed locals from boot topo + world (roots local==world; children A).
        host.refresh_locals_preserve_world();
        // Initial Ring3 faces: seed already matched curr on all Arena faces; publish
        // owned sheets then rotate so leave-clear / dirty rings start from a clean barrier.
        publish_arena_then_rotate(
            &mut host.arena,
            &host.snapshots,
            host.world.prev.clone(),
            host.world.curr.clone(),
        );
        host.publishes = 1;
        host.barrier_ticks = 1;
        Ok(host)
    }

    /// Grow/shrink `topo.parent_of` to sheet length **without wiping** existing parents.
    /// New rows become world roots (`u32::MAX`). Never replaces the whole vec with `flat_roots`
    /// when length already differs after spawn (that discarded creative Reparents).
    pub(super) fn ensure_topo_len(&mut self) {
        let n = self.world.curr.len();
        let cur = self.topo.parent_of.len();
        if cur == n {
            self.ensure_locals_len(n);
            return;
        }
        if cur == 0 {
            self.topo = FlatTopology::flat_roots(n);
            self.ensure_locals_len(n);
            return;
        }
        if cur < n {
            self.topo.parent_of.resize(n, u32::MAX);
            if let Err(e) = self.topo.rebuild() {
                log::warn!("topo rebuild after grow failed: {e:?}");
            }
            self.ensure_locals_len(n);
            return;
        }
        // Sheet shorter (tombstones / freelist): truncate only; keep remaining links.
        self.topo.parent_of.truncate(n);
        if let Err(e) = self.topo.rebuild() {
            log::warn!("topo rebuild after shrink failed: {e:?}");
        }
        self.ensure_locals_len(n);
    }

    /// Keep `local_transforms` parallel to sheet length (x00ef). New rows copy world.
    pub(super) fn ensure_locals_len(&mut self, n: usize) {
        let cur = self.local_transforms.len();
        if cur < n {
            self.local_transforms.reserve(n - cur);
            for i in cur..n {
                let xf = if i < self.world.curr.world_transforms.len() {
                    self.world.curr.world_transforms[i]
                } else {
                    WorldTransformf64::identity_at([0.0, 0.0, 0.0])
                };
                self.local_transforms.push(xf);
            }
        } else if cur > n {
            self.local_transforms.truncate(n);
        }
    }

    /// Contract A: keep current world poses, rebuild locals from `topo` (x00ef).
    pub(super) fn refresh_locals_preserve_world(&mut self) {
        let n = self.world.curr.len().min(self.topo.parent_of.len());
        self.ensure_locals_len(n);
        for i in 0..n {
            let world = self.world.curr.world_transforms[i];
            let parent = self.topo.parent_of[i];
            if parent == u32::MAX {
                self.local_transforms[i] = world;
            } else if (parent as usize) < self.world.curr.world_transforms.len() {
                let (local, needs_tp) = recompute_local_from_world(
                    &self.world.curr.world_transforms[parent as usize],
                    &world,
                );
                self.local_transforms[i] = local;
                if needs_tp {
                    self.queue_teleport_row(i as u32);
                }
            } else {
                self.local_transforms[i] = world;
            }
        }
    }

    /// Ring2 Step 3 (x00ef): one depth-bucket pass —
    /// finalize ancestors → dirty parented invert against **finalized** parent →
    /// compose pos/scale. Avoids G-move + idle-P + dirty-C absolute drift.
    pub(super) fn step3_hierarchy_resolve(&mut self) {
        let n = self.world.curr.len();
        if n == 0 || self.topo.parent_of.len() != n {
            return;
        }
        self.ensure_locals_len(n);
        self.dirty_rows_scratch.clear();
        self.dirty_rows_scratch
            .extend(self.world.curr.iter_dirty_rows());
        self.dirty_mask_scratch.clear();
        self.dirty_mask_scratch.resize(n, false);
        for &row in &self.dirty_rows_scratch {
            let i = row as usize;
            if i < n {
                self.dirty_mask_scratch[i] = true;
            }
        }
        if let Err(e) = resolve_hierarchy_depth_bucket(
            &self.topo,
            &mut self.local_transforms,
            &mut self.world.curr,
            &self.dirty_mask_scratch,
            &mut self.hierarchy_teleport_scratch,
        ) {
            log::warn!("depth-bucket hierarchy resolve failed: {e:?}");
            return;
        }
        // Index loop keeps `hierarchy_teleport_scratch` capacity (avoid per-tick realloc).
        for i in 0..self.hierarchy_teleport_scratch.len() {
            let row = self.hierarchy_teleport_scratch[i];
            self.queue_teleport_row(row);
        }
        self.hierarchy_teleport_scratch.clear();
    }

    /// Queue a creative reparent for the next tick boundary (entity ids → rows).
    ///
    /// Merges into `pending_parents` when already dirty so same-tick drains do not
    /// overwrite earlier queues from a stale live topo.
    pub fn queue_live_reparent(
        &mut self,
        child_entity: u32,
        new_parent_entity: u32,
    ) -> Result<(), &'static str> {
        self.ensure_topo_len();
        let child_row = self
            .entity_rows
            .get(&child_entity)
            .map(|h| h.row_id)
            .ok_or("child missing")?;
        let parent_row = if new_parent_entity == 0 {
            u32::MAX
        } else {
            self.entity_rows
                .get(&new_parent_entity)
                .map(|h| h.row_id)
                .ok_or("parent missing")?
        };
        let mut parents = self
            .frame_bridge
            .pending_parents
            .clone()
            .unwrap_or_else(|| self.topo.parent_of.clone());
        let sheet_len = self.world.curr.len();
        if parents.len() < sheet_len {
            parents.resize(sheet_len, u32::MAX);
        }
        let idx = child_row as usize;
        if idx >= parents.len() {
            return Err("child row oob");
        }
        parents[idx] = parent_row;
        self.frame_bridge.queue_reparent(parents);
        // GPU snap after sync+Carry-Over (x00eb); barrier only queues topo.
        self.queue_teleport_row(child_row);
        Ok(())
    }

    /// Deduped enqueue for Arena `write_teleport` after sheet→Arena sync (x00eb).
    pub(super) fn queue_teleport_row(&mut self, row: u32) {
        if !self.pending_teleport_rows.contains(&row) {
            self.pending_teleport_rows.push(row);
        }
    }

    /// Queue SetField for the next tick boundary.
    ///
    /// FLAGS updates [`Self::scene_flags`] (SceneEntry vocabulary) — **never**
    /// [`PendingPatch::SetReadiness`] (that would clobber ALLOCATED/DYNAMIC).
    /// COLOR is tape-external (`colors` HashMap) but still deferred to the barrier
    /// so it shares the same tick-boundary contract as FLAGS/BLAKE3/Reparent.
    /// POS_* verifies `expected_hash` against the current Epoch axis (x00f2).
    pub fn queue_live_set_field(
        &mut self,
        entity_id: u32,
        field_id: u32,
        value: &[u8],
        expected_hash: &[u8],
    ) -> Result<(), &'static str> {
        let handle = self.entity_rows.get(&entity_id).ok_or("entity missing")?;
        let row_id = handle.row_id;
        match field_id {
            alchemy_protocol::edit_field_id::FLAGS => {
                // SceneEntry.flags vocabulary only. Cuboid `boxes.grabbable` is updated
                // at the barrier; mesh grabability is not driven from this path.
                let flags = alchemy_protocol::decode_flags(value).ok_or("bad flags")?;
                self.pending_flags.push((entity_id, flags));
            }
            alchemy_protocol::edit_field_id::COLOR_RGBA => {
                let rgba = alchemy_protocol::decode_color_rgba(value).ok_or("bad color")?;
                self.pending_colors.push((entity_id, rgba));
            }
            alchemy_protocol::edit_field_id::BLAKE3 => {
                let hex = std::str::from_utf8(value).map_err(|_| "bad blake3 utf8")?;
                let atom = parse_blake3_hex32(hex).ok_or("bad blake3 hex")?;
                // Live compensation only covers SetAssetAtom — do not queue other kinds here.
                self.frame_bridge.queue_patch(PendingPatch::SetAssetAtom {
                    row_id,
                    blake3: atom,
                });
            }
            alchemy_protocol::edit_field_id::POS_X
            | alchemy_protocol::edit_field_id::POS_Y
            | alchemy_protocol::edit_field_id::POS_Z => {
                // Single-axis path; multi-axis SoftLease batches use
                // [`Self::queue_live_set_field_ops`] (verify-all-then-queue · x00f4).
                let prepared = self.prepare_pos_queue(entity_id, field_id, value, expected_hash)?;
                self.pending_pos.push(prepared);
            }
            alchemy_protocol::edit_field_id::ROT_QUAT => {
                let q = alchemy_protocol::decode_quat_f64(value).ok_or("bad rot quat")?;
                if !expected_hash.is_empty() {
                    let cur = self
                        .world
                        .curr
                        .world_transforms
                        .get(row_id as usize)
                        .ok_or("row oob")?
                        .rotation;
                    let cur_f64 = [
                        f64::from(cur[0]),
                        f64::from(cur[1]),
                        f64::from(cur[2]),
                        f64::from(cur[3]),
                    ];
                    let cur_hash = alchemy_protocol::hash_quat_f64(cur_f64);
                    if expected_hash != cur_hash.as_slice() {
                        return Err("stale rot");
                    }
                }
                self.pending_rot.push((entity_id, q));
            }
            alchemy_protocol::edit_field_id::SCALE_X
            | alchemy_protocol::edit_field_id::SCALE_Y
            | alchemy_protocol::edit_field_id::SCALE_Z => {
                let axis = alchemy_protocol::scale_field_axis(field_id).ok_or("bad scale axis")?;
                let v = alchemy_protocol::decode_f64(value).ok_or("bad scale")?;
                if !v.is_finite() || v <= 0.0 || v > 1000.0 {
                    return Err("scale out of range");
                }
                if !expected_hash.is_empty() {
                    let cur = self
                        .world
                        .curr
                        .world_transforms
                        .get(row_id as usize)
                        .ok_or("row oob")?
                        .scale[axis];
                    let cur_hash = alchemy_protocol::hash_f64(f64::from(cur));
                    if expected_hash != cur_hash.as_slice() {
                        return Err("stale scale");
                    }
                }
                self.pending_scale.push((entity_id, axis as u8, v));
            }
            f if alchemy_protocol::is_material_or_light_field_id(f)
                || matches!(
                    f,
                    alchemy_protocol::edit_field_id::NODE_NAME
                        | alchemy_protocol::edit_field_id::NODE_ACTIVE
                ) =>
            {
                // Sparse Scene Store properties (R1-4 / S13): no dense physics row mutation needed;
                // barrier completion commits the CRDT property and broadcasts EditCommit.
            }
            _ => return Err("unknown field"),
        }
        Ok(())
    }

    /// Remap Ring 1 → Ring 2 [`alchemy_shared_sim::SimPatch`] entity IDs to dense
    /// `SimArena` row indices via `self.entity_rows` and enqueue them for application
    /// **after** Carry-Over + Sheet sync inside [`Self::step_dt`] (S26).
    ///
    /// Conflict: queued patches **win** over the same-tick
    /// `sync_dirty_sheet_to_arena_work` write on overlapping columns (see module
    /// table). Within the batch, Arena last-write-wins; TELEPORT is sticky OR.
    ///
    /// Unknown or out-of-range entity IDs are skipped fail-closed so high wire IDs
    /// (e.g. `user_root` `0x1000_0000`) can never resize the dense Arena.
    /// Returns the number of patches actually queued (skipped IDs excluded).
    pub fn apply_sim_patches(&mut self, patches: &[alchemy_shared_sim::SimPatch]) -> usize {
        use alchemy_shared_sim::SimPatch;
        let mut queued = 0usize;
        for &patch in patches {
            let remapped = match patch {
                SimPatch::AllocateSlot { slot, parent } => {
                    let Some(&h) = self.entity_rows.get(&slot) else {
                        continue;
                    };
                    let p_row =
                        parent.and_then(|pid| self.entity_rows.get(&pid).map(|ph| ph.row_id));
                    SimPatch::AllocateSlot {
                        slot: h.row_id,
                        parent: p_row,
                    }
                }
                SimPatch::FreeSlot { slot } => {
                    let Some(&h) = self.entity_rows.get(&slot) else {
                        continue;
                    };
                    SimPatch::FreeSlot { slot: h.row_id }
                }
                SimPatch::SetParent { slot, parent } => {
                    let Some(&h) = self.entity_rows.get(&slot) else {
                        continue;
                    };
                    let p_row =
                        parent.and_then(|pid| self.entity_rows.get(&pid).map(|ph| ph.row_id));
                    SimPatch::SetParent {
                        slot: h.row_id,
                        parent: p_row,
                    }
                }
                SimPatch::SetLocalTransform {
                    slot,
                    pos,
                    rot,
                    scale,
                    teleport,
                } => {
                    let Some(&h) = self.entity_rows.get(&slot) else {
                        continue;
                    };
                    SimPatch::SetLocalTransform {
                        slot: h.row_id,
                        pos,
                        rot,
                        scale,
                        teleport,
                    }
                }
                SimPatch::SetAttachedBits { slot, add, remove } => {
                    let Some(&h) = self.entity_rows.get(&slot) else {
                        continue;
                    };
                    SimPatch::SetAttachedBits {
                        slot: h.row_id,
                        add,
                        remove,
                    }
                }
                SimPatch::SetEnabledBits { slot, add, remove } => {
                    let Some(&h) = self.entity_rows.get(&slot) else {
                        continue;
                    };
                    SimPatch::SetEnabledBits {
                        slot: h.row_id,
                        add,
                        remove,
                    }
                }
                SimPatch::SetProceduralBounds {
                    slot,
                    half_extents,
                    corner_radius,
                } => {
                    let Some(&h) = self.entity_rows.get(&slot) else {
                        continue;
                    };
                    SimPatch::SetProceduralBounds {
                        slot: h.row_id,
                        half_extents,
                        corner_radius,
                    }
                }
            };
            self.pending_sim_patches.push(remapped);
            queued += 1;
        }
        queued
    }

    /// Verify-all-then-queue live `SetField` batch for the next physics barrier (x00f4).
    pub fn queue_live_set_field_ops(
        &mut self,
        ops: &[alchemy_protocol::EditSetField],
    ) -> Result<(), &'static str> {
        if ops.is_empty() {
            return Err("empty set_field ops");
        }
        let all_pos = ops
            .iter()
            .all(|op| alchemy_protocol::is_pos_field_id(op.field_id));
        if all_pos {
            let mut prepared = Vec::with_capacity(ops.len());
            for op in ops {
                prepared.push(self.prepare_pos_queue(
                    op.entity_id,
                    op.field_id,
                    &op.value,
                    &op.expected_value_hash,
                )?);
            }
            self.pending_pos.extend(prepared);
            return Ok(());
        }
        if ops.len() != 1 {
            return Err("non-pos multi set_field");
        }
        let op = &ops[0];
        self.queue_live_set_field(
            op.entity_id,
            op.field_id,
            &op.value,
            &op.expected_value_hash,
        )
    }

    /// Validate one POS axis against Curr without mutating `pending_pos`.
    pub(super) fn prepare_pos_queue(
        &self,
        entity_id: u32,
        field_id: u32,
        value: &[u8],
        expected_hash: &[u8],
    ) -> Result<(u32, u8, f64), &'static str> {
        let handle = self.entity_rows.get(&entity_id).ok_or("entity missing")?;
        let axis = alchemy_protocol::pos_field_axis(field_id).ok_or("bad pos field")?;
        let row = handle.row_id as usize;
        if row >= self.world.curr.world_transforms.len() {
            return Err("pos row oob");
        }
        let cur = self.world.curr.world_transforms[row].position[axis];
        let cur_hash = alchemy_protocol::hash_f64(cur);
        if expected_hash != cur_hash.as_slice() {
            return Err("stale pose");
        }
        let new_v = alchemy_protocol::decode_f64(value).ok_or("bad pos")?;
        Ok((entity_id, axis as u8, new_v))
    }

    /// Apply pending live edits at the tick boundary with **physical + Commit** atomicity:
    /// patches (with atom backup) → reparent bake → FLAGS/COLOR.
    ///
    /// On any failure: restore mutated physics (asset atoms / dirty / epoch; topo via bake
    /// backup), abandon remaining pending, return `Err` **without** setting `publish_dirty`.
    /// Caller rolls back ledger mirrors + reject `APPLY` (tip unchanged).
    /// FLAGS/COLOR apply only on the success path (never half-applied).
    pub fn apply_frame_bridge_barrier(&mut self) -> Result<(), &'static str> {
        self.ensure_topo_len();

        // 1) Patches first so a later reparent failure can restore atoms without leaving
        //    bake-success + reject (the prior middle state).
        let patches = std::mem::take(&mut self.frame_bridge.pending);
        if patches
            .iter()
            .any(|p| !matches!(p, PendingPatch::SetAssetAtom { .. }))
        {
            self.abandon_live_pending();
            log::error!("live barrier saw non-SetAssetAtom patch; abandoned pending");
            return Err("unsupported live patch kind");
        }
        let epoch_before = self.world.curr.epoch_id;
        let atom_backup = backup_live_asset_atoms(&self.world.curr, &patches);
        let mut touched = false;
        if !patches.is_empty() {
            let errs = self.world.curr.apply_patches(&patches);
            if !errs.is_empty() {
                restore_live_asset_atoms(&mut self.world.curr, &atom_backup, epoch_before);
                self.abandon_live_pending();
                log::warn!(
                    "live FrameBridge patches failed ({} err(s)); restored atoms/dirty/epoch, barrier Err",
                    errs.len()
                );
                for (i, e) in errs.iter().take(4) {
                    log::warn!("  patch[{i}]: {e:?}");
                }
                return Err("patch apply failed");
            }
            touched = true;
        }

        // 2) Reparent bake (FrameBridge restores topo on bake Err; we still abandon pending).
        let mut reparented = false;
        if self.frame_bridge.parents_dirty {
            match self.frame_bridge.apply_reparent(&mut self.topo) {
                Ok(()) => {
                    self.frame_bridge.parents_dirty = false;
                    touched = true;
                    reparented = true;
                }
                Err(_) => {
                    restore_live_asset_atoms(&mut self.world.curr, &atom_backup, epoch_before);
                    self.abandon_live_pending();
                    log::warn!(
                        "live reparent topology bake failed; restored atoms/dirty/epoch + abandoned pending"
                    );
                    return Err("reparent bake failed");
                }
            }
        }
        // x00ef F0-2 contract A: world poses stay; rebuild locals under new parents.
        if reparented {
            self.refresh_locals_preserve_world();
        }

        // 3) Tape-external mirrors — only after patches + reparent both succeeded.
        let flags = std::mem::take(&mut self.pending_flags);
        if !flags.is_empty() {
            touched = true;
        }
        for (entity_id, flags) in flags {
            if self.component_projected_boxes.contains(&entity_id)
                || self.component_authored_entities.contains(&entity_id)
            {
                // s-773 / s-788: Component-authored / component-projected entities derive Grab
                // strictly from Grabbable + Collider roles and physics dynamics strictly from
                // RigidBody. Preserve non-grab bits (e.g. SCENE_FLAG_LOCKED) and keep the
                // wire-compat grabbable bit aligned with component authority.
                let can_grab = self
                    .boxes
                    .entity_ids
                    .iter()
                    .position(|&id| id == entity_id)
                    .and_then(|idx| self.boxes.grabbable.get(idx).copied())
                    .unwrap_or(false);
                let compat_flags =
                    alchemy_shared_sim::legacy_compat::wire_flags_with_grabbable_compat(
                        flags, can_grab,
                    );
                self.scene_flags.insert(entity_id, compat_flags);
            } else {
                self.scene_flags.insert(entity_id, flags);
                if let Some(idx) = self.boxes.entity_ids.iter().position(|&id| id == entity_id) {
                    if let Some(slot) = self.boxes.grabbable.get_mut(idx) {
                        *slot =
                            alchemy_shared_sim::legacy_compat::legacy_node_is_grabbable_flag(flags);
                    }
                }
            }
        }
        let colors = std::mem::take(&mut self.pending_colors);
        if !colors.is_empty() {
            touched = true;
        }
        for (entity_id, rgba) in colors {
            self.colors
                .insert(entity_id, (rgba[0], rgba[1], rgba[2], rgba[3]));
        }
        // `publish_dirty` only after the whole barrier succeeds (never on fail paths).
        // POS_* is applied **after** XPBD (see [`Self::apply_pending_inspector_pos`]) so
        // gravity / Verlet cannot overwrite the Inspector Commit in the same tick (x00f2).
        if touched {
            self.publish_dirty = true;
        }
        Ok(())
    }

    /// Apply Inspector POS / ROT / SCALE SetField after physics so Commit wins the tick (x00f2 / S8).
    pub(super) fn apply_pending_inspector_pos(&mut self) {
        let poses = std::mem::take(&mut self.pending_pos);
        let rots = std::mem::take(&mut self.pending_rot);
        let scales = std::mem::take(&mut self.pending_scale);
        if poses.is_empty() && rots.is_empty() && scales.is_empty() {
            return;
        }
        self.ensure_locals_len(self.world.curr.len());
        let mut touched_rows: Vec<(u32, u32)> = Vec::new();
        for (entity_id, axis, v) in poses {
            let Some(handle) = self.entity_rows.get(&entity_id) else {
                continue;
            };
            let row = handle.row_id as usize;
            if row >= self.world.curr.world_transforms.len() || axis > 2 {
                continue;
            }
            self.world.curr.world_transforms[row].position[axis as usize] = v;
            self.world.curr.world_transforms[row].frame_delta_xyz = [0.0, 0.0, 0.0];
            if row < self.world.prev.world_transforms.len() {
                self.world.prev.world_transforms[row].position =
                    self.world.curr.world_transforms[row].position;
            }
            touched_rows.push((entity_id, handle.row_id));
        }
        for (entity_id, q) in rots {
            let Some(handle) = self.entity_rows.get(&entity_id) else {
                continue;
            };
            let row = handle.row_id as usize;
            if row >= self.world.curr.world_transforms.len() {
                continue;
            }
            let q32 = [q[0] as f32, q[1] as f32, q[2] as f32, q[3] as f32];
            self.world.curr.world_transforms[row].rotation = q32;
            if row < self.world.prev.world_transforms.len() {
                self.world.prev.world_transforms[row].rotation = q32;
            }
            touched_rows.push((entity_id, handle.row_id));
        }
        for (entity_id, axis, v) in scales {
            let Some(handle) = self.entity_rows.get(&entity_id) else {
                continue;
            };
            let row = handle.row_id as usize;
            if row >= self.world.curr.world_transforms.len() || axis > 2 {
                continue;
            }
            self.world.curr.world_transforms[row].scale[axis as usize] = v as f32;
            if row < self.world.prev.world_transforms.len() {
                self.world.prev.world_transforms[row].scale =
                    self.world.curr.world_transforms[row].scale;
            }
            let s = self.world.curr.world_transforms[row].scale;
            self.scales.insert(entity_id, s);
            touched_rows.push((entity_id, handle.row_id));
        }
        for (_entity_id, row_id) in touched_rows {
            let row = row_id as usize;
            let world_xf = self.world.curr.world_transforms[row];
            let parent = self.topo.parent_of.get(row).copied().unwrap_or(u32::MAX);
            if parent == u32::MAX {
                self.local_transforms[row] = world_xf;
            } else if (parent as usize) < self.world.curr.world_transforms.len() {
                let (local, _needs_tp) = recompute_local_from_world(
                    &self.world.curr.world_transforms[parent as usize],
                    &world_xf,
                );
                self.local_transforms[row] = local;
            } else {
                self.local_transforms[row] = world_xf;
            }
            self.world.curr.mark_dirty(row_id);
            self.queue_teleport_row(row_id);
            self.publish_dirty = true;
        }
    }

    pub(super) fn abandon_live_pending(&mut self) {
        self.frame_bridge.pending_parents = None;
        self.frame_bridge.parents_dirty = false;
        self.frame_bridge.pending.clear();
        self.pending_flags.clear();
        self.pending_colors.clear();
        self.pending_pos.clear();
        self.pending_rot.clear();
        self.pending_scale.clear();
        self.pending_teleport_rows.clear();
    }

    /// Clear any cached Dual-AST rest pose for `entity_id` and its descendants (despawn/grab/reparent · S15).
    pub fn clear_logic_base_pose(&mut self, entity_id: u32) {
        self.logic_base_poses.remove(&entity_id);
        let Some(&anc_handle) = self.entity_rows.get(&entity_id) else {
            return;
        };
        let anc_row = anc_handle.row_id;
        let entity_rows = &self.entity_rows;
        let parent_of = &self.topo.parent_of;
        self.logic_base_poses.retain(|&eid, _| {
            let Some(&h) = entity_rows.get(&eid) else {
                return false;
            };
            let mut cur = h.row_id;
            for _ in 0..alchemy_shared_sim::MAX_PARENT_HOPS {
                let p = parent_of.get(cur as usize).copied().unwrap_or(u32::MAX);
                if p == u32::MAX {
                    return true;
                }
                if p == anc_row {
                    return false;
                }
                cur = p;
            }
            true
        });
    }

    /// Re-anchor Dual-AST rest pose for `entity_id` and any descendants after a manual Inspector
    /// `POS_Y` or `ROT_QUAT` edit so doors edited while open (or moved via parent) do not drift (S15).
    pub fn reanchor_logic_base_pose(&mut self, entity_id: u32, field_id: u32) {
        if !matches!(
            field_id,
            alchemy_protocol::edit_field_id::POS_Y | alchemy_protocol::edit_field_id::ROT_QUAT
        ) || self.logic_base_poses.is_empty()
        {
            return;
        }
        let Some(&anc_handle) = self.entity_rows.get(&entity_id) else {
            return;
        };
        let anc_row = anc_handle.row_id;
        let entity_rows = &self.entity_rows;
        let parent_of = &self.topo.parent_of;
        let transforms = &self.world.curr.world_transforms;

        for (&eid, entry) in &mut self.logic_base_poses {
            let Some(&h) = entity_rows.get(&eid) else {
                continue;
            };
            let mut affected = h.row_id == anc_row;
            if !affected {
                let mut cur = h.row_id;
                for _ in 0..alchemy_shared_sim::MAX_PARENT_HOPS {
                    let p = parent_of.get(cur as usize).copied().unwrap_or(u32::MAX);
                    if p == u32::MAX {
                        break;
                    }
                    if p == anc_row {
                        affected = true;
                        break;
                    }
                    cur = p;
                }
            }
            if !affected {
                continue;
            }
            let Some(xf) = transforms.get(h.row_id as usize) else {
                continue;
            };
            match field_id {
                alchemy_protocol::edit_field_id::POS_Y => {
                    entry.base_y = xf.position[1] - f64::from(entry.applied_dy);
                }
                alchemy_protocol::edit_field_id::ROT_QUAT => {
                    // Invert q_yaw(applied_yaw) from current rotation: base = q_yaw(-applied_yaw) * cur
                    let half = -f64::from(entry.applied_yaw) * 0.5;
                    let (sy, cy) = half.sin_cos();
                    let [cx, cy_q, cz, cw] = [
                        f64::from(xf.rotation[0]),
                        f64::from(xf.rotation[1]),
                        f64::from(xf.rotation[2]),
                        f64::from(xf.rotation[3]),
                    ];
                    let rx = cy * cx + sy * cz;
                    let ry = cy * cy_q + sy * cw;
                    let rz = cy * cz - sy * cx;
                    let rw = cy * cw - sy * cy_q;
                    let norm = (rx * rx + ry * ry + rz * rz + rw * rw).sqrt();
                    if norm > 1e-9 && norm.is_finite() {
                        entry.base_rot = [rx / norm, ry / norm, rz / norm, rw / norm];
                    }
                }
                _ => {}
            }
        }
    }

    /// Queue a Dual-AST Ring 2 relative transform offset (`MoveDoorY` / `RotateDoorYaw` · S15).
    ///
    /// Must be called **before** [`Self::step_dt`] so `apply_pending_inspector_pos`,
    /// `step3_hierarchy_resolve`, Arena publish, and MVCC `absorb_sheet_dirty_into_wire` all run
    /// in the canonical tick order. `None` axes are left untouched so Y and Yaw compose cleanly.
    pub fn queue_logic_transform_delta(
        &mut self,
        entity_id: u32,
        delta_pos_y: Option<f32>,
        delta_yaw_rad: Option<f32>,
    ) -> bool {
        if delta_pos_y.is_some_and(|v| !v.is_finite())
            || delta_yaw_rad.is_some_and(|v| !v.is_finite())
        {
            return false;
        }
        if delta_pos_y.is_none() && delta_yaw_rad.is_none() {
            return false;
        }
        if self.is_grabbed_or_has_grabbed_relative(entity_id) {
            return false;
        }
        let Some(&handle) = self.entity_rows.get(&entity_id) else {
            return false;
        };
        let row = handle.row_id as usize;
        let Some(xf) = self.world.curr.world_transforms.get(row) else {
            return false;
        };
        let entry =
            self.logic_base_poses
                .entry(entity_id)
                .or_insert_with(|| super::LogicBasePose {
                    base_y: xf.position[1],
                    base_rot: [
                        f64::from(xf.rotation[0]),
                        f64::from(xf.rotation[1]),
                        f64::from(xf.rotation[2]),
                        f64::from(xf.rotation[3]),
                    ],
                    applied_dy: 0.0,
                    applied_yaw: 0.0,
                });

        let mut queued = false;
        if let Some(dy) = delta_pos_y {
            let target_y = entry.base_y + f64::from(dy);
            if target_y.is_finite() {
                entry.applied_dy = dy;
                self.pending_pos.push((entity_id, 1, target_y));
                queued = true;
            }
        }
        if let Some(yaw) = delta_yaw_rad {
            let half = f64::from(yaw) * 0.5;
            let (sy, cy) = half.sin_cos();
            // q_yaw = (0, sy, 0, cy); compose target_rot = q_yaw * base_rot
            let [bx, by, bz, bw] = entry.base_rot;
            let rx = cy * bx + sy * bz;
            let ry = cy * by + sy * bw;
            let rz = cy * bz - sy * bx;
            let rw = cy * bw - sy * by;
            let norm = (rx * rx + ry * ry + rz * rz + rw * rw).sqrt();
            if norm > 1e-9 && norm.is_finite() {
                entry.applied_yaw = yaw;
                self.pending_rot
                    .push((entity_id, [rx / norm, ry / norm, rz / norm, rw / norm]));
                queued = true;
            }
        }
        queued
    }

    /// Snapshot pending live queue depths before applying an atomic batch (S13).
    pub fn capture_live_pending_checkpoint(&self) -> LivePendingCheckpoint {
        LivePendingCheckpoint {
            pending_parents: self.frame_bridge.pending_parents.clone(),
            parents_dirty: self.frame_bridge.parents_dirty,
            frame_bridge_pending_len: self.frame_bridge.pending.len(),
            pending_flags_len: self.pending_flags.len(),
            pending_colors_len: self.pending_colors.len(),
            pending_pos_len: self.pending_pos.len(),
            pending_rot_len: self.pending_rot.len(),
            pending_scale_len: self.pending_scale.len(),
            pending_teleport_rows_len: self.pending_teleport_rows.len(),
        }
    }

    /// Rewind pending live queues back to a captured checkpoint without disturbing earlier ops (S13).
    pub fn restore_live_pending_checkpoint(&mut self, cp: LivePendingCheckpoint) {
        self.frame_bridge.pending_parents = cp.pending_parents;
        self.frame_bridge.parents_dirty = cp.parents_dirty;
        self.frame_bridge
            .pending
            .truncate(cp.frame_bridge_pending_len);
        self.pending_flags.truncate(cp.pending_flags_len);
        self.pending_colors.truncate(cp.pending_colors_len);
        self.pending_pos.truncate(cp.pending_pos_len);
        self.pending_rot.truncate(cp.pending_rot_len);
        self.pending_scale.truncate(cp.pending_scale_len);
        self.pending_teleport_rows
            .truncate(cp.pending_teleport_rows_len);
    }

    /// Advance one sim tick.
    ///
    /// Returns `Err` when the FrameBridge reparent barrier fail-closed (physics still stepped).
    ///
    /// On the publish path (`moved` or pending SimPatches), Arena Work writers run in
    /// fixed order — see the module-level Sheet sync × SimPatch table (Carry-Over →
    /// Sheet sync → SimPatch → TELEPORT re-assert → publish/rotate).
    pub fn step_dt(&mut self, dt: f32) -> Result<(), &'static str> {
        let dt = if dt.is_finite() && dt > 0.0 {
            f64::from(dt)
        } else {
            DEFAULT_DT
        };

        let barrier = self.apply_frame_bridge_barrier();

        self.world.hot_grows.begin_tick();
        self.collect_grab_targets_into();
        xpbd::sync_prev_capacity(&mut self.world);
        // x0106: reuse tick-start scratch instead of full `curr.clone()`.
        {
            let grows = &mut self.world.hot_grows;
            self.tick_start_scratch
                .clone_columns_from(&self.world.curr, grows);
        }
        // s-790: temporarily mask DYNAMIC and inv_mass on non-grabbed RigidBody rows so
        // both EpochXpbd and MvccXpbd skip double-integration and spurious dirty bits.
        self.paused_rigid_scratch.clear();
        for &row in &self.rigid_body_rows {
            let idx = row as usize;
            if idx < self.world.curr.readiness.len() && idx < self.world.curr.world_transforms.len()
            {
                let m = self.world.curr.readiness[idx];
                if m.contains(ReadinessMask::DYNAMIC) && !m.contains(ReadinessMask::GRABBED) {
                    let saved_inv_mass = self.world.curr.world_transforms[idx].inv_mass;
                    self.world.curr.readiness[idx] = m.without_bits(ReadinessMask::DYNAMIC);
                    self.world.curr.world_transforms[idx].inv_mass = 0.0;
                    self.paused_rigid_scratch.push((row, saved_inv_mass));
                }
            }
        }
        match self.backend {
            SimBackendKind::EpochXpbd => {
                // Host barrier: restore Verlet prev from frame_delta (epoch path only).
                // mvcc_xpbd rebuilds Prev inside PageXpbdAdapter::pull_page — do not dual-apply.
                self.apply_frame_delta_to_prev();
                // x00ad: body-body LBVH contacts on (x0093 had bounds: None).
                xpbd::step(
                    &mut self.world,
                    &mut self.topo,
                    &[],
                    &self.grab_targets_scratch,
                    Some(self.scene_bounds),
                    dt,
                );
            }
            SimBackendKind::MvccXpbd => {
                // Take/restore avoids split-borrow with page mut (no clone).
                let grabs = std::mem::take(&mut self.grab_targets_scratch);
                self.step_mvcc_page(&grabs, dt);
                self.grab_targets_scratch = grabs;
            }
        }
        for &(row, saved_inv_mass) in &self.paused_rigid_scratch {
            let idx = row as usize;
            if idx < self.world.curr.readiness.len() && idx < self.world.curr.world_transforms.len()
            {
                self.world.curr.readiness[idx] =
                    self.world.curr.readiness[idx].with_bits(ReadinessMask::DYNAMIC);
                self.world.curr.world_transforms[idx].inv_mass = saved_inv_mass;
            }
        }
        // s-790 Phase B: Ring 2 Step 2 rigid-body solver (AVBD by default; optional `rapier` feature).
        let g = self.world.gravity;
        self.rigid_solver
            .set_gravity([g[0] as f32, g[1] as f32, g[2] as f32]);
        self.rigid_solver.sync_from_sheet(
            &self.tick_start_scratch,
            &self.world.curr,
            &self.rigid_body_rows,
            dt,
        );
        alchemy_shared_sim::rigid_solver::step2_rigid(&mut self.rigid_solver, dt);
        self.rigid_solver.write_back_to_sheet(&mut self.world.curr);
        self.resolve_ground_plane();
        self.sanitize_non_finite_dynamics();
        // Re-run sleep against tick-start pose (step's update_sleeping saw Verlet prev).
        self.copy_positions_into_prev_from_tick_start();
        xpbd::update_sleeping(&mut self.world);
        self.rigid_solver
            .sync_sleeping_to_sheet(&mut self.world.curr);
        // x00f2: Inspector POS Commit after XPBD so the scrub value is not gravity-eaten.
        self.apply_pending_inspector_pos();
        // x00ef Step 3: depth-ordered ancestor finalize + dirty invert + compose.
        // frame_delta is written **after** so airborne parent-follow is included;
        // grounded rows still get full delta = 0 (#404 resting contact).
        self.step3_hierarchy_resolve();
        self.sync_rigid_body_rows_to_mvcc_page();
        self.write_frame_deltas_from_tick_start();
        // x00f0 Step 1: enabled 0→1 (after delta write so zero sticks; TELEPORT after Carry-Over).
        self.enabled_rising_scratch.clear();
        self.arena
            .take_enabled_rising_edges_into(&mut self.enabled_rising_scratch);
        for &slot in &self.enabled_rising_scratch {
            let i = slot as usize;
            if i < self.world.curr.world_transforms.len() {
                self.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
                if i < self.world.prev.world_transforms.len() {
                    self.world.prev.world_transforms[i].position =
                        self.world.curr.world_transforms[i].position;
                }
                self.world.curr.mark_dirty(slot);
            }
        }
        let enabled_rising_nonempty = !self.enabled_rising_scratch.is_empty();
        // Include `publish_dirty`: Intent/kinematic edits happen before `step_dt`, so
        // start==curr would otherwise skip and leave snapshot consumers on a stale face.
        let moved = self.publish_dirty
            || self.poses_differ_from_tick_start()
            || !self.ground_scratch.is_empty()
            || !self.sanitize_scratch.is_empty()
            || self.has_active_grab()
            || enabled_rising_nonempty;
        // x0116: reset per-tick Sheet→Arena sync observability (idle → ran=false / 0).
        self.last_sheet_arena_sync_ran = false;
        self.last_sheet_arena_sync_us = 0;
        self.last_sheet_arena_sync_rows = 0;
        if moved || !self.pending_sim_patches.is_empty() {
            // x00dc: Carry-Over → sync sheet dirty into Arena Work → publish **sheet**
            // SSoT (start / curr) as-is → rotate. Arena f32 poses are never overlaid onto
            // Ring3 (keeps f64 sheet / live `epoch_id` aligned). x00eb stamps teleport
            // **flags only** onto a publish clone (live curr stays clean).
            // MvccXpbd page→sheet marks dirty on pose change so this Arena sync stays fed.
            //
            // Idle (`moved == false` and no queued SimPatches) skips carry/rotate entirely:
            // Arena dirty window and TELEPORT Published lifetime advance on **publish count**,
            // not every sim tick.
            self.arena.carry_over();
            // Grow Arena to sheet first — pending rows from same-tick spawn+reparent
            // are past the pre-sync slot_count and would be silently dropped (x00eb review).
            // x0116: time + row count are HostMetrics-separate from full-tick #321.
            let sync_started = Instant::now();
            let sync_rows = sync_dirty_sheet_to_arena_work(&mut self.arena, &self.world.curr);
            self.last_sheet_arena_sync_ran = true;
            self.last_sheet_arena_sync_us = sync_started.elapsed().as_micros() as u64;
            self.last_sheet_arena_sync_rows = sync_rows;
            // S26: apply remapped Ring 1 -> Ring 2 SimPatches after Carry-Over + Sheet sync
            // so Carry-Over / Sheet sync never clobbers fresh SimPatch writes.
            let sim_patches = std::mem::take(&mut self.pending_sim_patches);
            if !sim_patches.is_empty() {
                self.arena.apply_patches(&sim_patches);
            }
            // After Carry-Over cleared Work TELEPORT: re-assert snap for queued reparents
            // and enabled rising edges (x00eb / x00f0).
            for row in std::mem::take(&mut self.pending_teleport_rows) {
                if (row as usize) < self.arena.slot_count() {
                    self.arena.write_teleport(row, true);
                } else {
                    log::warn!(
                        "pending_teleport_rows row {row} oob after sync (arena={}); drop",
                        self.arena.slot_count()
                    );
                }
            }
            for &slot in &self.enabled_rising_scratch {
                if (slot as usize) < self.arena.slot_count() {
                    self.arena.write_teleport(slot, true);
                }
            }
            // x0106: fill publish scratches (capacity reuse) then Arc-recycle prior faces.
            {
                let grows = &mut self.world.hot_grows;
                self.publish_prev_scratch
                    .clone_columns_from(&self.tick_start_scratch, grows);
                self.publish_curr_scratch
                    .clone_columns_from(&self.world.curr, grows);
            }
            stamp_teleport_flags_from_arena_work(&mut self.publish_curr_scratch, &self.arena);
            let prev_pub = std::mem::take(&mut self.publish_prev_scratch);
            let curr_pub = std::mem::take(&mut self.publish_curr_scratch);
            let misses = publish_arena_then_rotate_recycle(
                &mut self.arena,
                &self.snapshots,
                prev_pub,
                curr_pub,
                &mut self.publish_prev_scratch,
                &mut self.publish_curr_scratch,
            );
            self.publish_recycle_misses = self
                .publish_recycle_misses
                .saturating_add(u64::from(misses));
            self.publishes = self.publishes.wrapping_add(1);
            self.publish_dirty = false;
        }
        // Intent / ground / sanitize dirties land on the sheet after page step — OR in (x00b1).
        self.absorb_sheet_dirty_into_wire();
        self.world.curr.clear_dirty();
        self.world.commit_prev_from_curr();
        self.barrier_ticks = self.barrier_ticks.wrapping_add(1);
        barrier
    }

    /// Restore Verlet `prev` from last tick's **frame** displacement.
    ///
    /// `xpbd::step` runs `substeps` Verlet iterations; each uses `(curr - sub_prev)` as the
    /// *substep* step. `frame_delta_xyz` is the full-frame displacement (`end - start`), so we
    /// seed `prev = curr - delta / substeps`. Seeding `curr - delta` makes every substep re-add
    /// the full frame step → exact `× substeps` velocity blow-up per tick (coin → Inf, Frames
    /// dropped, loco appears frozen).
    pub(super) fn apply_frame_delta_to_prev(&mut self) {
        let n = self.world.curr.len().min(self.world.prev.len());
        let sub = self.world.substeps.max(1) as f32;
        let inv_sub = 1.0 / sub;
        for i in 0..n {
            let d = self.world.curr.world_transforms[i].frame_delta_xyz;
            let c = self.world.curr.world_transforms[i].position;
            self.world.prev.world_transforms[i].position = [
                c[0] - (d[0] * inv_sub) as f64,
                c[1] - (d[1] * inv_sub) as f64,
                c[2] - (d[2] * inv_sub) as f64,
            ];
        }
    }

    pub(super) fn copy_positions_into_prev_from_tick_start(&mut self) {
        let n = self.world.prev.len().min(self.tick_start_scratch.len());
        for i in 0..n {
            self.world.prev.world_transforms[i].position =
                self.tick_start_scratch.world_transforms[i].position;
        }
    }

    pub(super) fn poses_differ_from_tick_start(&self) -> bool {
        let n = self.world.curr.len().min(self.tick_start_scratch.len());
        for i in 0..n {
            let a = &self.tick_start_scratch.world_transforms[i].position;
            let b = &self.world.curr.world_transforms[i].position;
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            let dz = a[2] - b[2];
            if dx * dx + dy * dy + dz * dz > 1e-20 {
                return true;
            }
            if self.tick_start_scratch.world_transforms[i].rotation
                != self.world.curr.world_transforms[i].rotation
            {
                return true;
            }
        }
        false
    }

    /// Write Verlet handoff deltas. Grounded rows get **full delta = 0** (resting contact;
    /// floor has no friction, so leftover horizontal Verlet must not persist — #404).
    /// Sanitized rows get **full delta = 0** (must not use `end(origin) - start(pre-explode)`).
    pub(super) fn write_frame_deltas_from_tick_start(&mut self) {
        let n = self.world.curr.len().min(self.tick_start_scratch.len());
        for i in 0..n {
            let mask = self.world.curr.readiness[i];
            if mask.contains(ReadinessMask::TOMBSTONE)
                || !mask.is_ready(ReadinessMask::DYNAMIC)
                || mask.contains(ReadinessMask::GRABBED)
                || self.world.curr.world_transforms[i].inv_mass == 0.0
                || self.sanitize_scratch.contains(&(i as u32))
                || self.ground_scratch.contains(&(i as u32))
            {
                self.world.curr.world_transforms[i].frame_delta_xyz = [0.0, 0.0, 0.0];
                continue;
            }
            let s = self.tick_start_scratch.world_transforms[i].position;
            let e = self.world.curr.world_transforms[i].position;
            self.world.curr.world_transforms[i].frame_delta_xyz = [
                (e[0] - s[0]) as f32,
                (e[1] - s[1]) as f32,
                (e[2] - s[2]) as f32,
            ];
        }
    }

    /// Freeze non-finite DYNAMIC rows at ground support.
    ///
    /// Marks [`Self::sanitize_scratch`] so [`Self::write_frame_deltas_from_tick_start`] keeps delta at 0
    /// (otherwise `end(origin) - start(pre-explode)` re-fuels the next tick).
    pub(super) fn sanitize_non_finite_dynamics(&mut self) {
        self.sanitize_scratch.clear();
        self.active_row_scratch.clear();
        self.active_row_scratch
            .extend(self.world.curr.iter_active_rows());
        for &row in &self.active_row_scratch {
            let idx = row as usize;
            let mask = self.world.curr.readiness[idx];
            if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            let xf = &self.world.curr.world_transforms[idx];
            if xf.is_finite() {
                continue;
            }
            let entity_id = self.world.curr.owner_scope[idx];
            log::warn!(
                "sanitize non-finite DYNAMIC row={row} entity_id={entity_id} pos={:?} delta={:?}",
                xf.position,
                xf.frame_delta_xyz
            );
            let support = support_half_y(&self.world.curr.colliders[idx]);
            let mut fixed = *xf;
            fixed.position = [0.0, GROUND_Y + support, 0.0];
            fixed.frame_delta_xyz = [0.0, 0.0, 0.0];
            if !fixed.rotation.iter().all(|v| v.is_finite()) {
                fixed.rotation = [0.0, 0.0, 0.0, 1.0];
            }
            if !fixed.scale.iter().all(|v| v.is_finite()) || fixed.scale.contains(&0.0) {
                fixed.scale = [1.0, 1.0, 1.0];
            }
            let _ = self.world.curr.set_transform(row, fixed);
            self.sanitize_scratch.insert(row);
            self.publish_dirty = true;
        }
    }

    /// Fills [`Self::ground_scratch`] with rows that contacted the ground this tick
    /// (full `frame_delta` → 0 in [`Self::write_frame_deltas_from_tick_start`]; #404).
    pub(super) fn resolve_ground_plane(&mut self) {
        self.ground_scratch.clear();
        self.active_row_scratch.clear();
        self.active_row_scratch
            .extend(self.world.curr.iter_active_rows());
        for &row in &self.active_row_scratch {
            // s-790: RigidBody rows use RigidSolver's static ground plane (rotation-aware OBB).
            if self.rigid_body_rows.contains(&row) {
                continue;
            }
            let idx = row as usize;
            let mask = self.world.curr.readiness[idx];
            if !mask.is_ready(ReadinessMask::DYNAMIC) || mask.contains(ReadinessMask::GRABBED) {
                continue;
            }
            if self.world.curr.world_transforms[idx].inv_mass == 0.0 {
                continue;
            }
            let support = support_half_y(&self.world.curr.colliders[idx]);
            let min_y = GROUND_Y + support;
            let y = self.world.curr.world_transforms[idx].position[1];
            if y < min_y {
                self.world.curr.world_transforms[idx].position[1] = min_y;
                self.ground_scratch.insert(row);
                self.world.curr.mark_dirty(row);
            }
        }
    }
}
