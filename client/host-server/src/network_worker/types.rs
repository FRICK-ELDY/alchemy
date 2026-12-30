//! Network worker public types (x011a · host publish path).
//!
//! Guarantees: Pose / job / stats / config shapes match pre-split.
//! Non-guarantees: Prometheus; wire format changes.

use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{PresenceState, RenderFrame};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::coalesce::OutboundHub;
/// Host pose sample shared across physics → network (not a wire type).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub qx: f64,
    pub qy: f64,
    pub qz: f64,
    pub qw: f64,
    pub sx: f64,
    pub sy: f64,
    pub sz: f64,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
    /// Wire `Entity.holder` (0 = none, 1..=32 = slot+1 · x00af).
    pub holder: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum ManifestReason {
    Epoch,
    Republish,
    JoinAssist,
}

#[derive(Clone, Debug)]
pub struct ManifestJob {
    pub bytes: Vec<u8>,
    pub revision: u64,
    pub epoch: u64,
    pub reason: ManifestReason,
}

#[derive(Clone, Debug)]
pub struct PresenceJob {
    pub state: PresenceState,
    /// True when this is a late-joiner republish (same revision cadence).
    pub republish: bool,
}

/// Wire-agnostic Frame sample produced by physics.
///
/// Not `Clone`: `poses` may be a pooled scratch (x0095). Cloning would bypass the
/// recycle contract and allocate a duplicate `Vec`.
#[derive(Debug, Default)]
pub struct FrameSample {
    /// Full live pose set (empty for mid-net remove-only flush; not pooled).
    pub poses: Vec<(u32, Pose)>,
    pub removes: Vec<u32>,
    pub resume_catchup: bool,
    pub publish_allowed: bool,
    /// Mid-net reclaim flush (no pose delta this physics step).
    pub removes_only: bool,
    pub host_time_ms: u64,
    /// Physics tick at sample time (`RenderFrame.sim_tick` · x00af).
    pub sim_tick: u64,
    /// Per user_root slot last applied Intent seq (`RenderFrame.acked_intent_seq`).
    pub acked_intent_seq: Vec<u64>,
    /// When true, `poses` is the dirty set (x00b1): skip `last_sent` pose_changed filter.
    pub dirty_authored: bool,
    /// Bits detached from acc at pack (s-1122): restore on empty/fail, discard on success.
    pub dirty_inflight_mask: Option<Vec<u64>>,
    /// Host live_scene_rev tip (x00b3); stamped onto `RenderFrame.scene_rev`.
    pub scene_rev: u64,
    /// Dual-AST Ring 2 volatile visual overrides (S24): light intensity & material emissive.
    pub visual_overrides: Vec<alchemy_protocol::VolatileVisualOverride>,
    /// Per-slot grab-correction samples for cell-mainline reconcile (s-1205).
    pub grab_corrects: Vec<GrabCorrectSample>,
}

/// Host-side grab-correction sample (not a wire type; sealed as `GrabCorrect`).
#[derive(Clone, Debug, PartialEq)]
pub struct GrabCorrectSample {
    pub slot: u8,
    pub acked_intent_seq: u64,
    pub entity_id: u32,
    pub exists: bool,
    pub holder: u32,
    pub pose: Pose,
}

/// Counters shared with the physics 1s log.
#[derive(Default)]
pub struct PublishStats {
    pub publishes: AtomicU64,
    pub upsert_entities: AtomicU64,
    pub empty_delta_frames: AtomicU64,
    pub coalesce_frames: AtomicU64,
    pub net_tick: AtomicU64,
    /// Successful soft-puts to `…/frame/cell/…` (x00c0 multi-cell).
    pub cell_publishes: AtomicU64,
    /// Soft-fail count for cell put (Room path still advanced).
    pub cell_publish_failures: AtomicU64,
    /// LRU evictions when publisher cache is at [`CELL_PUBLISHER_CACHE_MAX`] (x00c0).
    pub cell_publish_skips: AtomicU64,
    /// Successful soft-puts to `…/frame/lod/…` (x00c7).
    pub lod_publishes: AtomicU64,
    /// Soft-fail count for lod put / declare (Room path still advanced).
    pub lod_publish_failures: AtomicU64,
    /// LRU evictions when lod publisher cache is at [`LOD_PUBLISHER_CACHE_MAX`] (x00c7).
    pub lod_publish_skips: AtomicU64,
    /// In-flight dirty masks to OR back on the physics thread after empty/fail put (s-1122).
    pub wire_dirty_restores: Mutex<Vec<Vec<u64>>>,
}

/// 1s window snapshot from [`PublishStats::snapshot_and_reset`] (x00c0 multi-cell · x00c7 lod).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PublishStatsWindow {
    pub publishes: u64,
    pub upsert_entities: u64,
    pub empty_delta_frames: u64,
    pub coalesce_frames: u64,
    /// Cumulative net tick (not window-reset).
    pub net_tick: u64,
    pub cell_ok: u64,
    pub cell_fail: u64,
    pub cell_skip: u64,
    pub lod_ok: u64,
    pub lod_fail: u64,
    pub lod_skip: u64,
}

impl PublishStats {
    pub fn snapshot_and_reset(&self) -> PublishStatsWindow {
        PublishStatsWindow {
            publishes: self.publishes.swap(0, Ordering::Relaxed),
            upsert_entities: self.upsert_entities.swap(0, Ordering::Relaxed),
            empty_delta_frames: self.empty_delta_frames.swap(0, Ordering::Relaxed),
            coalesce_frames: self.coalesce_frames.swap(0, Ordering::Relaxed),
            net_tick: self.net_tick.load(Ordering::Relaxed),
            cell_ok: self.cell_publishes.swap(0, Ordering::Relaxed),
            cell_fail: self.cell_publish_failures.swap(0, Ordering::Relaxed),
            cell_skip: self.cell_publish_skips.swap(0, Ordering::Relaxed),
            lod_ok: self.lod_publishes.swap(0, Ordering::Relaxed),
            lod_fail: self.lod_publish_failures.swap(0, Ordering::Relaxed),
            lod_skip: self.lod_publish_skips.swap(0, Ordering::Relaxed),
        }
    }
}

pub struct NetworkWorkerHandles {
    pub hub: Arc<OutboundHub>,
    pub stats: Arc<PublishStats>,
}

pub struct NetworkWorkerConfig {
    pub manifest_pub: zenoh::pubsub::Publisher<'static>,
    pub presence_pub: zenoh::pubsub::Publisher<'static>,
    pub frame_pub: zenoh::pubsub::Publisher<'static>,
    /// Zenoh session for on-demand cell publishers (x00c0).
    pub session: zenoh::Session,
    /// Room wire_cap for [`frame_cell_key`].
    pub wire_cap: String,
    pub snapshot_cache: Arc<Mutex<RenderFrame>>,
    pub host_key: SigningKey,
    /// Room id for AEAD AAD (x0069).
    pub room_id: String,
    /// Shared Room AEAD keys (current + prev grace · x007e).
    pub room_aead: host_server::room_aead::SharedRoomAead,
}
