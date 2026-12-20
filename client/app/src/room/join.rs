//! Room Join, compute-host inventory token install, and explicit Leave lifecycle.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::{input_key, Message};
use anyhow::{Context, Result};
use zenoh::Wait;

use crate::api::jwt_sub;
use crate::api::world_token;
use crate::bus::wire::{client_time_ms, seal_zenoh_payload};
use crate::scene::SharedState;
use crate::sync::intent_session;

use super::bus::close_zenoh;

/// Apply auth session + Room Token into SharedState (x0018 join).
/// x003e: mint Intent session first so Token `cnf.spk` matches bind `session_pub`.
///
/// Always joins as **guest** Room Token + guest mTLS CN (`alchemy-guest`). WAN ACL
/// only allows guest CN to put Intent / inventory keys; host CN is the host-server
/// process. Owner Inventory take-out uses guest+session; host accepts `sub ==
/// owner_sub` (x0098). [`install_host_inventory_token`] remains for compute-host
/// Intent `role=host` re-bind (non-owner takeover path).
///
/// `work_epoch` must match [`SharedState::auth_work_epoch`] at commit time so a
/// discarded Logout/Leave worker cannot install room state onto a newer session.
pub fn join_room_with_access(
    shared: &SharedState,
    access_token: &str,
    work_epoch: u64,
) -> Result<()> {
    let room_id = shared.get_room_id();
    let want_csr = zenoh_connect::should_request_world_mtls();
    log::info!(
        "join start room={} role=guest csr={}",
        room_id.as_ref(),
        want_csr
    );
    let session = intent_session::IntentSession::new();
    let session_pub_b64 = session.session_pub_b64();
    let (csr_pem, eph_key) = if want_csr {
        // CSR-only clock (#323): IntentSession keygen is excluded from this span.
        let csr_t0 = Instant::now();
        let eph = zenoh_connect::EphemeralMtlsIdentity::generate().context("ephemeral mTLS CSR")?;
        log::info!(
            "join CSR done room={} elapsed_ms={}",
            room_id.as_ref(),
            csr_t0.elapsed().as_millis()
        );
        (
            Some(eph.csr_pem.clone()),
            Some(eph.private_key_pem().to_string()),
        )
    } else {
        (None, None)
    };
    let world_url = shared.get_world_url();
    let guest = world_token::fetch_room_token(
        &world_url,
        room_id.as_ref(),
        access_token,
        &session_pub_b64,
        csr_pem.as_deref(),
        "guest",
    )
    .context("fetch guest Room Token")?;
    let local_sub = jwt_sub::sub_unverified(&guest.token)
        .context("read Room Token sub (unverified payload)")?;
    // Skip mTLS env rewrite if already superseded. Allocate still runs outside the
    // auth lock (HTTP); Leave→re-Join can race env PEMs — known; re-Join recovers.
    anyhow::ensure!(
        shared.auth_work_is_current(work_epoch),
        "join aborted: auth work superseded before mTLS"
    );
    let mtls_ready = zenoh_connect::apply_world_mtls_or_allocate(
        guest.mtls.as_ref().map(|m| m.client_cert_pem.as_str()),
        eph_key.as_deref(),
        &guest.wire_cap,
        "guest",
        &guest.allocation_token,
        guest
            .mtls
            .as_ref()
            .map(|m| m.expires_at.as_str())
            .filter(|s| !s.is_empty()),
    )
    .context("room mTLS (world or relay allocate)")?;
    // Allocate may have rewritten env; refuse auth commit if superseded mid-flight.
    anyhow::ensure!(
        shared.auth_work_is_current(work_epoch),
        "join aborted: auth work superseded after mTLS"
    );
    // Access check + apply_room + AEAD/wire under one auth lock so Logout cannot
    // interleave a clear between the check and commit.
    {
        let mut gate = shared
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("auth lock poisoned"))?;
        anyhow::ensure!(
            gate.access_token.as_deref() == Some(access_token),
            "join aborted: access session no longer active"
        );
        anyhow::ensure!(
            shared.auth_work_is_current(work_epoch),
            "join aborted: auth work superseded"
        );
        gate.apply_room(
            guest.token,
            local_sub.clone(),
            guest.expires_in,
            guest.allow_p2p,
        );
        // Lock order: auth → intent_session → pending (same as generation commit).
        if let Ok(mut slot) = shared.intent_session.lock() {
            *slot = Some(session);
            shared
                .last_intent_seq
                .store(0, std::sync::atomic::Ordering::Release);
            shared.last_acked_intent_seq.store(
                crate::scene::ACKED_INTENT_SEQ_UNSET,
                std::sync::atomic::Ordering::Release,
            );
            if let Ok(mut pending) = shared.pending_intent_session.lock() {
                *pending = None;
            }
        }
        if let Ok(mut q) = shared.grab_release_commits.lock() {
            q.clear();
        }
        if let Ok(mut owned) = shared.owned_prediction.lock() {
            owned.reset_intent_seq_gate();
        }
        if let Ok(mut retry) = shared.pending_retry.lock() {
            *retry = None;
        }
        if let Ok(mut cap) = shared.wire_cap.lock() {
            *cap = Some(Arc::<str>::from(guest.wire_cap.as_str()));
        }
        // Fresh Join / Rejoin: commit live AEAD (clears KeyStale + pending).
        shared.commit_room_aead(guest.room_key, guest.room_key_epoch);
        if let Some(id) = mtls_ready.as_ref() {
            shared.mtls_reopen_pending.store(true, Ordering::SeqCst);
            log::info!(
                "guest mTLS ready cn={} role={} soft_ttl={}s (mtls_reopen_pending)",
                id.cn,
                id.role,
                id.expires_in
            );
        }
    }
    log::info!(
        "joined room={} sub={local_sub} expires_in={} wire_cap_len={}",
        shared.get_room_id(),
        guest.expires_in,
        guest.wire_cap.len()
    );
    Ok(())
}

/// Fetch compute-host `role=host` JWT into [`crate::api::auth::AuthGate::host_room_token`].
///
/// Does **not** change live guest Token / mTLS (no CSR). Used so Intent can re-bind
/// as `role=host` for non-owner compute hosts (x0081 Dual path). Owner take-out no
/// longer requires this slot (x0098). Call after a successful Host / Start / Rescue join.
pub fn install_host_inventory_token(shared: &SharedState, access_token: &str) -> Result<()> {
    let session_pub_b64 = {
        let Ok(slot) = shared.intent_session.lock() else {
            anyhow::bail!("intent_session lock poisoned");
        };
        let Some(session) = slot.as_ref() else {
            anyhow::bail!("host inventory Token requires live Intent session");
        };
        session.session_pub_b64()
    };
    let world_url = shared.get_world_url();
    let host = world_token::fetch_room_token(
        &world_url,
        shared.get_room_id().as_ref(),
        access_token,
        &session_pub_b64,
        /* csr_pem */ None,
        "host",
    )
    .context("fetch host Room Token for inventory")?;
    if crate::inventory::room_token_role_unverified(&host.token).as_deref() != Some("host") {
        anyhow::bail!("inventory host Token missing role=host");
    }
    let mut gate = shared
        .auth
        .lock()
        .map_err(|_| anyhow::anyhow!("auth lock poisoned"))?;
    anyhow::ensure!(
        gate.access_token.as_deref() == Some(access_token),
        "host inventory Token aborted: access session no longer active"
    );
    anyhow::ensure!(
        gate.room_token.is_some(),
        "host inventory Token aborted: not joined"
    );
    gate.set_host_room_token(Some(host.token));
    drop(gate);
    // Re-bind Intent with host JWT so SessionTable role=host (control plane x0081).
    if let Ok(mut slot) = shared.intent_session.lock() {
        if let Some(session) = slot.as_mut() {
            session.mark_bind_pending();
        }
    }
    log::info!(
        "installed host Room Token for inventory take-out / despawn (Intent re-bind pending)"
    );
    Ok(())
}

/// Explicit Leave put + liveliness undeclare + **`session.close()`** + local clear (x0019 / x0023).
///
/// Zenoh 1.x: `Drop` closes only when `strong_counter == 1`. Setting `*zenoh = None` alone does
/// not stop bus threads that retained a strong clone. `close().wait()` closes the peer; Subscriber
/// / Publisher use `WeakSession`, so `recv` ends and input put stops (Leave→Join must not double Intent).
pub fn leave_room(shared: &SharedState, zenoh: &mut Option<zenoh::Session>) {
    if let Some(session) = zenoh.as_ref() {
        let room_token = shared
            .auth
            .lock()
            .ok()
            .and_then(|g| g.host_room_token.clone().or_else(|| g.room_token.clone()));
        let leave_event = {
            let mut slot = shared.intent_session.lock().ok();
            slot.as_mut().and_then(|opt| {
                let sess = opt.as_mut()?;
                Some(sess.signed_intent(
                    room_token.as_deref(),
                    intent_session::IntentBody {
                        client_time_ms: client_time_ms(),
                        leave: true,
                        ..Default::default()
                    },
                ))
            })
        };
        if let Some(event) = leave_event {
            if let Some(wire_cap) = shared.wire_cap() {
                let key = input_key(shared.get_room_id().as_ref(), &wire_cap);
                match session.declare_publisher(key.clone()).wait() {
                    Ok(publisher) => {
                        match seal_zenoh_payload(shared, AeadKind::Input, &event.encode_to_vec()) {
                            Ok(env) => {
                                // x0077: Leave+token also consumes bind source bucket.
                                if let Err(err) =
                                    publisher.put(env).timestamp(session.new_timestamp()).wait()
                                {
                                    log::warn!("Leave InputEvent publish failed: {err}");
                                } else {
                                    log::info!("Leave InputEvent published on {key}");
                                }
                            }
                            Err(err) => log::warn!("Leave InputEvent AEAD seal failed: {err}"),
                        }
                    }
                    Err(err) => log::warn!("Leave publisher declare failed: {err}"),
                }
            } else {
                log::warn!("Leave InputEvent skipped: no wire_cap");
            }
        }
    }
    // s-888: Clean up owned shared Context Radial Slot before closing Zenoh so no ghost remains.
    if let Some(session) = zenoh.as_ref() {
        let _ = crate::context_radial::despawn_owned_context_radials(shared, session);
    }
    // Drop liveliness before session close so host sees Delete promptly.
    if let Ok(mut token) = shared.liveliness.lock() {
        *token = None;
    }
    if let Ok(mut prev) = shared.liveliness_prev.lock() {
        *prev = None;
    }
    close_zenoh(zenoh);
    shared.leave_room_local();
}
