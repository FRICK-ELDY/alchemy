//! Room `…/snapshot` GET convergence and Interest-enter incremental edit_log catchup.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use alchemy_protocol::decode_limits::{check_frame, check_payload_bytes, WireClass};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::{snapshot_key, Message, RenderFrame, SnapshotQueryRequest};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::apply::{apply_frame, ApplyFrameOutcome};
use crate::bus::edit::fetch_edit_catchup;
use crate::bus::wire::{open_zenoh_payload, seal_zenoh_payload};
use crate::scene::SharedState;

/// Cap snapshot get (Zenoh default query timeout is 10s; #306 cold-join / gap bound).
const SNAPSHOT_GET_TIMEOUT: Duration = Duration::from_millis(500);

/// Minimum spacing between gap-triggered snapshot gets (x0024). Applied **before**
/// `fetch_snapshot` so success and failure share the same 500ms wait (load shed;
/// see `protocol/peer-delivery.md`). Manifest path can still retry independently.
pub(super) const SNAPSHOT_GAP_RESYNC_COOLDOWN: Duration = Duration::from_millis(500);

/// Returns true when a non-empty snapshot was verified and applied (replace).
///
/// `interest_near`: when `Some`, Moore-exterior entities are pruned in the **same** world
/// lock as the replace (x00c6 Interest enter/exit). Pass `None` for Room-only / Manifest paths.
/// `interest_lod`: x00c7c mid-band keep set for remote user_roots across that prune.
pub(crate) fn fetch_snapshot(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    shared: &SharedState,
) -> bool {
    fetch_snapshot_interest(session, room_id, wire_cap, shared, None, None)
}

pub(super) fn fetch_snapshot_interest(
    session: &zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    shared: &SharedState,
    interest_near: Option<&HashSet<[i32; 3]>>,
    interest_lod: Option<&HashSet<[i32; 3]>>,
) -> bool {
    let key = snapshot_key(room_id, wire_cap);
    let mut applied = false;
    let mut dropped_limits: u64 = 0;
    let mut dropped_aead: u64 = 0;
    // P1-1: optional sealed SnapshotQueryRequest so host can key the soft token bucket.
    let sealed_req = snapshot_query_request_payload(shared);
    // Cap get so cold-join Manifest→snapshot (and gap) cannot stall threads on Zenoh's 10s default.
    let get_builder = session.get(&key).timeout(SNAPSHOT_GET_TIMEOUT);
    let get_builder = match sealed_req.as_ref() {
        Some(payload) => get_builder.payload(payload.clone()),
        None => get_builder,
    };
    match get_builder.wait() {
        Ok(receiver) => {
            while let Ok(reply) = receiver.recv() {
                match reply.result() {
                    Ok(sample) => {
                        let bytes: ZBytes = sample.payload().clone();
                        let payload = match open_zenoh_payload(shared, AeadKind::Snapshot, &bytes) {
                            Ok((pt, _)) => pt,
                            Err(err) => {
                                dropped_aead += 1;
                                log::warn!("drop snapshot: AEAD: {err}");
                                continue;
                            }
                        };
                        if let Err(err) = check_payload_bytes(WireClass::Frame, payload.len()) {
                            dropped_limits += 1;
                            log::warn!("drop snapshot: {err}");
                            continue;
                        }
                        match RenderFrame::decode(payload.as_ref()) {
                            Ok(frame) => {
                                if let Err(err) = check_frame(&frame) {
                                    dropped_limits += 1;
                                    log::warn!("drop snapshot: {err}");
                                    continue;
                                }
                                let snap_scene_rev = frame.scene_rev;
                                let snap_scene = frame.scene_snapshot.clone();
                                if apply_frame(
                                    shared,
                                    frame,
                                    /* replace */ true,
                                    /* from_room */ true,
                                    interest_near,
                                    interest_lod,
                                ) == ApplyFrameOutcome::Applied
                                {
                                    log::info!("snapshot applied from {key}");
                                    applied = true;
                                    // S8 + S12 + S16: atomically apply sparse SceneStore + watermark
                                    // `(last_edit_scene_rev, last_op_chain_hash)` only if the snapshot
                                    // is not behind already-applied live `EditCommit`s.
                                    let room_snap = snap_scene
                                        .as_ref()
                                        .map(alchemy_shared_sim::RoomSnapshot::from_proto);
                                    if shared.apply_snapshot_scene_and_watermark(
                                        snap_scene_rev,
                                        room_snap.as_ref(),
                                    ) {
                                        shared.sync_render_defs_from_scene_store();
                                    }
                                    // One success is enough (storage + queryable may both reply).
                                    break;
                                }
                            }
                            Err(err) => log::warn!("snapshot decode failed: {err}"),
                        }
                    }
                    Err(err) => log::warn!("snapshot reply err: {err}"),
                }
            }
        }
        Err(err) => log::warn!("snapshot get failed: {err}"),
    }
    if dropped_limits > 0 || dropped_aead > 0 {
        log::info!("snapshot gate: dropped_limits={dropped_limits} dropped_aead={dropped_aead}");
    }
    if !applied {
        // Do not blame "timeout" alone — reply_err / AEAD / decode / apply drop share this path.
        // `SNAPSHOT_GET_TIMEOUT` is only the get budget (Zenoh default 10s is not used).
        log::warn!(
            "snapshot not applied yet (get_budget={}ms dropped_aead={dropped_aead} dropped_limits={dropped_limits}); will retry on next Manifest or frame gap",
            SNAPSHOT_GET_TIMEOUT.as_millis()
        );
    }
    applied
}

/// Optional sealed `SnapshotQueryRequest` for host per-`session_pub` soft rate limit (P1-1).
///
/// Seal failure (missing room key) omits the payload — host treats that as anonymous.
/// Bound clients with a live room key should always succeed here.
fn snapshot_query_request_payload(shared: &SharedState) -> Option<Vec<u8>> {
    let session_pub = shared
        .intent_session
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.session_pub().to_vec()))?;
    if session_pub.len() != 32 {
        return None;
    }
    let req = SnapshotQueryRequest { session_pub };
    match seal_zenoh_payload(shared, AeadKind::Snapshot, &req.encode_to_vec()) {
        Ok(sealed) => Some(sealed),
        Err(err) => {
            log::debug!("snapshot query request seal skipped (anonymous fallback): {err}");
            None
        }
    }
}

/// Interest-enter: prefer incremental `…/edit_log` catchup when the edit watermark is behind
/// the last observed Frame tip (P1-1).
///
/// Pose AOI convergence still needs Room `…/snapshot` afterward — catchup alone does not
/// clear `enter_snapshot_pending`. Returns whether catchup advanced the watermark.
pub(super) fn try_interest_enter_edit_catchup(
    session: &zenoh::Session,
    shared: &SharedState,
    room_id: &str,
    wire_cap: &str,
) -> bool {
    let from_rev = shared
        .last_edit_scene_rev
        .lock()
        .ok()
        .and_then(|g| *g)
        .filter(|&r| r > 0);
    let Some(from_rev) = from_rev else {
        return false;
    };
    let host_tip = shared.last_observed_host_scene_rev.load(Ordering::Relaxed);
    // No observed tip, or already caught up — skip the queryable RTT.
    if host_tip == 0 || from_rev >= host_tip {
        return false;
    }
    let host_pub = shared.host_pub.lock().ok().and_then(|g| g.clone());
    let Some(host_pub) = host_pub else {
        return false;
    };
    fetch_edit_catchup(
        session, room_id, wire_cap, shared, &host_pub, from_rev, host_tip,
    )
}
