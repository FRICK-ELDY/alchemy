//! Zenoh publish worker (x0042 / P1-3 remainder · x0095 pose scratch · x011a split).
//!
//! Guarantees: Frame / Manifest / Presence `put().wait()` run only on `zenoh-publish`;
//! Frame channel payload is wire-agnostic poses (+ removes / gate flags); encode+sign
//! stay inside this module (protobuf today); Frame slot coalesce keeps **latest poses**
//! but **unions `removes`** and **sticky-OR `resume_catchup`** (mid-net removes and
//! gate catch-up are not dropped); gated samples **defer** coalesced removes /
//! sticky catch-up until the next allowed Frame (does not rely on physics alone);
//! empty-hold / catch-up / 30Hz tick match pre-x0042;
//! net-tick pose `Vec`s recycle via [`PoseScratchPool`] (acquire → submit → coalesce/worker
//! release) so the steady path does not `Vec::with_capacity` each net tick.
//! `put` failure on Room `…/frame` is fail-closed via `process::exit(78)` (same
//! severity as former main-loop `?`, without returning to physics).
//! x00c0 / x00c2 / x00c7 / x0107: cell / lod soft-puts after Room success (see [`publish`]).
//! **x011a:** types → [`types`], spawn/WorkerState → [`coordinator`]; publish family unchanged.
//! #359: `snapshot_cache` upserts track the full `last_sent` roster (minus this tick's
//! published removes), not the dirty-only Frame sample — late-join `…/snapshot` GET must
//! not shrink to the current dirty subset.
//! Non-guarantees: rkyv/bytemuck wire; Prometheus; backpressure that stalls physics;
//! draining pending jobs / joining the worker on `stop()` (process exit may drop
//! in-flight puts); Manifest logical (non-bytes) jobs — sealed bytes pass through;
//! zero-alloc encode/AEAD/Zenoh; pooling of `removes` / upsert `Entity` vecs;
//! zero-clone cell upsert packing (cell path still clones `Entity` for sign/seal);
//! cell / lod put reachability (x00c5 client default is cell mainline); same-tick multi-cell merge;
//! keyframe-interval-sub recovery; lod snapshot; world mesh / Grab on lod keys.

mod coalesce;
mod coordinator;
mod publish;
mod types;

// Public surface kept for tests / external refs; the bin crate does not use every item.
#[allow(unused_imports)]
pub use coalesce::{coalesce_frame, OutboundHub, PoseScratchPool};
#[allow(unused_imports)]
pub use coordinator::spawn_network_worker;
#[allow(unused_imports)]
pub(crate) use coordinator::{pose_changed, to_entity, WorkerState};
#[allow(unused_imports)]
pub use publish::{
    apply_last_keyframe_ids, apply_last_lod_ids, bucket_cell_exit_removes, bucket_entities_by_cell,
    bucket_upsert_indices_by_cell, bucket_user_roots_by_lod_cell, catchup_after_publish_gate,
    cell_keyframe_rate_gate_open, lod_rate_gate_open, materialize_cell_soft_puts,
    merge_keyframe_ids_after_dirty, plan_cell_frame_buckets, plan_cell_keyframe_puts,
    plan_lod_soft_puts, CellSoftPut, CELL_KEYFRAME_MIN_INTERVAL, CELL_PUBLISHER_CACHE_MAX,
    LOD_MIN_INTERVAL, LOD_PUBLISHER_CACHE_MAX,
};
#[cfg(test)]
use publish::{
    apply_last_wire_cell, bucket_upserts_by_cell, collect_keyframe_entities,
    lru_evicts_before_insert, pick_lru_victim, visual_overrides_put_decision,
    VisualOverridesPutDecision,
};
#[allow(unused_imports)]
pub use types::{
    FrameSample, GrabCorrectSample, ManifestJob, ManifestReason, NetworkWorkerConfig,
    NetworkWorkerHandles, Pose, PresenceJob, PublishStats, PublishStatsWindow,
};

#[cfg(test)]
mod tests;
