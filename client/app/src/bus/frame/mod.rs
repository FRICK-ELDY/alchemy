//! RenderFrame delta subscriber + snapshot convergence (x0023 / x0024 / x0029 / x00bf / x00c1 / x00c3 / x00c4 / x00c5 / x00c6).
//!
//! Guarantees:
//! - Frame finite / tick / `host_sig` verified before apply; snapshot requires non-empty `upserts`
//! - Tick gap beyond `FRAME_TICK_GAP_RESYNC` → delta not applied (world unchanged); `…/snapshot`
//!   replace via `fetch_snapshot`, rate-limited by `SNAPSHOT_GAP_RESYNC_COOLDOWN`
//! - Snapshot skips the tick gate so a racing delta cannot block convergence
//! - RenderFrame Entity carries quat + scale; client applies TRS (x0029)
//! - Class-specific decode byte/count limits and AEAD failure → drop (x003b)
//! - Default path is **cell mainline** (x00c5/x00c6): Room `…/frame` is **not** subscribed.
//!   `ALCHEMY_ROOM_FRAME=1` opts into Room `…/frame` only. Exactly one frame mode runs;
//!   both modes share apply crypto; tick gates differ (x00bf / x00c0 / x00c3): cell uses
//!   `decide_cell_frame_tick` (same-tick merge); Room uses `decide_room_frame_tick`
//! - Whichever mode is active may gap→Room `…/snapshot` (`gap_resync=true`); there is no
//!   cell-scoped snapshot
//! - **x00c6**: cell mainline subscribes Moore 3³ **per-key ≤27** (`frame_cell_key`), follows
//!   wire `local_user_root` with hysteresis (x00c1), diffs resub on center change. Interest
//!   **enter** (new Moore cell) → rate-limited Room snapshot that is **deferred, never
//!   dropped** (`enter_snapshot_pending`); P1-1 prefers `…/edit_log` catchup first when an
//!   edit watermark exists, then falls back to full Room snapshot for pose AOI; a successful
//!   **gap→Interest snapshot clears pending** (enter need already satisfied). **exit** prune
//!   runs in the same world lock as snapshot replace. Fan-in uses `try_send` (full → drop +
//!   count) so snapshot `get` cannot stall Zenoh callbacks. `…/frame/cell/*` is not the
//!   default path (debug/ACL helper only)
//! - **x0107**: host ≤1Hz cell keyframes recover missed soft-puts; client runs **periodic**
//!   Moore(+lod) exterior prune (AOI-invariant far ghosts) on
//!   [`subscription::AOI_PERIODIC_PRUNE_INTERVAL`]
//! - x00c2/x00c3: host may soft-put old-cell removes and new-cell upserts on the **same**
//!   `net_tick`. Client merges same-tick cell samples (cross-cell upsert guard; within-frame
//!   remove wins). Room same-tick override remains for the Room opt-out path / unit tests
//! - **x00c6c**: `NeedResync` / snapshot cooldown must not stop MoveIntent publish or owned
//!   prediction ticks (those run on other threads / input paths; this module only applies wire)
//! - Cell mainline exits when `session.is_closed()` (#525): `_tx_keep` would otherwise keep the
//!   mpsc alive after Zenoh callbacks drop, spamming `snapshot get failed: session closed`
//! - **x00c7c**: mid-band Avatar sync LOD — LodCell Moore ≤27 on `frame_lod_key`, ≤5 Hz host
//!   puts. Lod apply does **not** advance `last_frame_tick`. Near wins for the same
//!   `entity_id`. Near exit prune keeps remote `user_root` still inside lod Moore; lod exit
//!   prunes only `user_root` outside lod Moore. Epoch reflect uses
//!   [`crate::sync::epoch_mirror::ingest_applied_world_poses`] (**pose only / jitter untouched**);
//!   lod `try_recv` drain batches world applies then **one** pose ingest per drain;
//!   same-tick LodCell samples merge like x00c3 (cross-LodCell upsert guard; within-frame
//!   upsert∩remove → remove wins); drain sorts frames by ascending `tick` before merge
//! - **s-1205**: cell mainline also subscribes Room `…/visual_overrides` and local
//!   `…/grab_correct/{slot}`. Cell `FrameDelta` apply does not replace overrides / acks
//!   or run grab reconcile; grab correction uses the dedicated sample only. Stale aux /
//!   snapshot ticks do not roll back a newer dedicated apply.
//!
//! Non-guarantees: retransmission of missed deltas, reliable-delivery ACK channel, Manifest trust
//! (see `bus::manifest`; `host_pub` is read, not established here); host dual-publish stop;
//! Presence-unset follow; keyframe-interval-sub soft-put recovery (host ≤1Hz; Room frame not
//! subscribed to backfill); AOI-exterior continuous visibility; Moore `|` union delivery;
//! `FRAME_TICK_GAP_RESYNC` relaxation; lod snapshot; avatar mesh / bones on lod.
//!
//! Hot-path note: receive budget is Moore-bounded (≤27 cell + ≤27 lod keys). Snapshot / gap /
//! enter authority remains Room `…/snapshot`.

mod apply;
mod cell_aux;
mod lod;
mod sample_gate;
mod snapshot;
mod subscriber;
mod subscription;
#[cfg(test)]
mod tests;

pub(crate) use cell_aux::{spawn_grab_correct_subscriber, spawn_visual_overrides_subscriber};
pub(crate) use snapshot::fetch_snapshot;
pub(crate) use subscriber::{spawn_cell_interest_subscriber, spawn_frame_subscriber};
