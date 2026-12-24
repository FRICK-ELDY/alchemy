//! Physics tick owned by [`HostLoop`] (x0099 / P2-6).
//!
//! Guarantees: one physics tick's side effects live here (spawn/despawn → gate/manifest →
//! reclaim/Presence → intent → `step_dt` → mid-net/net submit → 1Hz log). Sleep / lateness
//! stay in `main`.
//! Non-guarantees: Zenoh put; credential HTTP; input gate; PROTOCOL_PIN / spatial UI.
//!
//! ## Submodules
//!
//! - `gate_pose`: publish gate / manifest query reads and Sim -> Wire pose projection helpers
//! - `tick`: `HostLoop::tick` and Dual-AST `step_dual_ast` execution
//! - `edit_apply`: SimState cache refresh, overlay resync, and Spawn/Despawn/Batch physics apply

mod edit_apply;
mod gate_pose;
mod tick;

#[cfg(test)]
mod tests;

pub(crate) use gate_pose::{
    manifest_query_reply_err, read_manifest_query_snapshot, read_publish_gate,
};

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use alchemy_protocol::SimState;
use host_server::intent_rate::IntentRateLimiter;
use host_server::room_token::{HostPublishSnapshot, RoomScene, SharedHostHttpAuth};
use host_server::session::SessionTable;

use crate::inventory_despawn::{self, DespawnInbox};
use crate::inventory_spawn::SpawnInbox;
use crate::network_worker::{OutboundHub, PublishStats};
use crate::presence::PresenceIntents;
use crate::scrub::SharedScrubOverlays;
use crate::sim::PhysicsWorld;

/// Shared with `main` sleep / startup log so `PHYSICS_HZ` (60Hz) and `NET_HZ` (30Hz) stay linked.
/// Canonical wire publish cadence is 30Hz (`…/frame*` FlatBuffers `FrameDelta`); internal physics
/// and Dual-AST tick at 60Hz (s-941).
pub(crate) const PHYSICS_HZ: u64 = 60;
pub(crate) const NET_HZ: u64 = 30;
/// Publish a network frame every N physics steps (`PHYSICS_HZ / NET_HZ`).
const PHYSICS_PER_NET: u64 = PHYSICS_HZ / NET_HZ;
const _: () = assert!(PHYSICS_HZ.is_multiple_of(NET_HZ));
const MANIFEST_REPUBLISH: Duration = Duration::from_secs(5);
const PRESENCE_REPUBLISH: Duration = Duration::from_secs(5);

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
    /// Last `SceneStore::component_projection_rev` reflected in `physics` (s-773).
    last_synced_component_projection_rev: u64,
    /// Reused scratch buffers for Dual-AST Ring 1 / Ring 2 effect dispatch (zero-alloc · S15 / s-910 / s-940 / s-1112).
    grabbed_entities_scratch: Vec<u32>,
    contact_targets_scratch: Vec<u32>,
    gaze_targets_scratch: Vec<u32>,
    contacted_entities_scratch: Vec<u32>,
    gazed_entities_scratch: Vec<u32>,
    logic_r1_scratch: Vec<(alchemy_shared_sim::LogicEffect, u32)>,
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
            last_synced_component_projection_rev: 0,
            grabbed_entities_scratch: Vec::new(),
            contact_targets_scratch: Vec::with_capacity(32),
            gaze_targets_scratch: Vec::with_capacity(32),
            contacted_entities_scratch: Vec::with_capacity(32),
            gazed_entities_scratch: Vec::with_capacity(32),
            logic_r1_scratch: Vec::new(),
            logic_r2_scratch: Vec::new(),
            logic_visual_overrides_scratch: Vec::new(),
            logic_ops_scratch: Vec::new(),
        }
    }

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
