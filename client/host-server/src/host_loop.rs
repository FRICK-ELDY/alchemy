//! Physics tick owned by [`HostLoop`] (x0099 / P2-6).
//!
//! Guarantees: one physics tick's side effects live here (spawn/despawn → gate/manifest →
//! reclaim/Presence → intent → `step_dt` → mid-net/net submit → 1Hz log). Sleep / lateness
//! stay in `main`.
//! Non-guarantees: Zenoh put; credential HTTP; input gate; PROTOCOL_PIN / spatial UI.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use host_server::intent_rate::IntentRateLimiter;
use host_server::room_token::{
    publish_allowed_dual, HostPublishSnapshot, RoomScene, SharedHostHttpAuth,
};
use host_server::session::SessionTable;

use alchemy_protocol::SimState;

use crate::inventory_despawn::{self, DespawnInbox};
use crate::inventory_spawn::{self, enqueue_compensate_overlay_spawn_delete, SpawnInbox};
use crate::network_worker::{
    FrameSample, ManifestJob, ManifestReason, OutboundHub, Pose, PresenceJob, PublishStats,
};
use crate::presence::{lock_or_fatal, PresenceIntents, PRESENCE_SLOT_TTL};
use crate::scrub::SharedScrubOverlays;
use crate::sim::PhysicsWorld;

/// Shared with `main` sleep / startup log so net_hz and publish cadence stay linked.
pub(crate) const PHYSICS_HZ: u64 = 60;
pub(crate) const NET_HZ: u64 = 30;
/// Publish a network frame every N physics steps (`PHYSICS_HZ / NET_HZ`).
const PHYSICS_PER_NET: u64 = PHYSICS_HZ / NET_HZ;
const _: () = assert!(PHYSICS_HZ.is_multiple_of(NET_HZ));
const MANIFEST_REPUBLISH: Duration = Duration::from_secs(5);
const PRESENCE_REPUBLISH: Duration = Duration::from_secs(5);

/// Physics-facing gate fields (no `manifest_bytes` clone).
#[derive(Clone, Copy, Debug)]
pub(crate) struct PublishGateView {
    pub publish_allowed: bool,
    pub host_generation: u64,
}

pub(crate) fn read_publish_gate(
    snapshot: &RwLock<HostPublishSnapshot>,
    now: Instant,
) -> PublishGateView {
    match snapshot.read() {
        Ok(guard) => PublishGateView {
            // Physics evaluates hard expiry itself so HTTP-bound worker cannot lag the gate.
            // Wall clock covers VM pause where Instant freezes (issue #311).
            publish_allowed: publish_allowed_dual(
                now,
                guard.hard_expire_at,
                std::time::SystemTime::now(),
                guard.hard_expire_wall_at,
                guard.publish_allowed,
            ),
            host_generation: guard.host_generation,
        },
        Err(_) => {
            log::error!("publish snapshot RwLock poisoned; aborting host-server");
            std::process::exit(78);
        }
    }
}

/// Manifest GET (`…/manifest` queryable) gate — same fail-closed shape as snapshot (#306).
///
/// `None` = reply with sealed `manifest_bytes`. `Some(msg)` = `reply_err(msg)`.
pub(crate) fn manifest_query_reply_err(
    publish_allowed: bool,
    manifest_bytes: &[u8],
) -> Option<&'static str> {
    if !publish_allowed {
        Some("manifest unavailable (credential hard expiry)")
    } else if manifest_bytes.is_empty() {
        Some("manifest not ready")
    } else {
        None
    }
}

/// One locked read: publish gate + Manifest body for GET reply (#306; avoid gate/bytes TOCTOU).
pub(crate) fn read_manifest_query_snapshot(
    snapshot: &RwLock<HostPublishSnapshot>,
    now: Instant,
) -> (bool, Vec<u8>) {
    match snapshot.read() {
        Ok(guard) => {
            let publish_allowed = publish_allowed_dual(
                now,
                guard.hard_expire_at,
                std::time::SystemTime::now(),
                guard.hard_expire_wall_at,
                guard.publish_allowed,
            );
            (publish_allowed, guard.manifest_bytes.clone())
        }
        Err(_) => {
            log::error!("publish snapshot RwLock poisoned; aborting host-server");
            std::process::exit(78);
        }
    }
}

/// One locked read: `(epoch, revision, bytes)` when worker advanced past `current_epoch`.
fn take_manifest_if_newer(
    snapshot: &RwLock<HostPublishSnapshot>,
    current_epoch: u64,
) -> Option<(u64, u64, Vec<u8>)> {
    match snapshot.read() {
        Ok(guard) => {
            if guard.manifest_epoch != current_epoch {
                Some((
                    guard.manifest_epoch,
                    guard.manifest_revision,
                    guard.manifest_bytes.clone(),
                ))
            } else {
                None
            }
        }
        Err(_) => {
            log::error!("publish snapshot RwLock poisoned; aborting host-server");
            std::process::exit(78);
        }
    }
}

fn host_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn pose_with_trs(
    translation: (f32, f32, f32),
    quat_xyzw: [f32; 4],
    scale: [f32; 3],
    rgba: (f32, f32, f32, f32),
) -> Pose {
    let (x, y, z) = translation;
    let (r, g, b, a) = rgba;
    Pose {
        x: f64::from(x),
        y: f64::from(y),
        z: f64::from(z),
        qx: f64::from(quat_xyzw[0]),
        qy: f64::from(quat_xyzw[1]),
        qz: f64::from(quat_xyzw[2]),
        qw: f64::from(quat_xyzw[3]),
        sx: f64::from(scale[0]),
        sy: f64::from(scale[1]),
        sz: f64::from(scale[2]),
        r,
        g,
        b,
        a,
        holder: alchemy_protocol::ENTITY_HOLDER_NONE,
    }
}

fn pose_trs_finite(pose: &Pose) -> bool {
    pose.x.is_finite()
        && pose.y.is_finite()
        && pose.z.is_finite()
        && pose.qx.is_finite()
        && pose.qy.is_finite()
        && pose.qz.is_finite()
        && pose.qw.is_finite()
        && pose.sx.is_finite()
        && pose.sy.is_finite()
        && pose.sz.is_finite()
}

fn append_mesh_poses_from_sim(world: &PhysicsWorld, out: &mut Vec<(u32, Pose)>) {
    for id in world.mesh_entity_ids() {
        let Some((t, q)) = world.mesh_pose_for(id) else {
            continue;
        };
        let pose = pose_with_trs(t, q, world.scale_for(id), world.color_for(id));
        if pose_trs_finite(&pose) {
            out.push((id, pose));
        }
    }
}

fn append_empty_node_poses_from_sim(world: &PhysicsWorld, out: &mut Vec<(u32, Pose)>) {
    for id in world.empty_node_entity_ids() {
        // Must use empty_pose_for — mesh_pose_for requires meshes[] and dropped all Empties
        // (s-736: ObjectRoot / view / render never reached client Frame on full-scan).
        let Some((t, q)) = world.empty_pose_for(id) else {
            continue;
        };
        let pose = pose_with_trs(t, q, world.scale_for(id), world.color_for(id));
        if pose_trs_finite(&pose) {
            out.push((id, pose));
        }
    }
}

fn fill_wire_poses_from_sim(
    world: &PhysicsWorld,
    occupied: &[Option<String>],
    slot_count: usize,
    holders: &mut Vec<u32>,
    out: &mut Vec<(u32, Pose)>,
) {
    out.clear();
    append_mesh_poses_from_sim(world, out);
    append_empty_node_poses_from_sim(world, out);
    for (slot, occupied_sub) in occupied.iter().enumerate().take(slot_count) {
        if occupied_sub.is_some() {
            out.push((
                PhysicsWorld::user_root_entity_id(slot),
                user_root_pose_from_sim(world, slot),
            ));
        }
    }
    // O(slots): grab → box index → wire holder (avoid O(boxes×slots)).
    holders.clear();
    holders.resize(world.boxes.len(), alchemy_protocol::ENTITY_HOLDER_NONE);
    for slot in 0..slot_count {
        if let Some(box_idx) = world.grabbed_box_index(slot) {
            if box_idx < holders.len() {
                holders[box_idx] = alchemy_protocol::entity_holder_from_slot(slot as u8);
            }
        }
    }
    for (i, (&entity_id, &holder)) in world
        .boxes
        .entity_ids
        .iter()
        .zip(holders.iter())
        .enumerate()
    {
        let mut pose = box_pose_from_sim(world, i);
        pose.holder = holder;
        out.push((entity_id, pose));
    }
}

/// Frame `acked_intent_seq` from the same Presence snapshot as loco/grab overlays.
fn fill_acked_intent_seq_from_overlays(
    by_slot: &[crate::presence::PoseOverride],
    occupied: &[Option<String>],
    slot_count: usize,
    out: &mut Vec<u64>,
) {
    out.clear();
    out.resize(slot_count, 0);
    for (slot, occupied_sub) in occupied.iter().enumerate().take(slot_count) {
        if occupied_sub.is_some() {
            out[slot] = by_slot[slot].applied_intent_seq;
        }
    }
}

fn user_root_pose_from_sim(world: &PhysicsWorld, slot: usize) -> Pose {
    let id = PhysicsWorld::user_root_entity_id(slot);
    let (t, q) = world.user_root_pose(slot);
    pose_with_trs(t, q, world.scale_for(id), world.color_for(id))
}

fn box_pose_from_sim(world: &PhysicsWorld, index: usize) -> Pose {
    let id = world.boxes.entity_ids[index];
    let (t, q) = world.box_pose(index);
    pose_with_trs(t, q, world.scale_for(id), world.color_for(id))
}

/// Where overlay-despawn resync requests go (P2-6). Tests record instead of starting HTTP.
enum ResyncSink {
    Worker,
    #[cfg(test)]
    Recorded(Vec<(u32, u32)>),
}

/// Owns one physics tick's mutable state (x0099).
///
/// Latch / epoch fields stay private; construct via [`HostLoop::new`].
pub(crate) struct HostLoop {
    physics: PhysicsWorld,
    outbound: Arc<OutboundHub>,
    publish_stats: Arc<PublishStats>,
    presence: Arc<Mutex<PresenceIntents>>,
    sessions: Arc<Mutex<SessionTable>>,
    intent_rates: Arc<Mutex<IntentRateLimiter>>,
    publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    spawn_inbox: SpawnInbox,
    despawn_inbox: DespawnInbox,
    /// Resync worker → this loop (P2-6): re-fetched world scene after a lost overlay despawn.
    despawn_resync_tx: std::sync::mpsc::Sender<inventory_despawn::ReadyDespawn>,
    resync_sink: ResyncSink,
    /// Abandoned overlay-despawn resyncs awaiting a later install (P2-4); shared with metrics.
    overlay_resync: Arc<host_server::metrics::OverlayResyncTracker>,
    live_inbox: crate::live_edit::LiveEditInbox,
    live_edit: crate::live_edit::SharedLiveEdit,
    /// Queued this tick; tip/Commit after barrier Ok (None in unit tests).
    live_commit: Option<crate::live_edit::LiveCommitPublisher>,
    live_awaiting_barrier: Vec<crate::live_edit::ReadyLiveEdit>,
    shared_scene: Arc<RwLock<RoomScene>>,
    force_reseal: Arc<AtomicBool>,
    /// World base URL for rare overlay DELETE compensate after XPBD refuse.
    world_url: String,
    http_auth: SharedHostHttpAuth,
    dt: f32,
    physics_steps: u64,
    physics_steps_logged: u64,
    /// Previous tick was allowed to publish (resume catch-up latch).
    was_publishing: bool,
    manifest_bytes: Vec<u8>,
    manifest_revision: u64,
    manifest_epoch: u64,
    last_manifest: Instant,
    last_presence: Instant,
    last_presence_rev: u64,
    last_publish_denied_log: Instant,
    last_log: Instant,
    /// Reused holder fill scratch (x00af · avoid per-tick `Vec` alloc).
    holder_scratch: Vec<u32>,
    /// Reused ack fill scratch (cleared/filled each tick; swapped into Frame / last_wire).
    acked_scratch: Vec<u64>,
    /// Last ack published with a pose sample (mid-net removes must not advance alone).
    last_wire_acked: Vec<u64>,
    /// `sim_tick` paired with [`Self::last_wire_acked`] / last pose sample.
    last_wire_sim_tick: u64,
    /// Room id for `…/sim_state` export (x00b0).
    room_id: String,
    /// Shared with sim_state queryable; refreshed each physics tick.
    sim_state_cache: Arc<Mutex<Option<SimState>>>,
    /// Shared Dual-AST runtime state for planned-handover export (S24).
    dual_ast_cache: Arc<Mutex<alchemy_shared_sim::DualAstRuntimeState>>,
    /// Inspector POS volatile scrub → Frame overlay (x012a).
    scrub_overlays: SharedScrubOverlays,
    /// Per-slot active physical-Grab SoftLease `(grabbed_entity_id, actor_id)` (S14).
    slot_grab_leases: Vec<Option<(u32, u64)>>,
    /// Reused scratch buffer for draining stale Grab SoftLeases on slot shrink (zero-alloc · S14).
    stale_grab_leases_scratch: Vec<(u32, u64)>,
    /// Deterministic sandboxed Dual-AST reactive logic kernel (S15).
    dual_ast: alchemy_shared_sim::DualAstKernel,
    /// Reused scratch buffers for Dual-AST Ring 1 / Ring 2 effect dispatch (zero-alloc · S15).
    logic_r1_scratch: Vec<alchemy_shared_sim::LogicEffect>,
    logic_r2_scratch: Vec<(u32, Option<f32>, Option<f32>)>,
    logic_visual_overrides_scratch: Vec<alchemy_protocol::VolatileVisualOverride>,
    logic_ops_scratch: Vec<alchemy_protocol::EditOp>,
}

/// Wiring inputs for [`HostLoop::new`] (boot-owned arcs / inboxes / initial manifest).
pub(crate) struct HostLoopParts {
    pub physics: PhysicsWorld,
    pub outbound: Arc<OutboundHub>,
    pub publish_stats: Arc<PublishStats>,
    pub presence: Arc<Mutex<PresenceIntents>>,
    pub sessions: Arc<Mutex<SessionTable>>,
    pub intent_rates: Arc<Mutex<IntentRateLimiter>>,
    pub publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    pub spawn_inbox: SpawnInbox,
    pub despawn_inbox: DespawnInbox,
    pub despawn_resync_tx: std::sync::mpsc::Sender<inventory_despawn::ReadyDespawn>,
    /// When `None`, HostLoop allocates a fresh tracker (unit tests).
    pub overlay_resync: Option<Arc<host_server::metrics::OverlayResyncTracker>>,
    pub live_inbox: crate::live_edit::LiveEditInbox,
    pub live_edit: crate::live_edit::SharedLiveEdit,
    /// Production: `Some(publisher)`. Unit tests may leave `None` (no reject/accept put).
    pub live_commit: Option<crate::live_edit::LiveCommitPublisher>,
    pub shared_scene: Arc<RwLock<RoomScene>>,
    pub force_reseal: Arc<AtomicBool>,
    pub world_url: String,
    pub http_auth: SharedHostHttpAuth,
    pub dt: f32,
    pub manifest_bytes: Vec<u8>,
    pub manifest_revision: u64,
    pub manifest_epoch: u64,
    pub last_manifest: Instant,
    pub last_presence: Instant,
    pub last_presence_rev: u64,
    pub last_publish_denied_log: Instant,
    /// Resume physics step counter after planned handover (x00b0); default 0.
    pub resume_sim_tick: u64,
    pub room_id: String,
    pub sim_state_cache: Arc<Mutex<Option<SimState>>>,
    pub dual_ast_cache: Arc<Mutex<alchemy_shared_sim::DualAstRuntimeState>>,
    pub initial_dual_ast_state: Option<alchemy_shared_sim::DualAstRuntimeState>,
    pub scrub_overlays: SharedScrubOverlays,
}

impl HostLoop {
    pub(crate) fn new(parts: HostLoopParts) -> Self {
        Self {
            physics: parts.physics,
            outbound: parts.outbound,
            publish_stats: parts.publish_stats,
            presence: parts.presence,
            sessions: parts.sessions,
            intent_rates: parts.intent_rates,
            publish_snapshot: parts.publish_snapshot,
            spawn_inbox: parts.spawn_inbox,
            despawn_inbox: parts.despawn_inbox,
            despawn_resync_tx: parts.despawn_resync_tx,
            resync_sink: ResyncSink::Worker,
            overlay_resync: parts
                .overlay_resync
                .unwrap_or_else(host_server::metrics::OverlayResyncTracker::new_shared),
            live_inbox: parts.live_inbox,
            live_edit: parts.live_edit,
            live_commit: parts.live_commit,
            live_awaiting_barrier: Vec::new(),
            shared_scene: parts.shared_scene,
            force_reseal: parts.force_reseal,
            world_url: parts.world_url,
            http_auth: parts.http_auth,
            dt: parts.dt,
            physics_steps: parts.resume_sim_tick,
            physics_steps_logged: 0,
            was_publishing: true,
            manifest_bytes: parts.manifest_bytes,
            manifest_revision: parts.manifest_revision,
            manifest_epoch: parts.manifest_epoch,
            last_manifest: parts.last_manifest,
            last_presence: parts.last_presence,
            last_presence_rev: parts.last_presence_rev,
            last_publish_denied_log: parts.last_publish_denied_log,
            last_log: Instant::now(),
            holder_scratch: Vec::new(),
            acked_scratch: Vec::new(),
            last_wire_acked: Vec::new(),
            last_wire_sim_tick: parts.resume_sim_tick,
            room_id: parts.room_id,
            sim_state_cache: parts.sim_state_cache,
            dual_ast_cache: parts.dual_ast_cache,
            scrub_overlays: parts.scrub_overlays,
            slot_grab_leases: Vec::new(),
            stale_grab_leases_scratch: Vec::new(),
            dual_ast: {
                let mut k = alchemy_shared_sim::DualAstKernel::new();
                if let Some(st) = parts.initial_dual_ast_state {
                    k.import_runtime_state(st);
                }
                k
            },
            logic_r1_scratch: Vec::new(),
            logic_r2_scratch: Vec::new(),
            logic_visual_overrides_scratch: Vec::new(),
            logic_ops_scratch: Vec::new(),
        }
    }

    /// Run one physics tick. Caller owns sleep / lateness scheduling.
    ///
    /// Last tick Sheet→Arena sync sample for HostMetrics (x0116).
    ///
    /// `(ran, duration_us, rows)` — observe only when `ran` is true (idle skip excluded).
    pub(crate) fn last_sheet_arena_sync(&self) -> (bool, u64, u32) {
        (
            self.physics.last_sheet_arena_sync_ran,
            self.physics.last_sheet_arena_sync_us,
            self.physics.last_sheet_arena_sync_rows,
        )
    }

    /// Evaluate sandboxed Dual-AST reactive Logic and apply Ring 1 / Ring 2 effects (S15/S24).
    fn step_dual_ast(&mut self) {
        self.logic_r1_scratch.clear();
        self.logic_r2_scratch.clear();
        self.logic_visual_overrides_scratch.clear();
        self.logic_ops_scratch.clear();

        let broadcast_tip = {
            let mut led = match self.live_edit.lock() {
                Ok(g) => g,
                Err(_) => {
                    log::error!("LiveEditLedger poisoned on Dual-AST tick; aborting host");
                    std::process::exit(78);
                }
            };
            let split = self.dual_ast.step_split(led.store(), self.dt);
            for eff in split.ring2 {
                match eff {
                    alchemy_shared_sim::VolatileRing2Effect::SetEntityTransformDelta {
                        entity_id,
                        delta_pos_y,
                        delta_yaw_rad,
                    } => {
                        self.logic_r2_scratch
                            .push((*entity_id, *delta_pos_y, *delta_yaw_rad));
                    }
                    // S24: Ring 2 volatile light/emissive overrides bypass Ring 1 CRDT and are
                    // delivered over `RenderFrame.visual_overrides` without bumping `scene_rev`.
                    alchemy_shared_sim::VolatileRing2Effect::SetLightIntensityOverride {
                        component_id,
                        intensity,
                    } => {
                        if intensity.is_finite() {
                            self.logic_visual_overrides_scratch.push(
                                alchemy_protocol::VolatileVisualOverride {
                                    component_id: *component_id,
                                    kind: 1,
                                    v0: *intensity,
                                    v1: 0.0,
                                    v2: 0.0,
                                },
                            );
                        }
                    }
                    alchemy_shared_sim::VolatileRing2Effect::SetMaterialEmissiveOverride {
                        component_id,
                        emissive_rgb,
                    } => {
                        if emissive_rgb.iter().all(|v| v.is_finite()) {
                            self.logic_visual_overrides_scratch.push(
                                alchemy_protocol::VolatileVisualOverride {
                                    component_id: *component_id,
                                    kind: 2,
                                    v0: emissive_rgb[0],
                                    v1: emissive_rgb[1],
                                    v2: emissive_rgb[2],
                                },
                            );
                        }
                    }
                }
            }
            for eff in split.ring1 {
                self.logic_r1_scratch.push(eff.to_logic_effect());
            }
            for eff in &self.logic_r1_scratch {
                if let Some(op) = led.apply_logic_ring1_effect(eff) {
                    self.logic_ops_scratch.push(op);
                }
            }
            if !self.logic_ops_scratch.is_empty() {
                let commit = if let Some(ref pubber) = self.live_commit {
                    pubber.make_host_ops_commit(&self.logic_ops_scratch)
                } else {
                    alchemy_protocol::EditCommit {
                        accepted: true,
                        ops: self.logic_ops_scratch.clone(),
                        ..Default::default()
                    }
                };
                Some(led.bump_tip_sign_and_log(commit))
            } else {
                None
            }
        };

        if let Some(signed) = broadcast_tip {
            if let Some(ref pubber) = self.live_commit {
                pubber.put_signed_commit(&signed);
            }
            self.logic_ops_scratch.clear();
        }

        if !self.logic_r2_scratch.is_empty() {
            for &(eid, dy, yaw) in &self.logic_r2_scratch {
                let _ = self.physics.queue_logic_transform_delta(eid, dy, yaw);
            }
        }
    }

    /// `now` is the **publish-gate clock**. Pass the pre-sleep sample (legacy contract) so
    /// hard-expiry does not advance by up to one physics period relative to pre-x0099.
    pub(crate) fn tick(&mut self, now: Instant) {
        // SoftLease + Trash GC clock (x00e2 / S13); independent of tip / scene_rev.
        let host_epoch = self
            .publish_snapshot
            .read()
            .map(|g| g.host_generation)
            .unwrap_or(0);
        let gc_doomed = match self.live_edit.lock() {
            Ok(mut led) => {
                led.host_epoch = host_epoch;
                led.advance_lease_tick()
            }
            Err(_) => {
                log::error!("LiveEditLedger poisoned on SoftLease tick; aborting host");
                std::process::exit(78);
            }
        };
        for eid in gc_doomed {
            self.physics.drop_trashed_backup(eid);
        }
        // P2-4: abandoned overlay-despawn resyncs vs current shared view (later install).
        let _ = inventory_despawn::reconcile_abandoned_overlay_resync(
            &self.shared_scene,
            &self.live_edit,
            &self.force_reseal,
            &self.overlay_resync,
            |id| self.physics.despawn_mesh_entity(id),
        );
        // x00b1: restore in-flight bits from empty/fail puts before this tick's absorb.
        {
            let mut q = self
                .publish_stats
                .wire_dirty_restores
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !q.is_empty() {
                let masks: Vec<_> = q.drain(..).collect();
                drop(q);
                self.physics.restore_wire_dirty_inflight_bits(masks);
            }
        }
        if let Some(ready) = self.spawn_inbox.try_recv() {
            let blake3 = ready.entry.blake3.clone();
            let entry_flags = ready.entry.flags;
            let entry_color = [
                ready.entry.r,
                ready.entry.g,
                ready.entry.b,
                if ready.entry.a == 0.0 {
                    1.0
                } else {
                    ready.entry.a
                },
            ];
            let entry_id = ready.entry.entity_id;
            let entry_blake3 = ready.entry.blake3.clone();
            let entry = ready.entry.clone();
            let edit_proposal = ready.edit_proposal.clone();
            // overlay_entity_ids already set at CAS success (listener / edit-lane).
            match inventory_spawn::apply_ready_spawn(
                ready,
                &self.shared_scene,
                &self.force_reseal,
                |e| self.physics.spawn_mesh_entry(e),
            ) {
                Ok(out) if out.scene_applied && out.physics_ok => {
                    self.finish_spawn_physics_ok(
                        entry_id,
                        entry_flags,
                        entry_color,
                        entry_blake3,
                        &blake3,
                        edit_proposal.as_ref(),
                    );
                }
                Ok(out) if out.scene_applied => {
                    let _ = self.physics.despawn_mesh_entity(entry_id);
                    self.spawn_compensate_overlay_async(entry_id);
                    self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                    log::warn!(
                        "spawn rolled back entity_id={} blake3={} (xpbd refused; overlay compensate DELETE; reject APPLY if edit)",
                        out.entity_id,
                        &blake3[..8.min(blake3.len())]
                    );
                }
                Ok(out) => {
                    // Stale Ready scene: a newer install may already include this entity.
                    let present = self
                        .shared_scene
                        .read()
                        .map(|s| s.entries.iter().any(|e| e.entity_id == entry_id))
                        .unwrap_or(false);
                    match inventory_spawn::stale_spawn_followup(present) {
                        inventory_spawn::StaleSpawnFollowup::PhysicsOnly => {
                            let physics_ok = self.physics.spawn_mesh_entry(&entry);
                            if physics_ok {
                                self.finish_spawn_physics_ok(
                                    entry_id,
                                    entry_flags,
                                    entry_color,
                                    entry_blake3,
                                    &blake3,
                                    edit_proposal.as_ref(),
                                );
                                log::info!(
                                    "spawn applied entity_id={} blake3={} (stale Ready; shared already had entry; xpbd only)",
                                    out.entity_id,
                                    &blake3[..8.min(blake3.len())]
                                );
                            } else {
                                self.spawn_compensate_overlay_async(entry_id);
                                self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                                log::warn!(
                                    "spawn rolled back entity_id={} blake3={} (stale Ready; xpbd refused; compensate DELETE)",
                                    out.entity_id,
                                    &blake3[..8.min(blake3.len())]
                                );
                            }
                        }
                        inventory_spawn::StaleSpawnFollowup::CompensateDelete => {
                            self.spawn_compensate_overlay_async(entry_id);
                            self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                            log::warn!(
                                "spawn stale Ready entity_id={} blake3={} not in shared; compensate DELETE",
                                out.entity_id,
                                &blake3[..8.min(blake3.len())]
                            );
                        }
                    }
                }
                Err(err) => {
                    self.spawn_compensate_overlay_async(entry_id);
                    self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                    log::warn!("spawn apply failed (compensate DELETE): {err:#}");
                }
            }
        }

        if let Some(ready) = self.despawn_inbox.try_recv() {
            // Resync carries an owned re-fetched scene: handle it by value, never clone.
            let ready = match ready {
                inventory_despawn::ReadyDespawn {
                    entity_id,
                    prepare: inventory_despawn::DespawnPrepare::Resync { world, round },
                    ..
                } => {
                    self.handle_overlay_resync(entity_id, world, round);
                    None
                }
                other => Some(other),
            };
            if let Some(ready) = ready {
                let entity_id = ready.entity_id;
                let edit_proposal = ready.edit_proposal.clone();
                match &ready.prepare {
                    // x0110: sparse-first (Reparent 同型). Failed → tip reject、XPBD 未着手で
                    // SceneStore ↔ EpochSheet 存在集合が一致したまま。
                    inventory_despawn::DespawnPrepare::CanonicalHide => {
                        let despawn_out = match self.live_edit.lock() {
                            Ok(mut led) => led.note_live_despawn(entity_id),
                            Err(_) => {
                                log::error!(
                                    "LiveEditLedger poisoned on canonical despawn; aborting host"
                                );
                                std::process::exit(78);
                            }
                        };
                        match despawn_out {
                            crate::live_edit::NoteLiveDespawn::Failed => {
                                self.reject_edit_apply(edit_proposal.as_ref());
                                log::warn!(
                                "despawn canonical sparse Failed entity_id={entity_id}; no XPBD (existence unchanged)"
                            );
                            }
                            crate::live_edit::NoteLiveDespawn::Trashed { .. } => {
                                let physics_ok = self.physics.despawn_entity_to_trash(entity_id);
                                self.finish_despawn_accept(
                                    entity_id,
                                    physics_ok,
                                    false,
                                    edit_proposal.as_ref(),
                                );
                            }
                            crate::live_edit::NoteLiveDespawn::SessionRecycled => {
                                let physics_ok = self.physics.despawn_mesh_entity(entity_id);
                                self.finish_despawn_accept(
                                    entity_id,
                                    physics_ok,
                                    false,
                                    edit_proposal.as_ref(),
                                );
                            }
                        }
                    }
                    inventory_despawn::DespawnPrepare::Resync { .. } => {
                        // Taken by value before this match; unreachable by construction.
                        log::error!(
                            "despawn Resync reached the borrowed arm entity_id={entity_id}"
                        );
                    }
                    inventory_despawn::DespawnPrepare::Overlay { .. } => {
                        let compensate_entry = ready.compensate_entry.clone();
                        match inventory_despawn::apply_ready_despawn(
                            ready,
                            &self.shared_scene,
                            &self.force_reseal,
                            |id| self.physics.despawn_mesh_entity(id),
                        ) {
                            Ok(out) if out.scene_applied => {
                                self.finish_despawn_apply(
                                    entity_id,
                                    out.physics_ok,
                                    out.overlay_removed,
                                    edit_proposal.as_ref(),
                                    compensate_entry.as_ref(),
                                );
                            }
                            Ok(out) if out.overlay_removed => {
                                // World DELETE already done; shared may be newer without this id.
                                let still_present = self
                                    .shared_scene
                                    .read()
                                    .map(|s| s.entries.iter().any(|e| e.entity_id == entity_id))
                                    .unwrap_or(true);
                                if still_present {
                                    // World already deleted. Keep the overlay mark (so the ledger
                                    // path stays SessionRecycled, not a Save despawn) and converge
                                    // shared / Scene Store / XPBD on the re-fetched world (P2-6).
                                    self.reject_edit_apply(edit_proposal.as_ref());
                                    self.request_overlay_resync(entity_id, 0);
                                    log::warn!(
                                    "despawn overlay DELETE committed but shared still lists entity_id={}; reject APPLY + world resync queued (see inventory_despawn Non-guarantees)",
                                    entity_id
                                );
                                } else {
                                    let physics_ok = self.physics.despawn_mesh_entity(entity_id);
                                    self.finish_despawn_apply(
                                        entity_id,
                                        physics_ok,
                                        true,
                                        edit_proposal.as_ref(),
                                        compensate_entry.as_ref(),
                                    );
                                    log::info!(
                                    "despawn entity_id={} (stale install; shared already without row; xpbd+SessionRecycle)",
                                    entity_id
                                );
                                }
                            }
                            Ok(out) => {
                                self.reject_edit_apply(edit_proposal.as_ref());
                                log::warn!(
                                "despawn stale revision skipped entity_id={} (reject APPLY if edit)",
                                out.entity_id
                            );
                            }
                            Err(err) => {
                                self.reject_edit_apply(edit_proposal.as_ref());
                                log::warn!("despawn apply failed entity_id={entity_id}: {err:#}");
                            }
                        }
                    }
                }
            }
        }

        // x00b3: drain live Ready → FrameBridge. Tip/Commit only after barrier Ok.
        // On queue failure: LIFO-rollback + reject the failed op **and** the rest of
        // this drain (edit thread already applied them to the ledger; continuing
        // would desync SSoT vs FrameBridge on dependent Reparents).
        const LIVE_EDIT_DRAIN_MAX: usize = 8;
        debug_assert!(self.live_awaiting_barrier.is_empty());
        self.live_awaiting_barrier.clear();
        let mut batch = self.live_inbox.try_recv_n(LIVE_EDIT_DRAIN_MAX);
        let mut fail_at: Option<(usize, String, u32)> = None;
        // s-728: Create/Prefab/Batch may materialize empties after Attach SimPatches were
        // already drained (unmapped discard). Resync after successful spawn this tick.
        let mut procedural_box_resync = false;
        for (i, ready) in batch.iter().enumerate() {
            let queue_ok = match ready {
                crate::live_edit::ReadyLiveEdit::Reparent { op, .. } => self
                    .physics
                    .queue_live_reparent(op.child_entity_id, op.new_parent_entity_id),
                crate::live_edit::ReadyLiveEdit::SetField { ops, .. } => {
                    // x00f4: POS multi-op is verify-all-then-queue (no partial pending_pos).
                    self.physics.queue_live_set_field_ops(ops)
                }
                crate::live_edit::ReadyLiveEdit::Duplicate { plan, offset, .. } => {
                    self.physics.spawn_duplicate_subtree(plan, *offset)
                }
                crate::live_edit::ReadyLiveEdit::CreateNode {
                    entity_id,
                    parent_entity_id,
                    pose,
                    flags,
                    half_extent,
                    primitive_kind,
                    ..
                } => self.physics.spawn_created_node(
                    *entity_id,
                    *parent_entity_id,
                    *pose,
                    *flags,
                    *half_extent,
                    *primitive_kind,
                ),
                crate::live_edit::ReadyLiveEdit::RestoreFromTrash {
                    entity_id,
                    restore_parent,
                    ..
                } => self
                    .physics
                    .restore_trashed_entity(*entity_id, *restore_parent),
                crate::live_edit::ReadyLiveEdit::SpawnPrefab {
                    plan,
                    poses,
                    offset,
                    metas,
                    ..
                } => self
                    .physics
                    .spawn_prefab_subtree(plan, poses, *offset, metas),
                crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. } => {
                    Self::apply_batch_physics(&mut self.physics, physics_ops)
                }
            };
            if let Err(e) = queue_ok {
                // POS/ROT/SCALE Epoch hash miss → STALE (same vocabulary as FLAGS expected_hash).
                let reason = if matches!(e, "stale pose" | "stale rot" | "stale scale") {
                    alchemy_protocol::edit_reject::STALE_PRECONDITION
                } else {
                    alchemy_protocol::edit_reject::APPLY
                };
                fail_at = Some((i, e.to_string(), reason));
                break;
            }
            match ready {
                crate::live_edit::ReadyLiveEdit::CreateNode { .. }
                | crate::live_edit::ReadyLiveEdit::SpawnPrefab { .. } => {
                    procedural_box_resync = true;
                }
                // Only CreateNode materializes empties; Reparent/SetField-only batches skip.
                crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. }
                    if physics_ops.iter().any(|op| {
                        matches!(op, crate::live_edit::BatchPhysicsOp::CreateNode { .. })
                    }) =>
                {
                    procedural_box_resync = true;
                }
                _ => {}
            }
        }
        if let Some((fail_idx, err, reject_reason)) = fail_at {
            let reject_tail: Vec<_> = batch.split_off(fail_idx);
            let reject_n = reject_tail.len();
            let queued_n = batch.len();
            let tip = match self.live_edit.lock() {
                Ok(mut led) => {
                    // Policy: tip unchanged + reject even if some rollbacks fail
                    // (rollback_mirrors already logs; count surfaced here).
                    let mut rb_fail = 0usize;
                    for ready in reject_tail.iter().rev() {
                        if !led.rollback_mirrors(ready) {
                            rb_fail += 1;
                        }
                    }
                    if rb_fail > 0 {
                        log::warn!(
                            "live edit queue-fail rollback: {rb_fail}/{reject_n} compensating apply(s) failed; tip unchanged, reject still published"
                        );
                    }
                    led.tip
                }
                Err(_) => {
                    log::error!("LiveEditLedger poisoned on queue fail; aborting host");
                    std::process::exit(78);
                }
            };
            for ready in reject_tail.iter().rev() {
                if let crate::live_edit::ReadyLiveEdit::SpawnPrefab {
                    registered_world_ids,
                    ..
                } = ready
                {
                    for &eid in registered_world_ids.iter().rev() {
                        self.spawn_compensate_overlay_async(eid);
                    }
                }
            }
            let pubber = self.require_live_commit();
            // Only the failing head keeps the specific reason (e.g. STALE); the
            // rest of the abort tail were cancelled, not independently stale.
            for (j, ready) in reject_tail.iter().enumerate() {
                let reason = if j == 0 {
                    reject_reason
                } else {
                    alchemy_protocol::edit_reject::APPLY
                };
                pubber.publish_reject(ready.proposal(), reason, tip);
            }
            log::warn!(
                "live edit queue failed ({err}); LIFO rolled back {reject_n} drain op(s) + head reject reason={reject_reason} (tip={tip}; kept {queued_n} queued)"
            );
        }
        self.live_awaiting_barrier = batch;

        // x003d: credentials / seal live on the worker; physics reads gate + hard expiry.
        let pub_snap = read_publish_gate(&self.publish_snapshot, now);
        if !pub_snap.publish_allowed {
            // Keep `last_sent` as last wire view so resume can synthesize removes.
            self.was_publishing = false;
            if self.last_publish_denied_log.elapsed() >= Duration::from_secs(5) {
                log::warn!(
                    "publish paused (credential hard expiry or gate); physics continues, waiting for refresh"
                );
                self.last_publish_denied_log = Instant::now();
            }
        } else if let Some((epoch, rev, bytes)) =
            take_manifest_if_newer(&self.publish_snapshot, self.manifest_epoch)
        {
            self.manifest_bytes = bytes;
            self.manifest_revision = rev;
            self.manifest_epoch = epoch;
            let _ = self.outbound.submit_manifest(ManifestJob {
                bytes: self.manifest_bytes.clone(),
                revision: self.manifest_revision,
                epoch: self.manifest_epoch,
                reason: ManifestReason::Epoch,
            });
            self.last_manifest = Instant::now();
        } else if self.last_manifest.elapsed() >= MANIFEST_REPUBLISH {
            let _ = self.outbound.submit_manifest(ManifestJob {
                bytes: self.manifest_bytes.clone(),
                revision: self.manifest_revision,
                epoch: self.manifest_epoch,
                reason: ManifestReason::Republish,
            });
            self.last_manifest = Instant::now();
        }
        // Stays true across non-net ticks until catch-up runs on a net tick
        // (`was_publishing` is not cleared/set on mid-net).
        let resume_catchup = pub_snap.publish_allowed && !self.was_publishing;

        let tick_now = Instant::now();
        let host_generation = pub_snap.host_generation;
        let (by_slot, occupied, slot_count, presence_rev, presence_state, reclaimed, join_assist) = {
            let mut g = lock_or_fatal(&self.presence, "presence");
            let freed = g.drain_reclaims(tick_now, PRESENCE_SLOT_TTL);
            let join_assist = g.take_manifest_join_assist();
            (
                g.by_slot,
                g.occupied_sub.clone(),
                g.slot_count(),
                g.revision,
                g.to_presence_state(host_generation),
                freed,
                join_assist,
            )
        };
        // Same snapshot as loco/grab apply — fill scratch now; Frame uses this on net ticks.
        fill_acked_intent_seq_from_overlays(
            &by_slot,
            &occupied,
            slot_count,
            &mut self.acked_scratch,
        );

        for (entity_id, sub) in &reclaimed {
            let slot = (entity_id - crate::sim::USER_ROOT_ENTITY_FIRST) as usize;
            self.physics.release_slot(slot);
            if let Some(Some((held_eid, held_actor))) =
                self.slot_grab_leases.get_mut(slot).map(Option::take)
            {
                lock_or_fatal(&self.live_edit, "live_edit")
                    .release_grab_lease(held_eid, held_actor);
            }
            // Do not mutate `last_sent` here: it is the last wire view. Removals are
            // applied when removes are published, or wholesale on resume catch-up.
            if !sub.is_empty() {
                let removed = lock_or_fatal(&self.sessions, "sessions").remove_by_sub(sub);
                let mut rates = lock_or_fatal(&self.intent_rates, "intent_rate");
                rates.forget_sub(sub);
                rates.forget_session_pubs(&removed);
            }
        }

        if pub_snap.publish_allowed
            && (presence_rev != self.last_presence_rev
                || self.last_presence.elapsed() >= PRESENCE_REPUBLISH)
        {
            let republish = presence_rev == self.last_presence_rev;
            let _ = self.outbound.submit_presence(PresenceJob {
                state: presence_state,
                republish,
            });
            self.last_presence_rev = presence_rev;
            self.last_presence = Instant::now();
        }

        if pub_snap.publish_allowed && join_assist {
            let _ = self.outbound.submit_manifest(ManifestJob {
                bytes: self.manifest_bytes.clone(),
                revision: self.manifest_revision,
                epoch: self.manifest_epoch,
                reason: ManifestReason::JoinAssist,
            });
            self.last_manifest = Instant::now();
        }

        // S14: Grab ↔ SoftLease unified arbitration (subtree mutual exclusion).
        // Zero-alloc steady path; lock `live_edit` at most once per tick across all slots.
        self.stale_grab_leases_scratch.clear();
        if self.slot_grab_leases.len() > slot_count {
            self.stale_grab_leases_scratch
                .extend(self.slot_grab_leases.drain(slot_count..).flatten());
        } else if self.slot_grab_leases.len() < slot_count {
            self.slot_grab_leases.resize(slot_count, None);
        }
        // Check if any slot needs a fresh grab start check or release/renewal this tick.
        let renew_due = self.physics_steps.is_multiple_of(30);
        let mut need_live_edit_lock = !self.stale_grab_leases_scratch.is_empty();
        for (slot, (occupied_sub, &overlay)) in occupied
            .iter()
            .zip(by_slot.iter())
            .take(slot_count)
            .enumerate()
        {
            if occupied_sub.is_none() {
                if self.slot_grab_leases[slot].is_some() {
                    need_live_edit_lock = true;
                }
                continue;
            }
            if overlay.active {
                self.physics
                    .apply_user_intent(slot, overlay.x, overlay.y, overlay.z, self.dt);
            }
            let prev_held = self.physics.grab_entity_id(slot);
            if (prev_held.is_none() && overlay.grab && overlay.grab_entity_id != 0)
                || (prev_held.is_some() && (!overlay.grab || renew_due))
                || self.slot_grab_leases[slot].map(|(e, _)| e) != prev_held
            {
                need_live_edit_lock = true;
            }
        }

        if need_live_edit_lock {
            let mut led = lock_or_fatal(&self.live_edit, "live_edit");
            for (stale_eid, stale_actor) in self.stale_grab_leases_scratch.drain(..) {
                led.release_grab_lease(stale_eid, stale_actor);
            }
            for (slot, (occupied_sub, &overlay)) in occupied
                .iter()
                .zip(by_slot.iter())
                .take(slot_count)
                .enumerate()
            {
                let Some(sub) = occupied_sub.as_deref() else {
                    if let Some((prev_eid, prev_actor)) = self.slot_grab_leases[slot].take() {
                        led.release_grab_lease(prev_eid, prev_actor);
                    }
                    continue;
                };
                let actor_id = alchemy_shared_sim::actor_id_from_sub(sub);
                let prev_held = self.physics.grab_entity_id(slot);
                // s-736: +B ObjectRoot may still be Empty until Collider attach sync — promote now
                // so Intent GRAB is not silently dropped (client then Snap/host-reject).
                if overlay.grab
                    && prev_held.is_none()
                    && overlay.grab_entity_id != 0
                    && self
                        .physics
                        .entity_index_for_grab_diag(overlay.grab_entity_id)
                        .is_none()
                {
                    self.physics.sync_procedural_box_projection(led.store());
                }
                let allow_start = if overlay.grab
                    && prev_held.is_none()
                    && overlay.grab_entity_id != 0
                    && actor_id != 0
                {
                    led.grab_lease_allows(overlay.grab_entity_id, actor_id)
                } else {
                    true
                };
                self.physics.apply_grab_with_rot_gated(
                    slot,
                    overlay.grab,
                    overlay.grab_entity_id,
                    (overlay.aim_x, overlay.aim_y, overlay.aim_z),
                    overlay.grab_rot,
                    allow_start,
                );
                let now_held = self.physics.grab_entity_id(slot);
                let prev_lease = self.slot_grab_leases[slot];
                let next_lease = now_held
                    .filter(|_| actor_id != 0)
                    .map(|eid| (eid, actor_id));
                if prev_lease != next_lease {
                    if let Some((prev_eid, prev_actor)) = prev_lease {
                        led.release_grab_lease(prev_eid, prev_actor);
                    }
                    if let Some((eid, aid)) = next_lease {
                        if led.refresh_grab_lease(eid, aid).is_ok() {
                            self.slot_grab_leases[slot] = Some((eid, aid));
                        } else {
                            self.physics.release_grab_for_slot(slot);
                            self.slot_grab_leases[slot] = None;
                        }
                    } else {
                        self.slot_grab_leases[slot] = None;
                    }
                } else if renew_due {
                    if let Some((eid, aid)) = next_lease {
                        if !led.renew_held_grab_lease(eid, aid)
                            && led.refresh_grab_lease(eid, aid).is_err()
                        {
                            self.physics.release_grab_for_slot(slot);
                            self.slot_grab_leases[slot] = None;
                        }
                    }
                }
            }
        } else {
            // Fast steady path: no lease changes or TTL renewal needed this tick.
            for (slot, (occupied_sub, &overlay)) in occupied
                .iter()
                .zip(by_slot.iter())
                .take(slot_count)
                .enumerate()
            {
                if occupied_sub.is_none() {
                    continue;
                }
                self.physics.apply_grab_with_rot_gated(
                    slot,
                    overlay.grab,
                    overlay.grab_entity_id,
                    (overlay.aim_x, overlay.aim_y, overlay.aim_z),
                    overlay.grab_rot,
                    true,
                );
            }
        }
        // S15: run Dual-AST before step_dt on steady ticks (no uncommitted live barrier) so Ring 2
        // transform deltas go through apply_pending_inspector_pos -> step3_hierarchy_resolve ->
        // Arena publish -> MVCC wire dirty in canonical tick order.
        if self.live_awaiting_barrier.is_empty() {
            self.step_dual_ast();
        }
        // S26: drain any Ring 1 -> Ring 2 SimPatch diffs from SceneStore into SimArena
        // before stepping physics so SceneStore -> SimPatch -> SimArena stays live.
        let sim_patches = match self.live_edit.lock() {
            Ok(mut led) => led.drain_sim_patches(),
            Err(_) => {
                log::error!("LiveEditLedger poisoned before SimPatch drain; aborting host");
                std::process::exit(78);
            }
        };
        let mut needs_box_sync = false;
        if !sim_patches.is_empty() {
            let _ = self.physics.apply_sim_patches(&sim_patches);
            // s-715: empty→CuboidBoxes / grab mirror after Arena summary + procedural box patches.
            // s-735: SetParent / FreeSlot change exclusive ObjectRoot scope → demote/Size.
            needs_box_sync = sim_patches.iter().any(|p| {
                matches!(
                    p,
                    alchemy_shared_sim::SimPatch::SetAttachedBits { .. }
                        | alchemy_shared_sim::SimPatch::SetEnabledBits { .. }
                        | alchemy_shared_sim::SimPatch::SetProceduralBox { .. }
                        | alchemy_shared_sim::SimPatch::SetParent { .. }
                        | alchemy_shared_sim::SimPatch::FreeSlot { .. }
                )
            });
        }
        // s-728 / s-735: also resync after Create/Prefab spawn this tick, and while
        // Empties still await promote (Attach patches drained before entity_rows are
        // discarded with no retry). Polling uses `has_pending_procedural_box_empties`
        // so transform-only children under a projected ObjectRoot do not force O(scene)
        // every Live tick forever. Hierarchy edits still sync via SetParent/FreeSlot above.
        if needs_box_sync || procedural_box_resync {
            match self.live_edit.lock() {
                Ok(led) => self.physics.sync_procedural_box_projection(led.store()),
                Err(_) => {
                    log::error!(
                        "LiveEditLedger poisoned before procedural box sync; aborting host"
                    );
                    std::process::exit(78);
                }
            }
        } else if self.physics.has_empty_nodes() {
            // Cheap short-circuit: no Empties ⇒ no store-backed pending poll / lock.
            match self.live_edit.lock() {
                Ok(led) => {
                    if self.physics.has_pending_procedural_box_empties(led.store()) {
                        self.physics.sync_procedural_box_projection(led.store());
                    }
                }
                Err(_) => {
                    log::error!(
                        "LiveEditLedger poisoned before procedural empty poll; aborting host"
                    );
                    std::process::exit(78);
                }
            }
        }
        let barrier_ok = self.physics.step_dt(self.dt).is_ok();
        let awaiting = std::mem::take(&mut self.live_awaiting_barrier);
        if barrier_ok {
            if !awaiting.is_empty() {
                let mut led = match self.live_edit.lock() {
                    Ok(g) => g,
                    Err(_) => {
                        log::error!("LiveEditLedger poisoned after live barrier Ok; aborting host");
                        std::process::exit(78);
                    }
                };
                let mut signed_to_publish = Vec::with_capacity(awaiting.len());
                let mut scrub_clear = Vec::new();
                let mut logic_reanchor: Vec<(u32, u32)> = Vec::new();
                let mut logic_clear_subtrees: Vec<u32> = Vec::new();
                let mut drop_trash_backups = Vec::new();
                for ready in awaiting {
                    if let crate::live_edit::ReadyLiveEdit::Reparent {
                        proposal,
                        op,
                        prev_parent,
                        ..
                    } = &ready
                    {
                        led.note_reparent_undo(
                            &proposal.session_pub,
                            op.child_entity_id,
                            *prev_parent,
                            op.new_parent_entity_id,
                        );
                        logic_clear_subtrees.push(op.child_entity_id);
                    }
                    if let crate::live_edit::ReadyLiveEdit::SetField { ops, .. } = &ready {
                        for op in ops {
                            if alchemy_protocol::is_transform_field_id(op.field_id) {
                                scrub_clear.push(op.entity_id);
                                logic_reanchor.push((op.entity_id, op.field_id));
                            }
                        }
                    }
                    if let crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. } = &ready {
                        for pop in physics_ops {
                            match pop {
                                crate::live_edit::BatchPhysicsOp::SetField(op)
                                    if alchemy_protocol::is_transform_field_id(op.field_id) =>
                                {
                                    scrub_clear.push(op.entity_id);
                                    logic_reanchor.push((op.entity_id, op.field_id));
                                }
                                crate::live_edit::BatchPhysicsOp::Despawn {
                                    entity_id,
                                    to_trash: false,
                                    ..
                                } => {
                                    drop_trash_backups.push(*entity_id);
                                }
                                _ => {}
                            }
                        }
                    }
                    if let crate::live_edit::ReadyLiveEdit::Duplicate { plan, .. } = &ready {
                        let poses: Vec<alchemy_protocol::Entity> = plan
                            .remap
                            .entity_map
                            .iter()
                            .filter_map(|&(_, new_eid)| self.physics.wire_entity_pose(new_eid))
                            .collect();
                        led.confirm_duplicate_barrier(&plan.remap.entity_map, poses);
                    }
                    // SoftLease acquiring actor fixed on Ready (x00f3); not table re-lookup.
                    let unsigned = crate::live_edit::LiveCommitPublisher::make_accept_commit(
                        ready.proposal(),
                        ready.lease_holder_actor_id(),
                    );
                    signed_to_publish.push(led.bump_tip_sign_and_log(unsigned));
                }
                // Release `live_edit` before Zenoh puts and secondary locks (`scrub_overlays`).
                drop(led);
                let pubber = self.require_live_commit();
                for signed in &signed_to_publish {
                    pubber.put_signed_commit(signed);
                }
                for eid in drop_trash_backups {
                    self.physics.drop_trashed_backup(eid);
                    self.physics.clear_logic_base_pose(eid);
                }
                for eid in logic_clear_subtrees {
                    self.physics.clear_logic_base_pose(eid);
                }
                for (eid, field_id) in logic_reanchor {
                    self.physics.reanchor_logic_base_pose(eid, field_id);
                }
                if !scrub_clear.is_empty() {
                    if let Ok(mut overlays) = self.scrub_overlays.lock() {
                        overlays.clear_entities(scrub_clear);
                    }
                }
            }
        } else if !awaiting.is_empty() {
            let awaiting_n = awaiting.len();
            let tip = match self.live_edit.lock() {
                Ok(mut led) => {
                    // LIFO: same-child multi Reparent in one tick must unwind newest first.
                    // Tip stays put and reject is published even if compensating apply fails.
                    let mut rb_fail = 0usize;
                    for ready in awaiting.iter().rev() {
                        match ready {
                            crate::live_edit::ReadyLiveEdit::Duplicate { plan, .. } => {
                                self.physics
                                    .rollback_duplicate_entities(&plan.remap.entity_map);
                            }
                            crate::live_edit::ReadyLiveEdit::SpawnPrefab {
                                plan,
                                registered_world_ids,
                                ..
                            } => {
                                self.physics
                                    .rollback_duplicate_entities(&plan.remap.entity_map);
                                for &eid in registered_world_ids.iter().rev() {
                                    self.spawn_compensate_overlay_async(eid);
                                }
                            }
                            crate::live_edit::ReadyLiveEdit::CreateNode { entity_id, .. } => {
                                self.physics.rollback_created_node(*entity_id);
                            }
                            crate::live_edit::ReadyLiveEdit::RestoreFromTrash {
                                entity_id, ..
                            } => {
                                let _ = self.physics.despawn_entity_to_trash(*entity_id);
                            }
                            crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. } => {
                                Self::rollback_batch_physics(&mut self.physics, physics_ops);
                            }
                            _ => {}
                        }
                        if !led.rollback_mirrors(ready) {
                            rb_fail += 1;
                        }
                    }
                    if rb_fail > 0 {
                        log::warn!(
                            "live edit barrier-fail rollback: {rb_fail}/{awaiting_n} compensating apply(s) failed; tip unchanged, reject still published"
                        );
                    }
                    led.tip
                }
                Err(_) => {
                    log::error!("LiveEditLedger poisoned on barrier fail; aborting host");
                    std::process::exit(78);
                }
            };
            let pubber = self.require_live_commit();
            for ready in &awaiting {
                pubber.publish_reject(ready.proposal(), alchemy_protocol::edit_reject::APPLY, tip);
            }
            log::warn!(
                "live edit barrier failed; rolled back {awaiting_n} mirror(s) + reject APPLY (tip={tip})"
            );
        }
        self.physics_steps = self.physics_steps.wrapping_add(1);
        self.physics_steps_logged += 1;

        let remove_ids: Vec<u32> = reclaimed.iter().map(|(id, _)| *id).collect();

        if !self.physics_steps.is_multiple_of(PHYSICS_PER_NET) {
            // Still flush removes promptly when reclaim happens between net ticks.
            // Resume catch-up (with synthesized removes) waits for a net tick below.
            // sim_tick/ack stay pose-paired: last net-tick values (do not advance mid-net).
            if !remove_ids.is_empty()
                && pub_snap.publish_allowed
                && !resume_catchup
                && self.outbound.submit_frame(FrameSample {
                    poses: vec![],
                    removes: remove_ids,
                    resume_catchup: false,
                    publish_allowed: true,
                    removes_only: true,
                    host_time_ms: host_time_ms(),
                    sim_tick: self.last_wire_sim_tick,
                    acked_intent_seq: self.last_wire_acked.clone(),
                    dirty_authored: false,
                    dirty_inflight_mask: None,
                    scene_rev: self.live_edit.lock().map(|g| g.tip).unwrap_or(0),
                    visual_overrides: vec![],
                })
            {
                self.publish_stats
                    .coalesce_frames
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return;
        }

        // Pose sample only on net ticks (delta/encode/put live on zenoh-publish).
        // x0095: recycled scratch — worker / coalesce returns the Vec to the pool.
        // x00b1: mvcc + publish_allowed + !catchup → dirty-authored sample (else full scan).
        let mut all_poses = self.outbound.acquire_poses();
        let dirty_authored =
            pub_snap.publish_allowed && !resume_catchup && self.physics.uses_wire_dirty();
        let dirty_inflight_mask = if dirty_authored {
            self.physics
                .fill_wire_dirty_poses(&occupied, slot_count, &mut all_poses)
        } else {
            fill_wire_poses_from_sim(
                &self.physics,
                &occupied,
                slot_count,
                &mut self.holder_scratch,
                &mut all_poses,
            );
            None
        };
        // x012a: Inspector scrub preview → Frame only (never CRDT / SoftLease).
        if let Ok(mut overlays) = self.scrub_overlays.lock() {
            overlays.apply_to_poses(Instant::now(), &self.physics, &mut all_poses);
        }
        // Swap filled scratch into `last_wire_acked`; clone once for the Frame sample.
        std::mem::swap(&mut self.last_wire_acked, &mut self.acked_scratch);
        self.last_wire_sim_tick = self.physics_steps;
        let acked_intent_seq = self.last_wire_acked.clone();

        let live_tip = self.live_edit.lock().map(|g| g.tip).unwrap_or(0);
        if self.outbound.submit_frame(FrameSample {
            poses: all_poses,
            removes: remove_ids,
            resume_catchup,
            publish_allowed: pub_snap.publish_allowed,
            removes_only: false,
            host_time_ms: host_time_ms(),
            sim_tick: self.physics_steps,
            acked_intent_seq,
            dirty_authored,
            dirty_inflight_mask,
            scene_rev: live_tip,
            visual_overrides: self.logic_visual_overrides_scratch.clone(),
        }) {
            self.publish_stats
                .coalesce_frames
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // sim_state cache: every other net tick when publishing (~15Hz); avoid 60Hz rebuild.
        if pub_snap.publish_allowed && (self.physics_steps / PHYSICS_PER_NET).is_multiple_of(2) {
            self.refresh_sim_state_cache(pub_snap.host_generation);
        }
        // Catch-up flag is sticky in `coalesce_frame`; clearing local gate latch here is
        // safe even if this sample merges with a later `resume_catchup: false` tick.
        if resume_catchup && pub_snap.publish_allowed {
            self.was_publishing = true;
        }

        if self.last_log.elapsed() >= Duration::from_secs(1) {
            let (mx, my, mz) = self.physics.moving_translation();
            let mut roots = String::new();
            for (slot, occupied_sub) in occupied.iter().enumerate().take(slot_count) {
                if occupied_sub.is_none() {
                    continue;
                }
                let (ux, uy, uz) = self.physics.user_root_translation(slot);
                let eid = PhysicsWorld::user_root_entity_id(slot);
                let grab = self
                    .physics
                    .grab_entity_id(slot)
                    .map(|id| format!("grab={id}"))
                    .unwrap_or_else(|| "grab=-".into());
                if !roots.is_empty() {
                    roots.push(' ');
                }
                roots.push_str(&format!("root{eid}=({ux:.3},{uy:.3},{uz:.3}) {grab}"));
            }
            if roots.is_empty() {
                roots.push_str("user_roots=-");
            }
            let w = self.publish_stats.snapshot_and_reset();
            log::info!(
                "physics: steps={} coin=({mx:.3},{my:.3},{mz:.3}) {roots}; xpbd barriers={} pubs={} rows={}; delta: frames={} upsert_entities={} skipped_empty={} coalesce={} net_tick={} cell_ok={} cell_fail={} cell_skip={} lod_ok={} lod_fail={} lod_skip={}",
                self.physics_steps_logged,
                self.physics.barrier_ticks,
                self.physics.publishes,
                self.physics.entity_count(),
                w.publishes,
                w.upsert_entities,
                w.empty_delta_frames,
                w.coalesce_frames,
                w.net_tick,
                w.cell_ok,
                w.cell_fail,
                w.cell_skip,
                w.lod_ok,
                w.lod_fail,
                w.lod_skip,
            );
            self.physics_steps_logged = 0;
            self.last_log = Instant::now();
        }
    }

    fn refresh_sim_state_cache(&self, host_generation: u64) {
        let net_tick = self.physics_steps / PHYSICS_PER_NET;
        // S12: keep the 15Hz physics thread lock-free from `live_edit` and allocation-free
        // from full SceneStore cloning; `spawn_sim_state_queryable` attaches `scene_snapshot`
        // (including `duplicate_origins`) on demand only when a handover query arrives.
        let state = self.physics.export_sim_state(
            &self.room_id,
            host_generation,
            self.manifest_revision,
            self.physics_steps,
            net_tick,
        );
        match self.sim_state_cache.lock() {
            Ok(mut guard) => *guard = Some(state),
            Err(_) => {
                log::error!("sim_state_cache Mutex poisoned; aborting host-server");
                std::process::exit(78);
            }
        }
        match self.dual_ast_cache.lock() {
            Ok(mut guard) => *guard = self.dual_ast.export_runtime_state(),
            Err(_) => {
                log::error!("dual_ast_cache Mutex poisoned; aborting host-server");
                std::process::exit(78);
            }
        }
    }

    /// Production `main` always wires this; missing = miswire → fail-closed abort.
    fn require_live_commit(&self) -> &crate::live_edit::LiveCommitPublisher {
        match self.live_commit.as_ref() {
            Some(pubber) => pubber,
            None => {
                log::error!("live_commit publisher missing (miswire); aborting host");
                std::process::exit(78);
            }
        }
    }

    /// HTTP compensate off the physics tick via a single shared worker queue.
    fn spawn_compensate_overlay_async(&self, entity_id: u32) {
        enqueue_compensate_overlay_spawn_delete(
            self.world_url.clone(),
            self.room_id.clone(),
            self.http_auth.clone(),
            Arc::clone(&self.shared_scene),
            Arc::clone(&self.live_edit),
            Some(Arc::clone(&self.force_reseal)),
            entity_id,
        );
    }

    /// Apply a re-fetched world scene after a lost overlay despawn (P2-6); bounded re-fetch.
    fn handle_overlay_resync(&mut self, entity_id: u32, world: RoomScene, round: u32) {
        let world_revision = world.revision;
        match inventory_despawn::apply_overlay_resync(
            world,
            entity_id,
            &self.shared_scene,
            &self.live_edit,
            &self.force_reseal,
            |id| self.physics.despawn_mesh_entity(id),
        ) {
            Ok(inventory_despawn::ResyncOutcome::Removed { physics_removed }) => {
                let _ = self.overlay_resync.note_reconcile(entity_id);
                log::info!(
                    "despawn resync converged entity_id={entity_id} world_rev={world_revision} physics_removed={physics_removed}"
                );
            }
            Ok(inventory_despawn::ResyncOutcome::StillListed) => {
                log::warn!(
                    "despawn resync entity_id={entity_id}: world rev={world_revision} still lists the entity; keeping live state"
                );
            }
            Ok(inventory_despawn::ResyncOutcome::Superseded) => {
                match inventory_despawn::next_resync_round(round) {
                    Some(next) => self.request_overlay_resync(entity_id, next),
                    None => {
                        // Re-observe under one lock: credential_worker may have advanced
                        // `shared_scene` after `apply_overlay_resync` released its write guard.
                        // If the id is already gone, converge; if still listed, abandon at
                        // *that* revision (single snapshot — same rule as fallback_to_shared_view).
                        let decision = match self.shared_scene.write() {
                            Ok(guard) => {
                                let rev = guard.revision;
                                let listed = guard.entries.iter().any(|e| e.entity_id == entity_id);
                                Some((rev, listed))
                            }
                            Err(_) => None,
                        };
                        match decision {
                            Some((rev, true)) => inventory_despawn::abandon_overlay_resync(
                                entity_id,
                                "shared stayed newer than every fetched generation",
                                rev,
                                &self.overlay_resync,
                            ),
                            Some((_, false)) => {
                                match self.live_edit.lock() {
                                    Ok(mut led) => led.forget_world_absent_entity(entity_id),
                                    Err(_) => {
                                        log::error!("LiveEditLedger poisoned on resync abandon converge; aborting host");
                                        std::process::exit(78);
                                    }
                                }
                                let physics_removed = self.physics.despawn_mesh_entity(entity_id);
                                self.force_reseal
                                    .store(true, std::sync::atomic::Ordering::SeqCst);
                                let _ = self.overlay_resync.note_reconcile(entity_id);
                                log::info!(
                                    "despawn resync rounds exhausted but shared already lacks entity_id={entity_id}; converged physics_removed={physics_removed}"
                                );
                            }
                            None => inventory_despawn::abandon_overlay_resync(
                                entity_id,
                                "shared scene poisoned at abandon",
                                0,
                                &self.overlay_resync,
                            ),
                        }
                    }
                }
            }
            Err(err) => {
                // Only lock poisoning reaches here; every other HostLoop ledger/scene lock is fail-closed.
                log::error!("overlay despawn resync apply failed entity_id={entity_id}: {err:#}; aborting host");
                std::process::exit(78);
            }
        }
    }

    /// Queue a world re-fetch (HTTP off the physics thread); result returns via the despawn inbox.
    fn request_overlay_resync(&mut self, entity_id: u32, round: u32) {
        match &mut self.resync_sink {
            ResyncSink::Worker => inventory_despawn::enqueue_overlay_despawn_resync(
                self.world_url.clone(),
                self.room_id.clone(),
                self.http_auth.clone(),
                Arc::clone(&self.shared_scene),
                self.despawn_resync_tx.clone(),
                entity_id,
                round,
                Arc::clone(&self.overlay_resync),
            ),
            #[cfg(test)]
            ResyncSink::Recorded(requests) => requests.push((entity_id, round)),
        }
    }

    fn finish_spawn_physics_ok(
        &mut self,
        entry_id: u32,
        entry_flags: u32,
        entry_color: [f32; 4],
        entry_blake3: String,
        blake3: &str,
        edit_proposal: Option<&alchemy_protocol::EditProposal>,
    ) {
        let mut led = match self.live_edit.lock() {
            Ok(g) => g,
            Err(_) => {
                log::error!("LiveEditLedger poisoned after spawn apply Ok; aborting host");
                std::process::exit(78);
            }
        };
        if !led.note_spawn(entry_id, entry_flags, entry_color, entry_blake3) {
            drop(led);
            let _ = self.physics.despawn_mesh_entity(entry_id);
            self.spawn_compensate_overlay_async(entry_id);
            self.reject_spawn_apply(entry_id, edit_proposal);
            log::warn!(
                "spawn rolled back entity_id={} blake3={} (ledger note_spawn failed; reject APPLY if edit)",
                entry_id,
                &blake3[..8.min(blake3.len())]
            );
            return;
        }
        // overlay_entity_ids was set at CAS; a lost-race resync for a previous holder of the same
        // (world-reused) id may have forgotten it in between (P2-6) — restore only in that case.
        led.reassert_overlay_if_forgotten(entry_id);
        let signed_spawn_commit = edit_proposal.map(|proposal| {
            let unsigned = crate::live_edit::LiveCommitPublisher::make_accept_commit(proposal, 0);
            led.bump_tip_sign_and_log(unsigned)
        });
        drop(led);
        if let Some(signed) = signed_spawn_commit {
            self.require_live_commit().put_signed_commit(&signed);
        }
        log::info!(
            "spawn applied entity_id={} blake3={} (xpbd+overlay scene+reseal)",
            entry_id,
            &blake3[..8.min(blake3.len())]
        );
    }

    /// Apply all physics sub-ops of an atomic `ReadyLiveEdit::Batch` (S13).
    ///
    /// On any error, unwinds all already-applied physics mutations in reverse order and restores
    /// pending live queues to the pre-batch checkpoint so earlier accepted ops remain intact.
    fn apply_batch_physics(
        physics: &mut PhysicsWorld,
        ops: &[crate::live_edit::BatchPhysicsOp],
    ) -> Result<(), &'static str> {
        let checkpoint = physics.capture_live_pending_checkpoint();
        for (applied, op) in ops.iter().enumerate() {
            let res = match op {
                crate::live_edit::BatchPhysicsOp::Reparent(r) => {
                    physics.queue_live_reparent(r.child_entity_id, r.new_parent_entity_id)
                }
                crate::live_edit::BatchPhysicsOp::SetField(f) => {
                    physics.queue_live_set_field_ops(std::slice::from_ref(f))
                }
                crate::live_edit::BatchPhysicsOp::CreateNode {
                    entity_id,
                    parent_entity_id,
                    pose,
                    flags,
                    half_extent,
                    primitive_kind,
                } => physics.spawn_created_node(
                    *entity_id,
                    *parent_entity_id,
                    *pose,
                    *flags,
                    *half_extent,
                    *primitive_kind,
                ),
                crate::live_edit::BatchPhysicsOp::Despawn { entity_id, .. } => {
                    if physics.despawn_entity_to_trash(*entity_id) {
                        Ok(())
                    } else {
                        Err("batch despawn missing in physics")
                    }
                }
            };
            if let Err(err) = res {
                physics.restore_live_pending_checkpoint(checkpoint);
                Self::rollback_batch_physics(physics, &ops[..applied]);
                return Err(err);
            }
        }
        Ok(())
    }

    /// Compensating reverse rollback for immediate physics mutations (`CreateNode`/`Despawn`)
    /// performed by a `ReadyLiveEdit::Batch` (S13). Deferred pending queues (`Reparent`/`SetField`)
    /// are unwound by `restore_live_pending_checkpoint` (queue fail) or `abandon_live_pending`
    /// (barrier fail).
    fn rollback_batch_physics(
        physics: &mut PhysicsWorld,
        ops: &[crate::live_edit::BatchPhysicsOp],
    ) {
        for op in ops.iter().rev() {
            match op {
                crate::live_edit::BatchPhysicsOp::CreateNode { entity_id, .. } => {
                    physics.rollback_created_node(*entity_id);
                }
                crate::live_edit::BatchPhysicsOp::Despawn {
                    entity_id,
                    restore_parent,
                    ..
                } => {
                    let _ = physics.restore_trashed_entity(*entity_id, *restore_parent);
                }
                crate::live_edit::BatchPhysicsOp::Reparent(_)
                | crate::live_edit::BatchPhysicsOp::SetField(_) => {}
            }
        }
    }

    /// Tip Accept + log after sparse despawn already succeeded (canonical sparse-first).
    fn finish_despawn_accept(
        &self,
        entity_id: u32,
        physics_ok: bool,
        overlay_removed: bool,
        edit_proposal: Option<&alchemy_protocol::EditProposal>,
    ) {
        if let Some(proposal) = edit_proposal {
            let signed = {
                let mut led = match self.live_edit.lock() {
                    Ok(g) => g,
                    Err(_) => {
                        log::error!("LiveEditLedger poisoned on despawn accept; aborting host");
                        std::process::exit(78);
                    }
                };
                let unsigned =
                    crate::live_edit::LiveCommitPublisher::make_accept_commit(proposal, 0);
                led.bump_tip_sign_and_log(unsigned)
            };
            self.require_live_commit().put_signed_commit(&signed);
        }
        if physics_ok {
            if overlay_removed {
                log::info!("despawn applied entity_id={entity_id} (xpbd+overlay DELETE+reseal)");
            } else {
                log::info!(
                    "despawn applied entity_id={entity_id} (xpbd hide; canonical pending Save)"
                );
            }
        } else {
            log::warn!("despawn entity_id={entity_id} ledger ok but xpbd miss");
        }
    }

    fn finish_despawn_apply(
        &mut self,
        entity_id: u32,
        physics_ok: bool,
        overlay_removed: bool,
        edit_proposal: Option<&alchemy_protocol::EditProposal>,
        compensate_entry: Option<&alchemy_protocol::SceneEntry>,
    ) {
        let mut led = match self.live_edit.lock() {
            Ok(g) => g,
            Err(_) => {
                log::error!("LiveEditLedger poisoned after despawn apply Ok; aborting host");
                std::process::exit(78);
            }
        };
        let despawn_out = if overlay_removed {
            led.note_live_despawn_overlay_deleted(entity_id)
        } else {
            led.note_live_despawn(entity_id)
        };
        match despawn_out {
            crate::live_edit::NoteLiveDespawn::Trashed { .. }
            | crate::live_edit::NoteLiveDespawn::SessionRecycled => {
                let signed_despawn_commit = edit_proposal.map(|proposal| {
                    let unsigned =
                        crate::live_edit::LiveCommitPublisher::make_accept_commit(proposal, 0);
                    led.bump_tip_sign_and_log(unsigned)
                });
                drop(led);
                if let Some(signed) = signed_despawn_commit {
                    self.require_live_commit().put_signed_commit(&signed);
                }
                if physics_ok {
                    if overlay_removed {
                        log::info!(
                            "despawn applied entity_id={entity_id} (xpbd+overlay DELETE+reseal)"
                        );
                    } else {
                        log::info!(
                            "despawn applied entity_id={entity_id} (xpbd hide; canonical pending Save)"
                        );
                    }
                } else {
                    log::warn!("despawn entity_id={entity_id} ledger ok but xpbd miss");
                }
            }
            crate::live_edit::NoteLiveDespawn::Failed => {
                // x0110 overlay path: tip reject + restore XPBD from prepare snapshot
                // (shared may already lack the row after overlay DELETE / install).
                let sparse_live = led.contains_entity(entity_id);
                let needs_restore =
                    crate::live_edit::LiveEditLedger::despawn_failed_needs_physics_restore(
                        physics_ok,
                        sparse_live,
                    );
                drop(led);
                if needs_restore {
                    match compensate_entry {
                        Some(entry) => {
                            if self.physics.spawn_mesh_entry(entry) {
                                log::warn!(
                                    "despawn Failed: restored XPBD mesh entity_id={entity_id} (sparse still live)"
                                );
                            } else {
                                log::error!(
                                    "despawn Failed: XPBD restore refused entity_id={entity_id}; existence may skew"
                                );
                            }
                        }
                        None => {
                            log::error!(
                                "despawn Failed: sparse live but no compensate SceneEntry entity_id={entity_id}; cannot restore XPBD"
                            );
                        }
                    }
                }
                self.reject_edit_apply(edit_proposal);
                log::error!(
                    "despawn apply ok but live_edit trash failed entity_id={entity_id}; reject APPLY"
                );
            }
        }
    }

    /// Spawn apply failed: reject edit Commit if this was `…/edit` (tip unchanged).
    fn reject_spawn_apply(
        &self,
        entity_id: u32,
        proposal: Option<&alchemy_protocol::EditProposal>,
    ) {
        let tip = match self.live_edit.lock() {
            Ok(mut led) => {
                // No-op when entity was world-allocated (overlay CAS); keeps freelist tidy if reserved.
                led.release_reserved(entity_id);
                led.tip
            }
            Err(_) => {
                log::error!("LiveEditLedger poisoned on spawn reject; aborting host");
                std::process::exit(78);
            }
        };
        if let Some(proposal) = proposal {
            self.require_live_commit().publish_reject(
                proposal,
                alchemy_protocol::edit_reject::APPLY,
                tip,
            );
        }
    }

    /// Despawn apply failed: reject edit Commit if this was `…/edit` (tip unchanged).
    fn reject_edit_apply(&self, proposal: Option<&alchemy_protocol::EditProposal>) {
        let tip = match self.live_edit.lock() {
            Ok(led) => led.tip,
            Err(_) => {
                log::error!("LiveEditLedger poisoned on edit reject; aborting host");
                std::process::exit(78);
            }
        };
        if let Some(proposal) = proposal {
            self.require_live_commit().publish_reject(
                proposal,
                alchemy_protocol::edit_reject::APPLY,
                tip,
            );
        }
    }
}

#[cfg(test)]
impl HostLoop {
    fn presence_for_test(&self) -> &Arc<Mutex<PresenceIntents>> {
        &self.presence
    }

    fn outbound_for_test(&self) -> &Arc<OutboundHub> {
        &self.outbound
    }

    fn publish_snapshot_for_test(&self) -> &Arc<RwLock<HostPublishSnapshot>> {
        &self.publish_snapshot
    }

    fn resync_requests_for_test(&self) -> &[(u32, u32)] {
        match &self.resync_sink {
            ResyncSink::Recorded(requests) => requests,
            ResyncSink::Worker => &[],
        }
    }

    fn physics_for_test(&mut self) -> &mut PhysicsWorld {
        &mut self.physics
    }

    fn shared_scene_for_test(&self) -> &Arc<RwLock<RoomScene>> {
        &self.shared_scene
    }

    fn live_edit_for_test(&self) -> &crate::live_edit::SharedLiveEdit {
        &self.live_edit
    }

    fn physics_steps_for_test(&self) -> u64 {
        self.physics_steps
    }

    fn was_publishing_for_test(&self) -> bool {
        self.was_publishing
    }

    fn set_was_publishing_for_test(&mut self, v: bool) {
        self.was_publishing = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::{demo_entries_for_test, LocoMode};
    use alchemy_protocol::DEFAULT_MOVE_SPEED;

    #[test]
    fn manifest_query_reply_err_gate_and_empty() {
        assert_eq!(
            manifest_query_reply_err(false, b"sealed"),
            Some("manifest unavailable (credential hard expiry)")
        );
        assert_eq!(
            manifest_query_reply_err(true, b""),
            Some("manifest not ready")
        );
        assert_eq!(manifest_query_reply_err(true, b"sealed"), None);
    }

    #[test]
    fn read_manifest_query_snapshot_atomic_gate_and_bytes() {
        let snap = RwLock::new(HostPublishSnapshot {
            publish_allowed: true,
            hard_expire_at: None,
            hard_expire_wall_at: None,
            host_generation: 1,
            manifest_bytes: b"body".to_vec(),
            manifest_revision: 1,
            manifest_epoch: 0,
        });
        let (allowed, bytes) = read_manifest_query_snapshot(&snap, Instant::now());
        assert!(allowed);
        assert_eq!(bytes, b"body");

        {
            let mut g = snap.write().unwrap();
            g.publish_allowed = false;
            g.manifest_bytes = b"stale".to_vec();
        }
        let (allowed, bytes) = read_manifest_query_snapshot(&snap, Instant::now());
        assert!(!allowed);
        assert_eq!(bytes, b"stale");
        assert_eq!(
            manifest_query_reply_err(allowed, &bytes),
            Some("manifest unavailable (credential hard expiry)")
        );
    }

    fn test_loop(publish_allowed: bool) -> HostLoop {
        test_loop_with_despawn_inbox(publish_allowed, DespawnInbox::empty_for_test())
    }

    fn test_loop_with_despawn_inbox(
        publish_allowed: bool,
        despawn_inbox: DespawnInbox,
    ) -> HostLoop {
        test_loop_with_inboxes(
            publish_allowed,
            despawn_inbox,
            crate::live_edit::LiveEditInbox::empty_for_test(),
        )
    }

    fn test_loop_with_inboxes(
        publish_allowed: bool,
        despawn_inbox: DespawnInbox,
        live_inbox: crate::live_edit::LiveEditInbox,
    ) -> HostLoop {
        let entries = demo_entries_for_test();
        let physics = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, DEFAULT_MOVE_SPEED);
        let slots = physics.user_root_slot_count();
        let now = Instant::now();
        let mut host = HostLoop::new(HostLoopParts {
            physics,
            outbound: Arc::new(OutboundHub::new()),
            publish_stats: Arc::new(PublishStats::default()),
            presence: Arc::new(Mutex::new(PresenceIntents::with_slots(slots))),
            sessions: Arc::new(Mutex::new(SessionTable::default())),
            intent_rates: Arc::new(Mutex::new(IntentRateLimiter::new())),
            publish_snapshot: Arc::new(RwLock::new(HostPublishSnapshot {
                publish_allowed,
                hard_expire_at: None,
                hard_expire_wall_at: None,
                host_generation: 1,
                manifest_bytes: vec![1, 2, 3],
                manifest_revision: 1,
                manifest_epoch: 0,
            })),
            spawn_inbox: SpawnInbox::empty_for_test(),
            despawn_inbox,
            despawn_resync_tx: std::sync::mpsc::channel().0,
            overlay_resync: None,
            live_inbox,
            live_edit: crate::live_edit::new_shared_live_edit(),
            live_commit: None,
            shared_scene: Arc::new(RwLock::new(RoomScene {
                revision: 1,
                entries,
                locomotion: None,
                owner_sub: None,
                components: vec![],
            })),
            force_reseal: Arc::new(AtomicBool::new(false)),
            world_url: "http://127.0.0.1:9".into(),
            http_auth: SharedHostHttpAuth::new(
                "test-token".into(),
                alchemy_protocol::wire_crypto::generate_signing_key(),
                "test-sub".into(),
            ),
            dt: 1.0 / PHYSICS_HZ as f32,
            manifest_bytes: vec![1, 2, 3],
            manifest_revision: 1,
            manifest_epoch: 0,
            last_manifest: now,
            last_presence: now,
            last_presence_rev: 0,
            last_publish_denied_log: now - Duration::from_secs(60),
            resume_sim_tick: 0,
            room_id: "local".into(),
            sim_state_cache: Arc::new(Mutex::new(None)),
            dual_ast_cache: Arc::new(Mutex::new(
                alchemy_shared_sim::DualAstRuntimeState::default(),
            )),
            initial_dual_ast_state: None,
            scrub_overlays: crate::scrub::ScrubOverlayTable::shared(),
        });
        host.resync_sink = ResyncSink::Recorded(Vec::new());
        host
    }

    /// P2-6: after an overlay despawn lost the install race (shared still lists the id),
    /// the resync tick makes Scene Store, XPBD and the shared view agree on absence.
    #[test]
    fn overlay_resync_converges_scene_store_physics_and_shared_view() {
        let (tx, inbox) = DespawnInbox::pair();
        let mut host = test_loop_with_despawn_inbox(true, inbox);
        let entry = alchemy_protocol::SceneEntry {
            entity_id: 100,
            blake3: "bb".repeat(32),
            x: 1.0,
            y: 2.0,
            z: 3.0,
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
        };
        // Pre-race state: entity live everywhere, tracked as an overlay row.
        assert!(host.physics_for_test().spawn_mesh_entry(&entry));
        {
            let mut shared = host.shared_scene_for_test().write().unwrap();
            shared.revision = 6;
            shared.entries.push(entry.clone());
        }
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], entry.blake3.clone()));
            led.note_overlay_spawn(100);
        }
        // Re-fetched canonical scene: same generation, row gone.
        let mut world = host.shared_scene_for_test().read().unwrap().clone();
        world.entries.retain(|e| e.entity_id != 100);

        // Race: world DELETE committed (rev 6, no id 100) but shared already sits at rev 6
        // listing it → apply Rejects (stale install). Nothing converges yet, and the
        // overlay mark must survive so the ledger path later stays SessionRecycled.
        tx.send(inventory_despawn::ReadyDespawn {
            entity_id: 100,
            prepare: inventory_despawn::DespawnPrepare::Overlay {
                scene: world.clone(),
            },
            edit_proposal: None,
            compensate_entry: None,
        })
        .unwrap();
        host.tick(Instant::now());
        assert!(host
            .physics_for_test()
            .mesh_entity_ids()
            .any(|id| id == 100));
        assert!(host
            .shared_scene_for_test()
            .read()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.entity_id == 100));
        {
            let led = host.live_edit_for_test().lock().unwrap();
            assert!(led.contains_entity(100));
            assert!(led.is_overlay_entity(100), "mark kept until resync decides");
            assert!(!led.pending_despawns.contains(&100));
        }
        assert_eq!(host.resync_requests_for_test(), &[(100, 0)]);

        tx.send(inventory_despawn::ReadyDespawn {
            entity_id: 100,
            prepare: inventory_despawn::DespawnPrepare::Resync { world, round: 0 },
            edit_proposal: None,
            compensate_entry: None,
        })
        .unwrap();

        host.tick(Instant::now());

        assert!(!host
            .physics_for_test()
            .mesh_entity_ids()
            .any(|id| id == 100));
        assert!(!host
            .shared_scene_for_test()
            .read()
            .unwrap()
            .entries
            .iter()
            .any(|e| e.entity_id == 100));
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(!led.contains_entity(100));
        assert!(!led.is_overlay_entity(100));
        assert!(!led.pending_despawns.contains(&100));
    }

    /// P2-6: a shared view that stays newer than every fetched generation re-fetches a bounded
    /// number of rounds, then gives up without touching ledger / physics / shared.
    #[test]
    fn overlay_resync_superseded_rounds_are_bounded() {
        let (tx, inbox) = DespawnInbox::pair();
        let mut host = test_loop_with_despawn_inbox(true, inbox);
        {
            let mut shared = host.shared_scene_for_test().write().unwrap();
            shared.revision = 9;
            shared.entries.push(alchemy_protocol::SceneEntry {
                entity_id: 100,
                blake3: "bb".repeat(32),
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
            });
        }
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
            led.note_overlay_spawn(100);
        }
        for round in 0..inventory_despawn::MAX_RESYNC_ROUNDS {
            // Fetched generation (6) is older than shared (9) and cannot judge the row.
            let mut world = host.shared_scene_for_test().read().unwrap().clone();
            world.revision = 6;
            world.entries.retain(|e| e.entity_id != 100);
            tx.send(inventory_despawn::ReadyDespawn {
                entity_id: 100,
                prepare: inventory_despawn::DespawnPrepare::Resync { world, round },
                edit_proposal: None,
                compensate_entry: None,
            })
            .unwrap();
            host.tick(Instant::now());
        }
        assert_eq!(host.resync_requests_for_test(), &[(100, 1), (100, 2)]);
        assert_eq!(host.shared_scene_for_test().read().unwrap().revision, 9);
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(led.contains_entity(100) && led.is_overlay_entity(100));
        assert!(!led.pending_despawns.contains(&100));
        assert!(
            host.overlay_resync.outstanding_ids().contains(&100),
            "abandon must leave an observable outstanding id"
        );
    }

    /// P2-4: after bounded resync abandon, a later shared install that drops the id converges
    /// Scene Store / XPBD and clears the outstanding tracker.
    #[test]
    fn abandoned_overlay_resync_reconciles_when_later_install_drops_id() {
        let (tx, inbox) = DespawnInbox::pair();
        let mut host = test_loop_with_despawn_inbox(true, inbox);
        let entry = alchemy_protocol::SceneEntry {
            entity_id: 100,
            blake3: "bb".repeat(32),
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
        };
        assert!(host.physics_for_test().spawn_mesh_entry(&entry));
        {
            let mut shared = host.shared_scene_for_test().write().unwrap();
            shared.revision = 9;
            shared.entries.push(entry);
        }
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led.note_spawn_with_parent(100, 0, 0, [1.0; 4], String::new()));
            led.note_overlay_spawn(100);
        }
        for round in 0..inventory_despawn::MAX_RESYNC_ROUNDS {
            let mut world = host.shared_scene_for_test().read().unwrap().clone();
            world.revision = 6;
            world.entries.retain(|e| e.entity_id != 100);
            tx.send(inventory_despawn::ReadyDespawn {
                entity_id: 100,
                prepare: inventory_despawn::DespawnPrepare::Resync { world, round },
                edit_proposal: None,
                compensate_entry: None,
            })
            .unwrap();
            host.tick(Instant::now());
        }
        assert!(host.overlay_resync.outstanding_ids().contains(&100));

        // Later install: shared advances and drops the id (credential poll / newer scene).
        {
            let mut shared = host.shared_scene_for_test().write().unwrap();
            shared.revision = 10;
            shared.entries.retain(|e| e.entity_id != 100);
        }
        host.tick(Instant::now());

        assert!(!host.overlay_resync.outstanding_ids().contains(&100));
        assert!(!host
            .physics_for_test()
            .mesh_entity_ids()
            .any(|id| id == 100));
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(!led.contains_entity(100));
        assert!(!led.is_overlay_entity(100));
        assert!(!led.pending_despawns.contains(&100));
    }

    /// P2-6: a resync for the previous holder of a world-reused id may clear the overlay mark
    /// between CAS and physics apply; applying the new spawn must re-assert it.
    #[test]
    fn spawn_apply_reasserts_overlay_mark_lost_to_resync_of_reused_id() {
        let (tx, inbox) = SpawnInbox::pair();
        let mut host = test_loop(true);
        host.spawn_inbox = inbox;
        let entry = alchemy_protocol::SceneEntry {
            entity_id: 100,
            blake3: "cc".repeat(32),
            x: 1.0,
            y: 2.0,
            z: 3.0,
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
        };
        // CAS marked the new holder, then the old holder's resync forgot the id.
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            led.note_overlay_spawn(100);
            led.forget_world_absent_entity(100);
            assert!(!led.is_overlay_entity(100));
        }
        let mut scene = host.shared_scene_for_test().read().unwrap().clone();
        scene.revision += 1;
        scene.entries.push(entry.clone());
        tx.send(inventory_spawn::ReadySpawn {
            entry,
            scene,
            edit_proposal: None,
        })
        .unwrap();
        host.tick(Instant::now());
        assert!(host
            .physics_for_test()
            .mesh_entity_ids()
            .any(|id| id == 100));
        let led = host.live_edit_for_test().lock().unwrap();
        assert!(led.contains_entity(100));
        assert!(
            led.is_overlay_entity(100),
            "a live overlay row must stay on the overlay DELETE path"
        );
    }
    #[test]
    fn mid_net_reclaim_submits_removes_only() {
        let mut host = test_loop(true);
        let t0 = Instant::now();
        {
            let mut p = host.presence_for_test().lock().unwrap();
            assert_eq!(p.assign_or_lookup("alice", "j1", t0), Some(0));
            let entity = p.reclaim_sub("alice", "leave").expect("reclaim");
            assert_eq!(entity.0, PhysicsWorld::user_root_entity_id(0));
        }
        // First tick after boot is step 1 → mid-net (not multiple of PHYSICS_PER_NET).
        host.tick(t0);
        assert_eq!(host.physics_steps_for_test(), 1);
        let sample = host
            .outbound_for_test()
            .take_pending_frame_for_test()
            .expect("mid-net frame");
        assert!(sample.removes_only);
        assert!(sample.poses.is_empty());
        assert_eq!(sample.removes, vec![PhysicsWorld::user_root_entity_id(0)]);
        assert!(!sample.resume_catchup);
    }

    #[test]
    fn resume_catchup_sets_on_gate_restore() {
        let mut host = test_loop(false);
        host.set_was_publishing_for_test(false);
        let t0 = Instant::now();
        // Mid-net while gated: no frame (publish_allowed false).
        host.tick(t0);
        assert!(host
            .outbound_for_test()
            .take_pending_frame_for_test()
            .is_none());
        assert!(!host.was_publishing_for_test());

        {
            let mut snap = host.publish_snapshot_for_test().write().unwrap();
            snap.publish_allowed = true;
        }
        // Net tick (step 2): resume_catchup must be sticky on the sample, then latch clear.
        host.tick(t0 + Duration::from_millis(16));
        assert_eq!(host.physics_steps_for_test(), 2);
        let sample = host
            .outbound_for_test()
            .take_pending_frame_for_test()
            .expect("net frame");
        assert!(!sample.removes_only);
        assert!(sample.resume_catchup);
        assert!(sample.publish_allowed);
        assert!(host.was_publishing_for_test());
        assert!(!sample.poses.is_empty(), "net-tick must fill poses");
    }

    #[test]
    fn net_tick_acquire_fill_submit() {
        let mut host = test_loop(true);
        let t0 = Instant::now();
        host.tick(t0); // mid-net
        assert!(host
            .outbound_for_test()
            .take_pending_frame_for_test()
            .is_none());
        host.tick(t0 + Duration::from_millis(16)); // net
        let sample = host
            .outbound_for_test()
            .take_pending_frame_for_test()
            .expect("net frame");
        assert!(!sample.removes_only);
        assert!(!sample.resume_catchup);
        assert!(sample.publish_allowed);
        assert!(
            !sample.poses.is_empty(),
            "demo scene must produce mesh/box poses"
        );
    }

    #[test]
    fn s15_host_loop_dual_ast_switch_light_duplicate_and_door() {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{
            apply_duplicate_plan_sparse, export_subtree_prefab, remap_subtree_prefab,
            ComponentKind, ExternalRefPolicy, LogicNodeKind, LogicTargetOp, OpTimestamp, PropValue,
        };

        let mut host = test_loop(true);
        let t0 = Instant::now();
        let door_eid = host
            .physics_for_test()
            .boxes
            .entity_ids
            .first()
            .copied()
            .expect("default box entity for door");
        let door_initial_y = host
            .physics_for_test()
            .wire_entity_pose(door_eid)
            .expect("door pose")
            .y;

        // Build Parent(10) -> Switch(11, Logic 100) + Lamp(12, Light 200 disabled) + DoorSwitch(300 on door_eid).
        let (dup_switch_cid, dup_light_cid) = {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led.store_mut_for_test().seed_node(10, None));
            assert!(led.store_mut_for_test().seed_node(11, Some(10)));
            assert!(led.store_mut_for_test().seed_node(12, Some(10)));
            let _ = led.store_mut_for_test().seed_node(door_eid, None);

            assert!(led
                .apply_attach_component(12, 200, ComponentKind::Light)
                .is_success());
            assert!(led.apply_set_component_enabled(200, false).is_success());

            assert!(led
                .apply_attach_component(11, 100, ComponentKind::Logic)
                .is_success());
            assert!(led
                .apply_set_component_field(
                    100,
                    edit_field_id::LOGIC_KIND,
                    PropValue::U32(LogicNodeKind::Switch as u32),
                )
                .is_success());
            assert!(led
                .apply_set_component_field(
                    100,
                    edit_field_id::LOGIC_TARGET_ENTITY,
                    PropValue::EntityRef(12),
                )
                .is_success());
            assert!(led
                .apply_set_component_field(
                    100,
                    edit_field_id::LOGIC_TARGET_COMPONENT,
                    PropValue::ComponentRef(200),
                )
                .is_success());
            assert!(led
                .apply_set_component_field(
                    100,
                    edit_field_id::LOGIC_TARGET_OP,
                    PropValue::U32(LogicTargetOp::ToggleLight as u32),
                )
                .is_success());

            // Door Switch (300) driving MoveDoorY(+2.5m) on door_eid.
            assert!(led
                .apply_attach_component(door_eid, 300, ComponentKind::Logic)
                .is_success());
            assert!(led
                .apply_set_component_field(
                    300,
                    edit_field_id::LOGIC_KIND,
                    PropValue::U32(LogicNodeKind::Switch as u32),
                )
                .is_success());
            assert!(led
                .apply_set_component_field(
                    300,
                    edit_field_id::LOGIC_TARGET_ENTITY,
                    PropValue::EntityRef(door_eid),
                )
                .is_success());
            assert!(led
                .apply_set_component_field(
                    300,
                    edit_field_id::LOGIC_TARGET_OP,
                    PropValue::U32(LogicTargetOp::MoveDoorY as u32),
                )
                .is_success());
            assert!(led
                .apply_set_component_field(300, edit_field_id::LOGIC_VALUE_B, PropValue::F32(2.5))
                .is_success());

            // S11 Duplicate entire subtree(10) inside host LiveEditLedger.
            let prefab = export_subtree_prefab(led.store(), 10).expect("export subtree");
            let mut next_e = 500u32;
            let mut next_c = 5000u64;
            let plan = remap_subtree_prefab(
                &prefab,
                None,
                || {
                    let id = next_e;
                    next_e += 1;
                    Some(id)
                },
                || {
                    let id = next_c;
                    next_c += 1;
                    Some(id)
                },
                ExternalRefPolicy::Keep,
                OpTimestamp::new(led.store().max_lamport() + 1, 1),
            )
            .expect("remap duplicate");
            let dup_sw = plan
                .remap
                .component_map
                .iter()
                .find(|&&(o, _)| o == 100)
                .map(|&(_, n)| n)
                .unwrap();
            let dup_lt = plan
                .remap
                .component_map
                .iter()
                .find(|&&(o, _)| o == 200)
                .map(|&(_, n)| n)
                .unwrap();
            assert!(apply_duplicate_plan_sparse(led.store_mut_for_test(), &plan));
            (dup_sw, dup_lt)
        };

        // Tick 1: kernel initializes switch states; both lights stay OFF.
        host.tick(t0);
        {
            let led = host.live_edit_for_test().lock().unwrap();
            assert!(!led.store().component(200).unwrap().enabled);
            assert!(!led.store().component(dup_light_cid).unwrap().enabled);
        }

        // Pulse ORIGINAL switch (100): ONLY original Light(200) turns ON.
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led
                .apply_set_component_field(100, edit_field_id::LOGIC_PULSE, PropValue::U32(1))
                .is_success());
        }
        host.tick(t0 + Duration::from_millis(16));
        {
            let led = host.live_edit_for_test().lock().unwrap();
            assert!(led.store().component(200).unwrap().enabled);
            assert!(!led.store().component(dup_light_cid).unwrap().enabled);
        }

        // Pulse DUPLICATED switch: duplicated Light turns ON independently.
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led
                .apply_set_component_field(
                    dup_switch_cid,
                    edit_field_id::LOGIC_PULSE,
                    PropValue::U32(1),
                )
                .is_success());
        }
        host.tick(t0 + Duration::from_millis(32));
        {
            let led = host.live_edit_for_test().lock().unwrap();
            assert!(led.store().component(200).unwrap().enabled);
            assert!(led.store().component(dup_light_cid).unwrap().enabled);
        }

        // Pulse ORIGINAL switch again: ONLY original Light turns back OFF; duplicated stays ON.
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led
                .apply_set_component_field(100, edit_field_id::LOGIC_PULSE, PropValue::U32(2))
                .is_success());
        }
        host.tick(t0 + Duration::from_millis(48));
        {
            let led = host.live_edit_for_test().lock().unwrap();
            assert!(!led.store().component(200).unwrap().enabled);
            assert!(led.store().component(dup_light_cid).unwrap().enabled);
        }

        // Pulse Door switch (300): door entity lifts by +2.5m on Y axis.
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led
                .apply_set_component_field(300, edit_field_id::LOGIC_PULSE, PropValue::U32(1))
                .is_success());
        }
        host.tick(t0 + Duration::from_millis(64));
        let opened_y = host
            .physics_for_test()
            .wire_entity_pose(door_eid)
            .expect("door opened pose")
            .y;
        assert!(
            (opened_y - (door_initial_y + 2.5)).abs() < 0.05,
            "door should lift +2.5m: initial={door_initial_y}, opened={opened_y}"
        );
    }

    /// s-728: Attach patches drain before physics spawn; next tick with empty present must promote.
    ///
    /// Spawns via `physics.spawn_created_node` (not ReadyLiveEdit inbox) so unit tests stay
    /// free of Zenoh `LiveCommitPublisher` wiring required by the barrier-accept path.
    #[test]
    fn s728_host_loop_create_after_attach_promotes_grabbable_box() {
        use alchemy_shared_sim::ComponentKind;

        let mut host = test_loop(true);
        let t0 = Instant::now();
        // Content ids only — demo also has user-root rows above USER_ROOT_ENTITY_FIRST.
        let max_eid = demo_entries_for_test()
            .iter()
            .map(|e| e.entity_id)
            .filter(|&id| id < alchemy_protocol::USER_ROOT_ENTITY_FIRST)
            .max()
            .unwrap_or(0);

        let eid = {
            let mut led = host.live_edit_for_test().lock().unwrap();
            led.prepare_create_node(
                0,
                "Empty",
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
                max_eid,
            )
            .expect("prepare create")
        };

        // Attach while Create still only in SceneStore (physics not spawned).
        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led
                .apply_attach_component(eid, 9001, ComponentKind::BoxCollider)
                .is_success());
            assert!(led
                .apply_attach_component(eid, 9002, ComponentKind::Grabbable)
                .is_success());
        }
        // Drain patches with no entity_rows → discard (pre-s-728 stuck forever without resync).
        host.tick(t0);
        assert!(
            !host.physics_for_test().boxes.entity_ids.contains(&eid),
            "must not be in CuboidBoxes before Create spawn"
        );

        host.physics_for_test()
            .spawn_created_node(
                eid,
                0,
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn empty");
        assert!(host
            .physics_for_test()
            .empty_node_entity_ids()
            .contains(&eid));

        // s-728: empties remaining → host_loop resyncs even without fresh SimPatches.
        host.tick(t0 + Duration::from_millis(16));
        let phys = host.physics_for_test();
        assert!(
            !phys.empty_node_entity_ids().contains(&eid),
            "empty must promote after Create+resync"
        );
        let idx = phys
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == eid)
            .expect("promoted into boxes");
        assert!(phys.boxes.grabbable[idx]);
        assert!((phys.boxes.half_extents[idx] - 0.5).abs() < 1e-5);
    }

    /// s-728 happy path: Create spawn first, then Attach → patch sync (or empty resync) promotes.
    #[test]
    fn s728_host_loop_create_then_attach_promotes_grabbable_box() {
        use alchemy_shared_sim::ComponentKind;

        let mut host = test_loop(true);
        let t0 = Instant::now();
        let max_eid = demo_entries_for_test()
            .iter()
            .map(|e| e.entity_id)
            .filter(|&id| id < alchemy_protocol::USER_ROOT_ENTITY_FIRST)
            .max()
            .unwrap_or(0);

        let eid = {
            let mut led = host.live_edit_for_test().lock().unwrap();
            led.prepare_create_node(
                0,
                "Empty",
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
                max_eid,
            )
            .expect("prepare create")
        };

        host.physics_for_test()
            .spawn_created_node(
                eid,
                0,
                [1.0, 1.0, -1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                0,
                0.0,
                alchemy_protocol::primitive_kind::EMPTY,
            )
            .expect("spawn empty");
        host.tick(t0);
        assert!(host
            .physics_for_test()
            .empty_node_entity_ids()
            .contains(&eid));

        {
            let mut led = host.live_edit_for_test().lock().unwrap();
            assert!(led
                .apply_attach_component(eid, 9101, ComponentKind::BoxCollider)
                .is_success());
            assert!(led
                .apply_attach_component(eid, 9102, ComponentKind::Grabbable)
                .is_success());
        }
        host.tick(t0 + Duration::from_millis(16));
        let phys = host.physics_for_test();
        assert!(!phys.empty_node_entity_ids().contains(&eid));
        let idx = phys
            .boxes
            .entity_ids
            .iter()
            .position(|&id| id == eid)
            .expect("promoted into boxes");
        assert!(phys.boxes.grabbable[idx]);
    }
}
