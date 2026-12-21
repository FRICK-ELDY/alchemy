//! Room `…/frame` and Moore cell-interest (+ mid-band lod) subscriber threads.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use alchemy_protocol::MOORE_NEIGHBORHOOD_LEN;
use alchemy_shared_sim::sim_pages::CellId;
use anyhow::{Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::lod::{drain_lod_samples, enter_snapshot_action, EnterSnapAction, LodPlaintextPool};
use super::sample_gate::{
    handle_frame_sample, maybe_log_frame_gate, FrameGateCounters, FrameSampleOpts, HostKeyCache,
};
use super::snapshot::{
    fetch_snapshot_interest, try_interest_enter_edit_catchup, SNAPSHOT_GAP_RESYNC_COOLDOWN,
};
use super::subscription::{
    aoi_periodic_prune_due, lod_center_from_fine, maybe_advance_interest_center, moore_cell_set,
    moore_lod_set, prune_shared_lod_outside, prune_shared_outside_moore,
    sync_moore_cell_subscribers, sync_moore_lod_subscribers, wire_user_root_xyz,
    CELL_INTEREST_POLL,
};
use crate::scene::SharedState;

/// Room `…/frame` — tick authority; gap → Room `…/snapshot`.
pub(crate) fn spawn_frame_subscriber(
    session: zenoh::Session,
    key: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber frame failed: {e}"))?;

    const THREAD_NAME: &str = "zenoh-frame";
    thread::Builder::new()
        .name(THREAD_NAME.into())
        .spawn(move || {
            log::info!(
                "subscribed to {key} (signed delta upserts/removes; kind=Room; gap_resync=true)"
            );
            let mut resync_cooldown_until = Instant::now();
            let mut gates = FrameGateCounters {
                dropped_limits: 0,
                dropped_aead: 0,
                applied: 0,
                dropped_tick: 0,
                need_resync: 0,
                dropped_backpressure: 0,
                dropped_lod_backpressure: 0,
            };
            let mut last_gate_log = Instant::now();
            let mut plaintext_buf = Vec::new();
            let mut host_key_cache: HostKeyCache = None;
            while let Ok(sample) = subscriber.recv() {
                let bytes: ZBytes = sample.payload().clone();
                handle_frame_sample(
                    &shared,
                    &session,
                    &bytes,
                    FrameSampleOpts {
                        from_room: true,
                        gap_resync: true,
                        interest_near: None,
                        interest_lod: None,
                        enter_snapshot_pending: None,
                    },
                    &mut plaintext_buf,
                    &mut host_key_cache,
                    &mut resync_cooldown_until,
                    &mut gates,
                );
                maybe_log_frame_gate(THREAD_NAME, &mut last_gate_log, &mut gates);
            }
        })
        .context("spawn frame thread")?;
    Ok(())
}

/// Default cell mainline (x00c6) + mid-band lod (x00c7c).
pub(crate) fn spawn_cell_interest_subscriber(
    session: zenoh::Session,
    room_id: String,
    wire_cap: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    let center = CellId([0, 0, 0]);
    let lod_center0 = lod_center_from_fine(center);
    // Bounded fan-in from ≤27 cell callbacks (no flume dependency; std mpsc).
    let (tx, rx) = mpsc::sync_channel::<ZBytes>(512);
    let (lod_tx, lod_rx) = mpsc::sync_channel::<ZBytes>(128);
    let dropped_backpressure = Arc::new(AtomicU64::new(0));
    let lod_dropped_backpressure = Arc::new(AtomicU64::new(0));
    let mut subs: HashMap<[i32; 3], zenoh::pubsub::Subscriber<()>> = HashMap::new();
    let mut lod_subs: HashMap<[i32; 3], zenoh::pubsub::Subscriber<()>> = HashMap::new();
    sync_moore_cell_subscribers(
        &session,
        &room_id,
        &wire_cap,
        center,
        &tx,
        &dropped_backpressure,
        &mut subs,
    )
    .context("declare initial Moore cell subscribers")?;
    sync_moore_lod_subscribers(
        &session,
        &room_id,
        &wire_cap,
        lod_center0,
        &lod_tx,
        &lod_dropped_backpressure,
        &mut lod_subs,
    )
    .context("declare initial Moore lod subscribers")?;

    const THREAD_NAME: &str = "zenoh-frame-cell";
    thread::Builder::new()
        .name(THREAD_NAME.into())
        .spawn(move || {
            // Keep senders alive so callback clones do not disconnect the channels.
            let _tx_keep = tx;
            let _lod_tx_keep = lod_tx;
            log::info!(
                "subscribed Moore per-key ≤{MOORE_NEIGHBORHOOD_LEN} cells around {:?} + \
                 lod Moore ≤{MOORE_NEIGHBORHOOD_LEN} around {:?} \
                 (kind=CellInterest+Lod; gap_resync=true; enter→Room snapshot deferred-not-dropped; \
                  exit prune; try_send fan-in; x00c6/x00c7)",
                center.0,
                lod_center0
            );
            let mut center = center;
            let mut lod_center = lod_center0;
            let mut near_cells = moore_cell_set(center);
            let mut lod_cells = moore_lod_set(lod_center);
            let mut subs = subs;
            let mut lod_subs = lod_subs;
            let mut resync_cooldown_until = Instant::now();
            let mut enter_snapshot_pending = false;
            let mut gates = FrameGateCounters {
                dropped_limits: 0,
                dropped_aead: 0,
                applied: 0,
                dropped_tick: 0,
                need_resync: 0,
                dropped_backpressure: 0,
                dropped_lod_backpressure: 0,
            };
            let mut last_gate_log = Instant::now();
            let mut plaintext_buf = Vec::new();
            let mut host_key_cache: HostKeyCache = None;
            let mut lod_plaintext_pool = LodPlaintextPool::default();
            // Deadline so busy cell traffic cannot starve interest follow (x00c1 / x00c6).
            let mut next_eval_at = Instant::now() + CELL_INTEREST_POLL;
            let mut primed_pose = false;
            let mut last_aoi_prune_at: Option<Instant> = None;

            // Drain backlog without blocking (critical after sync snapshot get).
            // `_tx_keep` keeps the mpsc alive after Zenoh callbacks drop on `session.close()`,
            // so Timeout alone never ends the loop — exit explicitly on closed (#525).
            loop {
                if session.is_closed() {
                    log::warn!(
                        "cell interest: session closed; stopping (wait for bus rebind)"
                    );
                    break;
                }
                let wait = next_eval_at.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(bytes) => {
                        handle_frame_sample(
                            &shared,
                            &session,
                            &bytes,
                            FrameSampleOpts {
                                from_room: false,
                                gap_resync: true,
                                interest_near: Some(&near_cells),
                                interest_lod: Some(&lod_cells),
                                enter_snapshot_pending: Some(&mut enter_snapshot_pending),
                            },
                            &mut plaintext_buf,
                            &mut host_key_cache,
                            &mut resync_cooldown_until,
                            &mut gates,
                        );
                        while let Ok(more) = rx.try_recv() {
                            handle_frame_sample(
                                &shared,
                                &session,
                                &more,
                                FrameSampleOpts {
                                    from_room: false,
                                    gap_resync: true,
                                    interest_near: Some(&near_cells),
                                    interest_lod: Some(&lod_cells),
                                    enter_snapshot_pending: Some(&mut enter_snapshot_pending),
                                },
                                &mut plaintext_buf,
                                &mut host_key_cache,
                                &mut resync_cooldown_until,
                                &mut gates,
                            );
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                drain_lod_samples(
                    &shared,
                    &lod_rx,
                    &near_cells,
                    &mut lod_plaintext_pool,
                    &mut gates,
                );
                gates.dropped_backpressure += dropped_backpressure.swap(0, Ordering::Relaxed);
                gates.dropped_lod_backpressure +=
                    lod_dropped_backpressure.swap(0, Ordering::Relaxed);
                maybe_log_frame_gate(THREAD_NAME, &mut last_gate_log, &mut gates);

                // x0107: AOI-invariant far-ghost sweep (independent of center motion).
                let now_prune = Instant::now();
                if primed_pose && aoi_periodic_prune_due(last_aoi_prune_at, now_prune) {
                    prune_shared_outside_moore(&shared, &near_cells, Some(&lod_cells));
                    last_aoi_prune_at = Some(now_prune);
                }

                // Pending enter may become due while idle / under frame traffic.
                match enter_snapshot_action(
                    enter_snapshot_pending,
                    Instant::now(),
                    resync_cooldown_until,
                ) {
                    EnterSnapAction::Idle | EnterSnapAction::WaitCooldown => {}
                    EnterSnapAction::FetchNow => {
                        if session.is_closed() {
                            log::warn!(
                                "cell interest: session closed before enter snapshot; stopping"
                            );
                            break;
                        }
                        resync_cooldown_until = Instant::now() + SNAPSHOT_GAP_RESYNC_COOLDOWN;
                        let applied = if let Some(cap) = shared.wire_cap() {
                            let room_id = shared.get_room_id();
                            // P1-1: prefer incremental edit_log catchup; full snapshot remains
                            // the pose-AOI authority for newly entered Moore cells.
                            if try_interest_enter_edit_catchup(
                                &session,
                                &shared,
                                room_id.as_ref(),
                                &cap,
                            ) {
                                log::info!(
                                    "cell interest enter: edit_log catchup ok; fetching Room snapshot for pose AOI"
                                );
                            }
                            fetch_snapshot_interest(
                                &session,
                                room_id.as_ref(),
                                &cap,
                                &shared,
                                Some(&near_cells),
                                Some(&lod_cells),
                            )
                        } else {
                            false
                        };
                        enter_snapshot_pending = !applied;
                        while let Ok(more) = rx.try_recv() {
                            handle_frame_sample(
                                &shared,
                                &session,
                                &more,
                                FrameSampleOpts {
                                    from_room: false,
                                    gap_resync: true,
                                    interest_near: Some(&near_cells),
                                    interest_lod: Some(&lod_cells),
                                    enter_snapshot_pending: Some(&mut enter_snapshot_pending),
                                },
                                &mut plaintext_buf,
                                &mut host_key_cache,
                                &mut resync_cooldown_until,
                                &mut gates,
                            );
                        }
                        drain_lod_samples(
                            &shared,
                            &lod_rx,
                            &near_cells,
                            &mut lod_plaintext_pool,
                            &mut gates,
                        );
                    }
                }

                if Instant::now() < next_eval_at {
                    continue;
                }
                next_eval_at = Instant::now() + CELL_INTEREST_POLL;
                let Some(xyz) = wire_user_root_xyz(&shared) else {
                    continue;
                };

                // First wire pose: snap center (join snapshot may include far ghosts).
                if !primed_pose {
                    let first = CellId::from_world_f64(xyz[0], xyz[1], xyz[2]);
                    if first != center {
                        match sync_moore_cell_subscribers(
                            &session,
                            &room_id,
                            &wire_cap,
                            first,
                            &_tx_keep,
                            &dropped_backpressure,
                            &mut subs,
                        ) {
                            Ok(()) => {
                                log::info!(
                                    "cell interest prime center={:?} -> {:?} (subs={})",
                                    center.0,
                                    first.0,
                                    subs.len()
                                );
                                center = first;
                                near_cells = moore_cell_set(center);
                            }
                            Err(err) => {
                                log::warn!(
                                    "cell interest prime declare failed (will retry): {err}"
                                );
                                // Do not set primed_pose — retry next poll.
                                continue;
                            }
                        }
                    } else {
                        near_cells = moore_cell_set(center);
                    }
                    let first_lod = lod_center_from_fine(center);
                    match sync_moore_lod_subscribers(
                        &session,
                        &room_id,
                        &wire_cap,
                        first_lod,
                        &_lod_tx_keep,
                        &lod_dropped_backpressure,
                        &mut lod_subs,
                    ) {
                        Ok(()) => {
                            lod_center = first_lod;
                            lod_cells = moore_lod_set(lod_center);
                        }
                        Err(err) => {
                            log::warn!("lod interest prime declare failed (will retry): {err}");
                            continue;
                        }
                    }
                    primed_pose = true;
                    // Enter-style converge once Presence has a pose (deferred if cooldown).
                    enter_snapshot_pending = true;
                    // Exit prune immediately so join far-ghosts do not linger until snapshot.
                    prune_shared_outside_moore(&shared, &near_cells, Some(&lod_cells));
                    last_aoi_prune_at = Some(Instant::now());
                    continue;
                }

                let next = maybe_advance_interest_center(center, xyz);
                let mut cell_moved = false;
                let mut entered = 0usize;
                if next != center {
                    let new_set = moore_cell_set(next);
                    entered = new_set.difference(&near_cells).count();
                    match sync_moore_cell_subscribers(
                        &session,
                        &room_id,
                        &wire_cap,
                        next,
                        &_tx_keep,
                        &dropped_backpressure,
                        &mut subs,
                    ) {
                        Ok(()) => {
                            log::info!(
                                "cell interest resub center={:?} -> {:?} entered={entered} subs={}",
                                center.0,
                                next.0,
                                subs.len()
                            );
                            center = next;
                            near_cells = new_set;
                            cell_moved = true;
                        }
                        Err(err) => {
                            log::warn!(
                                "cell interest resub declare failed (keeping {:?}): {err}",
                                center.0
                            );
                            continue;
                        }
                    }
                }

                // Lod may lag after a prior declare failure; retry even when fine center is stable.
                let want_lod = lod_center_from_fine(center);
                if want_lod != lod_center {
                    match sync_moore_lod_subscribers(
                        &session,
                        &room_id,
                        &wire_cap,
                        want_lod,
                        &_lod_tx_keep,
                        &lod_dropped_backpressure,
                        &mut lod_subs,
                    ) {
                        Ok(()) => {
                            log::info!(
                                "lod interest resub center={:?} -> {:?} subs={}",
                                lod_center,
                                want_lod,
                                lod_subs.len()
                            );
                            lod_center = want_lod;
                            lod_cells = moore_lod_set(lod_center);
                            prune_shared_lod_outside(&shared, &lod_cells, &near_cells);
                        }
                        Err(err) => {
                            log::warn!(
                                "lod interest resub declare failed (keeping {:?}; will retry): {err}",
                                lod_center
                            );
                        }
                    }
                } else if !cell_moved {
                    continue;
                }

                // Interest enter (x00c6b): always schedule; top-of-loop flushes when due.
                if cell_moved && entered > 0 {
                    enter_snapshot_pending = true;
                }
                // Exit prune for cells we no longer subscribe (do not wait for snapshot).
                if cell_moved {
                    prune_shared_outside_moore(&shared, &near_cells, Some(&lod_cells));
                }
            }
        })
        .context("spawn cell interest thread")?;
    Ok(())
}
