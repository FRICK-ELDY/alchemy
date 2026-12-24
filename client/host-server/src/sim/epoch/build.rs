//! [`PhysicsWorld`] construction from `SceneEntry` manifests and low-level transform/collider helpers.

use super::super::*;

pub(in crate::sim) fn entry_quat_xyzw(entry: &SceneEntry) -> [f32; 4] {
    let [qx, qy, qz, qw] = scene_entry_quat_xyzw(entry);
    [qx as f32, qy as f32, qz as f32, qw as f32]
}

/// Bake FlatTopology from SceneEntry.parent_entity_id (x00b8 creative boot).
fn seed_topo_from_scene_parents(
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

pub(in crate::sim) fn entry_scale_f32(entry: &SceneEntry) -> [f32; 3] {
    let [sx, sy, sz] = scene_entry_scale(entry);
    [sx as f32, sy as f32, sz as f32]
}

fn boxed_zero_entity_of() -> Box<[u32; ENTITIES_PER_PAGE]> {
    vec![0u32; ENTITIES_PER_PAGE]
        .into_boxed_slice()
        .try_into()
        .unwrap_or_else(|_| unreachable!("len == ENTITIES_PER_PAGE"))
}

pub(in crate::sim) fn xf_at(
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
    let raw = match shape.shape_type {
        ColliderShape::SPHERE => {
            if shape.extents[0].is_finite() && shape.extents[0] > 0.0 {
                shape.extents[0] as f64
            } else {
                0.0
            }
        }
        ColliderShape::CAPSULE => {
            if shape.extents[0].is_finite() && shape.extents[1].is_finite() {
                (shape.extents[0] + shape.extents[1]) as f64
            } else {
                0.0
            }
        }
        ColliderShape::BOX | ColliderShape::CONE => {
            if shape.extents[1].is_finite() && shape.extents[1] > 0.0 && shape.offset[1].is_finite()
            {
                (shape.extents[1] - shape.offset[1]) as f64
            } else {
                0.0
            }
        }
        _ => {
            if shape.extents[0].is_finite() && shape.extents[0] > 0.0 {
                shape.extents[0] as f64
            } else {
                0.0
            }
        }
    };
    if raw.is_finite() {
        raw.max(0.0)
    } else {
        0.0
    }
}

pub(in crate::sim) fn alloc_dynamic_sphere(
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
    world.curr.colliders[handle.row_id as usize] = ColliderShape::sphere(radius);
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

pub(in crate::sim) fn user_root_slot_of(entity_id: u32) -> Option<usize> {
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
        let mut wire_to_local = alchemy_shared_sim::WireToLocal::new();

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
                    wire_to_local
                        .bind(
                            alchemy_shared_sim::wire_from_entity_id(entry.entity_id),
                            handle.row_id,
                        )
                        .map_err(|err| {
                            format!(
                                "wire_to_local bind failed for mesh entity {}: {err:?}",
                                entry.entity_id
                            )
                        })?;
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
                    world.curr.colliders[handle.row_id as usize] =
                        ColliderShape::box_shape([he, he, he], [0.0, 0.0, 0.0]);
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
                    wire_to_local
                        .bind(
                            alchemy_shared_sim::wire_from_entity_id(entry.entity_id),
                            handle.row_id,
                        )
                        .map_err(|err| {
                            format!(
                                "wire_to_local bind failed for box entity {}: {err:?}",
                                entry.entity_id
                            )
                        })?;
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
                        wire_to_local
                            .bind(
                                alchemy_shared_sim::wire_from_entity_id(entry.entity_id),
                                handle.row_id,
                            )
                            .map_err(|err| {
                                format!(
                                    "wire_to_local bind failed for empty entity {}: {err:?}",
                                    entry.entity_id
                                )
                            })?;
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
            world.curr.colliders[handle.row_id as usize] =
                ColliderShape::sphere(USER_ROOT_SENSOR_RADIUS);
            world.curr.readiness[handle.row_id as usize] = ReadinessMask(
                ReadinessMask::ALLOCATED | ReadinessMask::TRANSFORM | ReadinessMask::COLLIDER,
            );
            world.curr.owner_scope[handle.row_id as usize] = id;
            wire_to_local
                .bind(alchemy_shared_sim::wire_from_entity_id(id), handle.row_id)
                .map_err(|err| format!("wire_to_local bind failed for user_root {id}: {err:?}"))?;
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
            wire_to_local,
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
            contact_pairs_scratch: Vec::with_capacity(64),
            lbvh_pairs_scratch: Vec::with_capacity(64),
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
}
