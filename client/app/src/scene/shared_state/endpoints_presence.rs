//! Endpoint configuration, Presence peer lookup, host liveness, and Desktop→XR mirror publishers.
//!
//! Guarantees: consistent env/verifier retargeting on room or operator switches, atomic auth-work
//! epoch invalidation, and fail-closed peer/SoftLease lookups.
//! Non-guarantees: room lifecycle teardown (`room_lifecycle`), AEAD rotation (`room_aead`), or
//! display-frame pose resolution (`display_frame`).

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use crate::scene::pose_uniforms::{MoveIntent, ACKED_INTENT_SEQ_UNSET};

use super::state::SharedState;

impl SharedState {
    pub fn get_auth_url(&self) -> String {
        self.auth_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn get_world_url(&self) -> String {
        self.world_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn get_assets_url(&self) -> String {
        self.assets_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn get_zenoh_connect(&self) -> String {
        self.zenoh_connect
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Snapshot of the active room id (x0017 / x007c).
    pub fn get_room_id(&self) -> Arc<str> {
        self.room_id
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// First other Presence `sub` for Graceful Handover nomination (x0080).
    pub fn first_presence_peer_sub(&self) -> Option<String> {
        self.presence_peer_subs
            .lock()
            .ok()
            .and_then(|g| g.first().cloned())
    }

    /// Announced `(entity_id, session_pub)` for a remote peer `sub` (x014d).
    /// `None` if the peer is unknown or the host has not announced its key.
    pub fn peer_session(&self, sub: &str) -> Option<crate::peer_presence::PeerSession> {
        self.presence_peer_sessions
            .lock()
            .ok()
            .and_then(|g| g.get(sub).copied())
    }

    /// Retarget room id + seal/attestation verifiers + process `ROOM_ID` env (x007c).
    ///
    /// HostSupervisor children inherit env, so `ROOM_ID` must match before spawn.
    /// Caller must Leave first if already joined (bus keys bind the previous id), and
    /// must restart a supervised host when the id changes (`ensure_running_for_room`).
    pub fn set_room_id(&self, room_id: Arc<str>) {
        if let Err(err) = self.manifest_seal.set_expected_room_id(room_id.as_ref()) {
            log::error!("manifest_seal retarget failed: {err:#}");
        }
        if let Err(err) = self.host_attest.set_expected_room_id(room_id.as_ref()) {
            log::error!("host_attest retarget failed: {err:#}");
        }
        std::env::set_var("ROOM_ID", room_id.as_ref());
        *self.room_id.lock().unwrap_or_else(|p| p.into_inner()) = room_id;
    }

    /// Apply operator endpoints. Always updates SharedState + syncs process env
    /// (`AUTH_URL` / `WORLD_URL` / `ASSETS_URL` / `ZENOH_CONNECT`).
    /// Host child inherits **AUTH/WORLD/ZENOH** at spawn (`ASSETS_URL` is for this
    /// client / tooling; host-server does not read it).
    /// Already-Running host-server keeps its old env — after Official/Custom switch,
    /// stop and Host again so the child picks up new URLs (same as ZENOH retarget).
    /// UI ApplyOperatorEndpoints wins over a prior boot-time env for this process.
    pub fn apply_endpoints(&self, ep: &crate::prefs::operator::Endpoints) {
        // s-974 / s-1101: any endpoint retarget invalidates in-flight probes/boot-restore
        // and retargets the runtime Assets Bearer gate to the new normalized 3-tuple scope.
        self.cancel_boot_restore();
        self.invalidate_pre_connect_probe();
        self.assets_operator_gate
            .retarget(&ep.auth_url, &ep.world_url, &ep.assets_url);
        *self.auth_url.lock().unwrap_or_else(|p| p.into_inner()) = ep.auth_url.clone();
        *self.world_url.lock().unwrap_or_else(|p| p.into_inner()) = ep.world_url.clone();
        *self.assets_url.lock().unwrap_or_else(|p| p.into_inner()) = ep.assets_url.clone();
        *self.zenoh_connect.lock().unwrap_or_else(|p| p.into_inner()) = ep.zenoh_connect.clone();
        self.clear_pending_textures_for_endpoint_switch();
        self.clear_federated_asset_authorities();
        self.bump_avatar_rig_clear_epoch();
        self.set_local_xr_avatar_anchors(None);
        std::env::set_var("AUTH_URL", &ep.auth_url);
        std::env::set_var("WORLD_URL", &ep.world_url);
        std::env::set_var("ASSETS_URL", &ep.assets_url);
        std::env::set_var("ZENOH_CONNECT", &ep.zenoh_connect);
        // s-973: retarget drops stale keys fail-closed and kicks an async background refresh
        // only when world_url actually changed — never blocks the UI thread on HTTP.
        if self.world_jwks.retarget_world(&ep.world_url) {
            self.world_jwks.request_refresh();
        }
    }

    /// Current generation of the runtime [`crate::api::operator::AssetsOperatorGate`] (s-1101).
    pub fn assets_operator_gate_gen(&self) -> u64 {
        self.assets_operator_gate.generation()
    }

    /// Record a pre-connect decision on the runtime Assets Bearer gate if still current (s-1101).
    pub fn record_assets_operator_decision(
        &self,
        gate_gen: u64,
        auth_url: &str,
        world_url: &str,
        assets_url: &str,
        decision: &crate::api::operator::PreConnectDecision,
    ) -> bool {
        self.assets_operator_gate
            .record_decision(gate_gen, auth_url, world_url, assets_url, decision)
    }

    /// Fail-closed check before sending an automatic Bearer request to `assets_url` (s-1101).
    pub fn check_assets_bearer_allowed(
        &self,
        assets_url: &str,
    ) -> Result<(), crate::api::operator::AssetsBearerBlocked> {
        self.assets_operator_gate.check_bearer_send(assets_url)
    }

    /// Snapshot of operator-approved external Assets authorities for the active site (s-1116).
    pub fn get_federated_asset_authorities(
        &self,
    ) -> Vec<crate::api::federation::AllowedAssetAuthority> {
        self.federated_asset_authorities
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Replace the active site's approved external Assets authorities (s-1116).
    pub fn set_federated_asset_authorities(
        &self,
        authorities: Vec<crate::api::federation::AllowedAssetAuthority>,
    ) {
        *self
            .federated_asset_authorities
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = authorities;
    }

    /// Immediately clear approved external Assets authorities (endpoint switch / logout · s-1116).
    pub fn clear_federated_asset_authorities(&self) {
        self.federated_asset_authorities
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    /// Zero shared locomotion / Grab (x0053 present handoff). Call only on ownership edges.
    pub fn clear_move_intent(&self) {
        if let Ok(mut slot) = self.intent.lock() {
            *slot = MoveIntent::default();
        }
    }

    /// Sticky Home status: if an asset failure is recorded and `home_status` differs,
    /// overwrite it and return `true` (caller may open Home **once** on that edge).
    /// Already-applied overlay returns `false` so Inventory / Settings are not yanked
    /// every `about_to_wait` / redraw (x0048 / x007f handthrough).
    /// Skips while status looks busy (`…` / `...`) so "Signing in…" is not clobbered.
    pub fn overlay_asset_home_status(&self, home_status: &mut String) -> bool {
        if home_status.ends_with('…') || home_status.ends_with("...") {
            return false;
        }
        let guard = self
            .asset_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(msg) = guard.as_ref() else {
            return false;
        };
        if home_status.as_str() == msg.as_str() {
            return false;
        }
        *home_status = msg.clone();
        true
    }

    /// Invalidate in-flight auth-http / join / host workers (Logout, XR leave).
    pub fn bump_auth_work_epoch(&self) -> u64 {
        self.cancel_boot_restore();
        self.auth_work_epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn auth_work_epoch(&self) -> u64 {
        self.auth_work_epoch.load(Ordering::SeqCst)
    }

    pub fn auth_work_is_current(&self, epoch: u64) -> bool {
        self.auth_work_epoch() == epoch
    }

    pub fn local_user_root(&self) -> u32 {
        self.local_user_root.load(Ordering::Relaxed)
    }

    pub fn set_local_user_root(&self, entity_id: u32) {
        let prev = self.local_user_root.swap(entity_id, Ordering::Relaxed);
        if prev != entity_id {
            self.last_acked_intent_seq
                .store(ACKED_INTENT_SEQ_UNSET, Ordering::Release);
        }
        // Anchor changed — drop Redraw-frame eye cache until next begin_display_frame.
        if let Ok(mut slot) = self.eye_pose_cache.lock() {
            *slot = None;
        }
    }

    /// Monotonic epoch signalling surfaces to release all local avatar secondary-bone rigs (s-1111).
    pub fn avatar_rig_clear_epoch(&self) -> u64 {
        self.avatar_rig_clear_epoch.load(Ordering::Acquire)
    }

    /// Signal all surfaces to clear their client-local [`crate::scene::avatar_rig::AvatarRigPool`] (s-1111).
    pub fn bump_avatar_rig_clear_epoch(&self) {
        self.avatar_rig_clear_epoch.fetch_add(1, Ordering::Release);
    }

    /// Store or clear the latest XR-tracked local avatar world anchors (s-1111).
    pub fn set_local_xr_avatar_anchors(
        &self,
        anchors: Option<crate::scene::avatar_rig::LocalXrAvatarAnchors>,
    ) {
        if let Ok(mut slot) = self.local_xr_avatar_anchors.lock() {
            *slot = anchors;
        }
    }

    /// Read the latest XR-tracked local avatar world anchors, if active (s-1111).
    pub fn local_xr_avatar_anchors(
        &self,
    ) -> Option<crate::scene::avatar_rig::LocalXrAvatarAnchors> {
        self.local_xr_avatar_anchors.lock().ok().and_then(|g| *g)
    }

    /// Stash a decoded `PresenceState` that arrived before Manifest attested `host_pub` (s-828).
    /// Replaces any older pending entry (bounded to 1 slot).
    pub(crate) fn stash_pending_presence(
        &self,
        room_epoch: u64,
        state: alchemy_protocol::PresenceState,
    ) {
        if let Ok(mut slot) = self.pending_presence.lock() {
            slot.stash(room_epoch, state);
        }
    }

    /// Take and clear any stashed `PresenceState` matching `current_room_epoch` (s-828).
    pub(crate) fn take_pending_presence(
        &self,
        current_room_epoch: u64,
    ) -> Option<crate::bus::presence::PendingPresence> {
        self.pending_presence
            .lock()
            .ok()
            .and_then(|mut s| s.take_for_epoch(current_room_epoch))
    }

    /// Discard any stashed `PresenceState` (Leave / host-generation reset · s-828).
    pub(crate) fn clear_pending_presence(&self) {
        if let Ok(mut slot) = self.pending_presence.lock() {
            slot.clear();
        }
    }

    /// Local actor id hashed from the active Room Token `sub`, or `0` if not signed in.
    pub fn local_actor_id(&self) -> u64 {
        self.auth
            .lock()
            .ok()
            .and_then(|g| {
                g.local_sub
                    .as_deref()
                    .map(alchemy_shared_sim::actor_id_from_sub)
            })
            .unwrap_or(0)
    }

    /// True when `entity_id` currently has an active SoftLease held by a **remote** peer (S10).
    pub fn is_peer_soft_leased(&self, entity_id: u32) -> bool {
        let local_actor = self.local_actor_id();
        self.soft_lease_hints
            .lock()
            .ok()
            .and_then(|mut t| t.holder_of(entity_id, std::time::Instant::now()))
            .is_some_and(|holder| local_actor == 0 || holder != local_actor)
    }

    /// Host Frame / Presence / Manifest accepted — keepalive for Live stall UX (x007c).
    pub fn note_host_alive(&self) {
        if let Ok(mut slot) = self.last_host_alive_at.lock() {
            *slot = Some(Instant::now());
        }
    }

    /// Instant of last [`Self::note_host_alive`], if any.
    pub fn last_host_alive_at(&self) -> Option<Instant> {
        self.last_host_alive_at.lock().ok().and_then(|g| *g)
    }

    /// Desktop → XR: publish Drive rows + inventory status (x007f).
    ///
    /// `put_back_ok`: `Some` only for put_back outcomes so XR can wait on revision + flag
    /// without parsing status text (x00ce). `put_back_correlation` echoes the peer token.
    /// Returns `false` when the mirror lock is poisoned (caller may keep correlation).
    pub fn publish_inventory_mirror(
        &self,
        nodes: Vec<(String, String, String)>,
        status: String,
        put_back_ok: Option<bool>,
        put_back_correlation: Option<u64>,
    ) -> bool {
        let Ok(mut m) = self.inventory_mirror.lock() else {
            log::warn!("inventory_mirror lock poisoned — XR list not updated");
            return false;
        };
        m.nodes = nodes;
        m.status = status;
        m.last_put_back_ok = put_back_ok;
        m.last_put_back_correlation = if put_back_ok.is_some() {
            put_back_correlation
        } else {
            None
        };
        m.revision = m.revision.saturating_add(1);
        true
    }

    /// Desktop → XR: publish Drive rows + inventory status + Spatial VCS state (s-1105).
    pub fn publish_inventory_mirror_with_vcs(
        &self,
        nodes: Vec<(String, String, String)>,
        status: String,
        vcs_repos: std::collections::BTreeMap<String, String>,
        vcs_status: String,
        put_back_ok: Option<bool>,
        put_back_correlation: Option<u64>,
    ) -> bool {
        let Ok(mut m) = self.inventory_mirror.lock() else {
            log::warn!("inventory_mirror lock poisoned — XR list not updated");
            return false;
        };
        m.nodes = nodes;
        m.status = status;
        m.vcs_repos = vcs_repos;
        m.vcs_status = vcs_status;
        m.last_put_back_ok = put_back_ok;
        m.last_put_back_correlation = if put_back_ok.is_some() {
            put_back_correlation
        } else {
            None
        };
        m.revision = m.revision.saturating_add(1);
        true
    }

    /// Desktop → XR: publish Worlds catalog rows + status + lifecycle state + verified resume room (x0124 / s-989 / s-990 / s-991).
    pub fn publish_worlds_mirror(
        &self,
        rooms: Vec<crate::system_ui::WorldsCatalogRow>,
        status: String,
        catalog_state: crate::system_ui::WorldsCatalogState,
        resume_room_id: Option<String>,
    ) -> bool {
        let Ok(mut m) = self.worlds_mirror.lock() else {
            log::warn!("worlds_mirror lock poisoned — XR catalog not updated");
            return false;
        };
        m.rooms = rooms;
        m.status = status;
        m.catalog_state = catalog_state;
        m.resume_room_id = resume_room_id;
        m.revision = m.revision.saturating_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    struct EnvRestoreGuard {
        saved: [(&'static str, Option<String>); 4],
    }

    impl EnvRestoreGuard {
        fn capture() -> Self {
            Self {
                saved: [
                    ("AUTH_URL", std::env::var("AUTH_URL").ok()),
                    ("WORLD_URL", std::env::var("WORLD_URL").ok()),
                    ("ASSETS_URL", std::env::var("ASSETS_URL").ok()),
                    ("ZENOH_CONNECT", std::env::var("ZENOH_CONNECT").ok()),
                ],
            }
        }
    }

    impl Drop for EnvRestoreGuard {
        fn drop(&mut self) {
            for (k, v) in &self.saved {
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    #[test]
    fn apply_endpoints_does_not_block_on_stalled_world_jwks(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let _env_lock = crate::prefs::operator::prefs_env_lock_for_tests();
        let _env_restore = EnvRestoreGuard::capture();

        // Accept TCP and hold without responding (simulating a 10s-stalled World server).
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let stalled_world_url = format!("http://{}", listener.local_addr()?);
        let (arrived_tx, arrived_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let server = thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                let _ = arrived_tx.send(());
                let _ = done_rx.recv_timeout(Duration::from_secs(10));
            }
        });

        let shared = SharedState::new_for_test();
        // Point at the stalled World server before starting the background worker so the
        // initial fetch immediately connects and stalls without waiting on 127.0.0.1:1.
        let ep_stalled = crate::prefs::operator::Endpoints {
            auth_url: "http://127.0.0.1:4002".into(),
            world_url: stalled_world_url.clone(),
            assets_url: "http://127.0.0.1:4004".into(),
            zenoh_connect: "tcp/127.0.0.1:7447".into(),
        };
        shared.apply_endpoints(&ep_stalled);
        shared.world_jwks.spawn_background_refresh();

        // Confirm the background fetch has actually reached the stalled World server.
        arrived_rx.recv_timeout(Duration::from_secs(2))?;

        // Switching endpoints while World A is stalled must return immediately without blocking.
        let ep_next = crate::prefs::operator::Endpoints {
            auth_url: "http://127.0.0.1:4002".into(),
            world_url: "http://127.0.0.1:4999".into(),
            assets_url: "http://127.0.0.1:4004".into(),
            zenoh_connect: "tcp/127.0.0.1:7447".into(),
        };
        let started = Instant::now();
        shared.apply_endpoints(&ep_next);
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(200),
            "apply_endpoints must not block UI thread on stalled World JWKS (took {elapsed:?})"
        );
        assert_eq!(shared.get_world_url(), ep_next.world_url);
        assert!(
            !shared.world_jwks.has_usable_keys(),
            "cache must remain fail-closed while World JWKS is unpopulated"
        );

        let _ = done_tx.send(());
        let _ = server.join();
        Ok(())
    }

    #[test]
    fn s1116_apply_endpoints_clears_stale_federated_asset_authorities() {
        let _env_lock = crate::prefs::operator::prefs_env_lock_for_tests();
        let _env_restore = EnvRestoreGuard::capture();

        let shared = SharedState::new_for_test();
        shared.set_federated_asset_authorities(vec![
            crate::api::federation::AllowedAssetAuthority {
                authority: "assets.mori.example".into(),
                scheme: "https".into(),
                operator_id: Some("22222222-2222-4222-8222-222222222222".into()),
            },
        ]);
        assert_eq!(shared.get_federated_asset_authorities().len(), 1);

        // Switching operator endpoints must immediately drop the previous site's allowlist.
        let ep_next = crate::prefs::operator::Endpoints {
            auth_url: "https://auth.site-b.example".into(),
            world_url: "https://world.site-b.example".into(),
            assets_url: "https://assets.site-b.example".into(),
            zenoh_connect: "tls/relay.site-b.example:7447".into(),
        };
        shared.apply_endpoints(&ep_next);
        assert!(
            shared.get_federated_asset_authorities().is_empty(),
            "stale external asset authorities must be cleared on endpoint switch"
        );

        let uri = "alch://assets.mori.example/blob/fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a";
        assert!(
            crate::api::assets_fetch::resolve_asset_uri_target(
                uri,
                &shared.get_assets_url(),
                &shared.get_federated_asset_authorities(),
            )
            .is_err(),
            "former site's external authority must fail closed after endpoint switch"
        );
    }
}
