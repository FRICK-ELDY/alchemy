//! Room teardown (`leave_room_local`) and host-generation rotation (`reset_for_host_generation`).
//!
//! Guarantees: consistent lock-order cleanup (`room_key -> pending`, `auth -> intent_session -> pending`,
//! `host_pub -> manifest_gen_rev`), monotonic remount/bus generation bumps, and fail-closed peer reset.
//! Non-guarantees: closing Zenoh sessions or undeclaring liveliness tokens on the wire (see `room::leave_room`).

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::scene::pose_uniforms::{
    reset_camera_look, BoxDefs, InventorySpawnBatch, MoveIntent, WorldView, ACKED_INTENT_SEQ_UNSET,
    LOCAL_USER_ROOT_UNSET,
};

use super::state::SharedState;

impl SharedState {
    pub fn leave_room_local(&self) {
        self.set_local_user_root(LOCAL_USER_ROOT_UNSET);
        self.scale_mode.store(false, Ordering::Relaxed);
        if let Ok(mut u) = self.user_scale_uniform.lock() {
            *u = 1.0;
        }
        self.last_intent_seq.store(0, Ordering::Release);
        self.last_acked_intent_seq
            .store(ACKED_INTENT_SEQ_UNSET, Ordering::Release);
        if let Ok(mut q) = self.grab_release_commits.lock() {
            q.clear();
        }
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.reset_intent_seq_gate();
        }
        if let Ok(mut intent) = self.intent.lock() {
            *intent = MoveIntent {
                suppress: intent.suppress,
                ..Default::default()
            };
        }
        // Client-local yaw/pitch must not survive Leave → re-Join (#327).
        // Join/bind paths do not rewrite look (not on Zenoh); Leave clear is enough.
        reset_camera_look(&self.look);
        if let Ok(mut cap) = self.wire_cap.lock() {
            *cap = None;
        }
        // Lock order: room_key → pending (matches try_commit_pending_room_aead · x00d5).
        // Prefer nested clear; if room_key is poisoned still drop pending so stash cannot
        // outlive Leave.
        match self.room_key.lock() {
            Ok(mut key) => {
                *key = None;
                // Pair with key clear under the same lock (`live_room_aead` / commit).
                self.set_room_key_epoch(0);
                if let Ok(mut pending) = self.pending_room_aead.lock() {
                    *pending = None;
                }
            }
            Err(_) => {
                log::error!(
                    "leave_room_local: room_key Mutex poisoned; clearing pending without key lock"
                );
                self.set_room_key_epoch(0);
                if let Ok(mut pending) = self.pending_room_aead.lock() {
                    *pending = None;
                }
            }
        }
        if let Ok(mut probe) = self.room_key_epoch_probe_at.lock() {
            *probe = None;
        }
        if let Ok(mut nudge) = self.aead_key_refresh_nudge_at.lock() {
            *nudge = None;
        }
        self.set_key_stale(false);
        self.reset_scene_store_mirror();
        self.bump_bus_generation();
        // Callers must `session.close()` (see `leave_room` / `close_zenoh`); Drop alone is not
        // enough if any strong clone remains. This flag only gates re-attach on the next open/bind.
        self.room_bus_started
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.mtls_reopen_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.host_rotation_in_flight
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // Lock order: auth → intent_session → pending (matches Token commit paths).
        if let Ok(mut auth) = self.auth.lock() {
            auth.clear_room();
            if let Ok(mut session) = self.intent_session.lock() {
                *session = None;
                if let Ok(mut pending) = self.pending_intent_session.lock() {
                    *pending = None;
                }
            }
            if let Ok(mut retry) = self.pending_retry.lock() {
                *retry = None;
            }
        }
        // Same lock order as Manifest apply (host_pub → manifest_gen_rev) so leave
        // cannot interleave with AcceptSameOrForward while watermark still set (x003a).
        match (self.host_pub.lock(), self.manifest_gen_rev.lock()) {
            (Ok(mut host_pub), Ok(mut gen_rev)) => {
                *host_pub = None;
                *gen_rev = None;
            }
            _ => log::error!("leave_room_local: host_pub/manifest_gen_rev lock poisoned"),
        }
        if let Ok(mut edit_rev) = self.last_edit_scene_rev.lock() {
            *edit_rev = None;
            if let Ok(mut chain_hash) = self.last_op_chain_hash.lock() {
                *chain_hash = [0u8; 32];
            }
        }
        self.last_observed_host_scene_rev
            .store(0, Ordering::Relaxed);
        if let Ok(mut pending) = self.pending_save_op_id.lock() {
            *pending = None;
        }
        if let Ok(mut save_st) = self.room_save_status.lock() {
            *save_st = None;
        }
        if let Ok(mut batch) = self.inventory_spawn_batch.lock() {
            // Keep generation monotonic so a stale Take out worker cannot ABA (#355).
            let generation = batch.generation.wrapping_add(1);
            *batch = InventorySpawnBatch {
                generation,
                abandoned: true,
                ..InventorySpawnBatch::default()
            };
        }
        if let Ok(mut seal) = self.last_world_seal.lock() {
            *seal = None;
        }
        if let Ok(mut slot) = self.presence_gen_rev.lock() {
            *slot = None;
        }
        self.clear_pending_presence();
        if let Ok(mut peers) = self.presence_peer_subs.lock() {
            peers.clear();
        }
        if let Ok(mut peers) = self.presence_peer_sessions.lock() {
            peers.clear();
        }
        if let Ok(mut peers) = self.presence_peer_entities.lock() {
            peers.clear();
        }
        self.voice.on_room_left();
        if let Ok(mut world) = self.world.lock() {
            *world = WorldView::default();
        }
        if let Ok(mut alive) = self.last_host_alive_at.lock() {
            *alive = None;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            *slot = Arc::new(BoxDefs::default());
        }
        self.mesh_entity_id.store(0, Ordering::Relaxed);
        self.set_scene_meshes(Vec::new());
        if let Ok(mut tx) = self.mesh_remount_tx.lock() {
            *tx = None;
        }
        if let Ok(mut enqueued) = self.remount_enqueued_static_uris.lock() {
            enqueued.clear();
        }
        if let Ok(mut tx) = self.texture_fetch_tx.lock() {
            *tx = None;
        }
        // GPU unload is surface-owned; bump + clear remounted/status + empty shell under one lock (x007d).
        self.finish_leave_empty_shell();
        self.clear_pending_textures_and_bump_epoch();
        self.bump_avatar_rig_clear_epoch();
        self.set_local_xr_avatar_anchors(None);
        if let Ok(mut token) = self.liveliness.lock() {
            *token = None;
        }
        if let Ok(mut prev) = self.liveliness_prev.lock() {
            *prev = None;
        }
    }

    /// Host generation change: clear world + Presence watermark (x0023 / x003a).
    /// Also clears `last_world_seal` (same lifetime as `leave_room_local`) so a mid-reset
    /// failure cannot keep a prior generation's seal for PlaceRead (x006c).
    /// x003e: mint new Intent key into `pending_intent_session` only; live publisher keeps
    /// old key + old Token until Room Token for the new pub arrives, then **atomic** swap.
    ///
    /// GPU world mesh is intentionally left until the next remount GET completes (no empty-shell
    /// flash mid-session). In-flight remount jobs (mesh **and** `remounted_blake3` write-back)
    /// are discarded via [`Self::invalidate_remount_for_host_generation`].
    pub fn reset_for_host_generation(&self) {
        self.last_acked_intent_seq
            .store(ACKED_INTENT_SEQ_UNSET, Ordering::Release);
        if let Ok(mut q) = self.grab_release_commits.lock() {
            q.clear();
        }
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.reset_intent_seq_gate();
        }
        if let Ok(mut world) = self.world.lock() {
            *world = WorldView::default();
        }
        if let Ok(mut alive) = self.last_host_alive_at.lock() {
            *alive = None;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            *slot = Arc::new(BoxDefs::default());
        }
        self.mesh_entity_id.store(0, Ordering::Relaxed);
        self.set_scene_meshes(Vec::new());
        self.reset_scene_store_mirror();
        if let Ok(mut enqueued) = self.remount_enqueued_static_uris.lock() {
            enqueued.clear();
        }
        self.invalidate_remount_for_host_generation();
        self.clear_pending_textures_and_bump_epoch();
        self.bump_avatar_rig_clear_epoch();
        self.set_local_xr_avatar_anchors(None);
        if let Ok(mut seal) = self.last_world_seal.lock() {
            *seal = None;
        }
        if let Ok(mut slot) = self.presence_gen_rev.lock() {
            *slot = None;
        }
        self.clear_pending_presence();
        // S16: clear edit watermark + op_chain_hash on host generation rotation so the new host's
        // commits do not collide with the prior generation's scene_rev / chain tip.
        if let Ok(mut edit_rev) = self.last_edit_scene_rev.lock() {
            *edit_rev = None;
            if let Ok(mut hash_slot) = self.last_op_chain_hash.lock() {
                *hash_slot = [0u8; 32];
            }
        }
        self.last_observed_host_scene_rev
            .store(0, Ordering::Relaxed);
        // entity ids belong to the old host generation: until the new Presence maps them again,
        // an unmapped entity is a non-friend (fail-closed) rather than someone else's friend.
        if let Ok(mut peers) = self.presence_peer_entities.lock() {
            peers.clear();
        }

        let installed = self.try_install_pending_for_generation();
        // The pending Intent session now exists (or there is nothing to renew) and the Presence
        // watermark is cleared: both keep voice unarmed from here on, so the flag must not stay
        // up across the blocking Room Token request below (x0151).
        self.host_rotation_in_flight
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let Some((session_pub_b64, access)) = installed else {
            return;
        };

        let Some(access) = access else {
            log::warn!(
                "host generation: joined with live session but no access_token; pending kept, schedule retry"
            );
            self.note_pending_token_failure();
            return;
        };

        let (csr_pem, eph_key) = if zenoh_connect::should_request_world_mtls() {
            match zenoh_connect::EphemeralMtlsIdentity::generate() {
                Ok(eph) => (
                    Some(eph.csr_pem.clone()),
                    Some(eph.private_key_pem().to_string()),
                ),
                Err(err) => {
                    log::warn!("host generation CSR failed: {err:#}");
                    (None, None)
                }
            }
        } else {
            (None, None)
        };
        let world_url = self.get_world_url();
        let room_id = self.get_room_id();
        let refresh_host_inventory = self
            .auth
            .lock()
            .ok()
            .is_some_and(|g| g.host_room_token.is_some());
        match crate::api::world_token::fetch_room_token(
            &world_url,
            room_id.as_ref(),
            &access,
            &session_pub_b64,
            csr_pem.as_deref(),
            "guest",
        ) {
            Ok(guest) => {
                match zenoh_connect::apply_world_mtls_or_allocate(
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
                ) {
                    Ok(Some(id)) => {
                        self.mtls_reopen_pending
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        log::info!(
                            "host generation mTLS cn={} soft_ttl={}s (mtls_reopen_pending)",
                            id.cn,
                            id.expires_in
                        );
                    }
                    Ok(None) => {}
                    Err(err) => log::warn!("host generation mTLS update failed: {err:#}"),
                }
                let local_sub = match crate::api::jwt_sub::sub_unverified(&guest.token) {
                    Ok(s) => s,
                    Err(err) => {
                        log::warn!(
                            "host generation Room Token: bad sub: {err:#}; schedule refresh retry"
                        );
                        if self.has_pending_intent_session_joined() {
                            self.note_pending_token_failure();
                        }
                        return;
                    }
                };
                if self.commit_pending_session_with_token(&session_pub_b64, guest, local_sub) {
                    log::info!(
                        "Room Token + Intent session swapped for new host generation (cnf aligned)"
                    );
                    if refresh_host_inventory {
                        if let Some(access) =
                            self.auth.lock().ok().and_then(|g| g.access_token.clone())
                        {
                            if let Err(err) =
                                crate::room::install_host_inventory_token(self, &access)
                            {
                                log::warn!("host inventory Token after generation failed: {err:#}");
                                if let Ok(mut gate) = self.auth.lock() {
                                    gate.set_host_room_token(None);
                                }
                            }
                        }
                    }
                } else {
                    log::warn!(
                        "host generation commit skipped (leave/newer pending); schedule retry if still joined"
                    );
                    if self.has_pending_intent_session_joined() {
                        self.note_pending_token_failure();
                    }
                }
            }
            Err(err) => {
                log::warn!(
                    "host generation Room Token sync fetch failed: {err:#}; keep old key, retry via refresh"
                );
                if self.has_pending_intent_session_joined() {
                    self.note_pending_token_failure();
                }
            }
        }
    }
}
