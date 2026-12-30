//! `HostCredentialChain` bootstrap/refresh orchestration and `plan_credential_refresh` (x0025 / x003d / #311).

use super::super::timing::{
    deadline_due, earliest_hard_expire, earliest_hard_expire_wall, hard_expire_deadline,
    hard_expire_deadline_wall, hard_expire_or_hint, hard_expire_wall_or_hint,
    optional_deadline_due, refresh_deadline, refresh_deadline_or_hint, refresh_deadline_wall,
    refresh_deadline_wall_or_hint, BYPASS_ROOM_TOKEN_TTL_HINT,
};
use super::super::verify::RoomTokenVerifier;
use super::attestation::fetch_host_attestation;
use super::auth_session::{
    fetch_auth_session, fetch_auth_session_with_pipe_broker, is_invalid_auth_token_error,
    refresh_auth_session, AuthCredentialSource, HostAuthSession,
};
use super::host_token::{fetch_host_token, fetch_host_token_for_refresh, SharedHostHttpAuth};
use anyhow::{anyhow, Context, Result};
use std::time::{Instant, SystemTime};

/// Which credential layers to refresh at `now` (pure; unit-tested).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialRefreshPlan {
    pub refresh_auth: bool,
    /// Auth due implies host re-issue (new Bearer for tokens API).
    pub refresh_host: bool,
    /// Attestation only when its own soft deadline is due (not merely because host/auth refreshed).
    pub refresh_attest: bool,
}

/// Soft-refresh deadlines for auth / host Token / attestation (Instant + optional wall).
#[derive(Debug, Clone, Copy)]
pub struct CredentialSoftDeadlines {
    pub auth_mono: Option<Instant>,
    pub auth_wall: Option<SystemTime>,
    pub host_mono: Instant,
    pub host_wall: Option<SystemTime>,
    pub attest_mono: Instant,
    pub attest_wall: Option<SystemTime>,
}

impl CredentialSoftDeadlines {
    pub fn from_chain(creds: &HostCredentialChain) -> Self {
        Self {
            auth_mono: creds.auth_refresh_at,
            auth_wall: creds.auth_refresh_wall_at,
            host_mono: creds.host_refresh_at,
            host_wall: Some(creds.host_refresh_wall_at),
            attest_mono: creds.attest_refresh_at,
            attest_wall: Some(creds.attest_refresh_wall_at),
        }
    }
}

/// Decide which layers of the credential chain are soft-due.
///
/// A layer is due when **either** Instant or wall clock says so (issue #311 path b: VM pause
/// can freeze Instant while JWT wall expiry advances).
pub fn plan_credential_refresh(
    now_mono: Instant,
    now_wall: SystemTime,
    soft: CredentialSoftDeadlines,
) -> Option<CredentialRefreshPlan> {
    let need_auth = optional_deadline_due(now_mono, soft.auth_mono, now_wall, soft.auth_wall);
    let need_host = deadline_due(now_mono, soft.host_mono, now_wall, soft.host_wall);
    let need_attest = deadline_due(now_mono, soft.attest_mono, now_wall, soft.attest_wall);
    if !need_auth && !need_host && !need_attest {
        return None;
    }
    Some(CredentialRefreshPlan {
        refresh_auth: need_auth,
        refresh_host: need_auth || need_host,
        refresh_attest: need_attest,
    })
}

/// Long-running host credentials: auth JWT → host Room Token → HostAttestation (x0025).
pub struct HostCredentialChain {
    pub auth: HostAuthSession,
    pub auth_refresh_at: Option<Instant>,
    /// Wall soft-due for auth JWT (`None` when ParentBroker / `expires_in=0`).
    pub auth_refresh_wall_at: Option<SystemTime>,
    /// Full auth JWT expiry; `None` when `expires_in=0` (static `ALCHEMY_AUTH_TOKEN`).
    pub auth_hard_expire_at: Option<Instant>,
    pub auth_hard_expire_wall_at: Option<SystemTime>,
    pub host_token: String,
    /// Ed25519 secret for host Token `cnf.spk` HTTP PoP (x0081).
    pub pop_key: alchemy_protocol::wire_crypto::SigningKey,
    /// Host Token `sub` (active compute host / owner-resume).
    pub host_sub: String,
    pub host_refresh_at: Instant,
    pub host_refresh_wall_at: SystemTime,
    pub host_hard_expire_at: Instant,
    pub host_hard_expire_wall_at: SystemTime,
    pub host_attestation: String,
    /// World-assigned generation from last host_keys (x003a). Always >= 1 after bootstrap.
    pub host_generation: u64,
    pub attest_refresh_at: Instant,
    pub attest_refresh_wall_at: SystemTime,
    pub attest_hard_expire_at: Instant,
    pub attest_hard_expire_wall_at: SystemTime,
    /// Zenoh key channel secret (x004e); stable for room lifetime.
    pub wire_cap: String,
    /// Room AEAD key (x0069); rotates with `room_key_epoch` (x007e).
    pub room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
    /// Room key epoch (x007e).
    pub room_key_epoch: u64,
    /// Optional prev from world `RoomKeyGrace` (host Token only · x007e).
    pub room_key_prev: Option<([u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN], u64)>,
    /// Latest Allocation Token for Relay mTLS refresh (x004e).
    pub allocation_token: String,
    /// Shared with inventory workers; updated on host Token refresh (x0081).
    pub http_auth: SharedHostHttpAuth,
}

impl HostCredentialChain {
    pub fn bootstrap(
        auth_url: &str,
        world_url: &str,
        room_id: &str,
        host_pub: &[u8],
        verifier: &RoomTokenVerifier,
    ) -> Result<Self> {
        Self::bootstrap_with_pipe_broker(auth_url, world_url, room_id, host_pub, verifier, None)
    }

    /// Like [`Self::bootstrap`], using a ParentBroker JWT delivered on the supervised pipe.
    pub fn bootstrap_with_pipe_broker(
        auth_url: &str,
        world_url: &str,
        room_id: &str,
        host_pub: &[u8],
        verifier: &RoomTokenVerifier,
        pipe_broker: Option<&alchemy_protocol::host_ipc::ParentBrokerBootstrap>,
    ) -> Result<Self> {
        let auth = fetch_auth_session_with_pipe_broker(auth_url, pipe_broker)
            .context("fetch auth session")?;
        // ParentBroker: parent owns soft refresh via AUTH_PUSH; host only tracks hard expiry.
        let (auth_refresh_at, auth_refresh_wall_at) = match auth.source {
            AuthCredentialSource::ParentBroker => (None, None),
            AuthCredentialSource::PasswordSession | AuthCredentialSource::StaticEnv => (
                refresh_deadline(auth.expires_in),
                refresh_deadline_wall(auth.expires_in),
            ),
        };
        let auth_hard_expire_at = hard_expire_deadline(auth.expires_in);
        let auth_hard_expire_wall_at = hard_expire_deadline_wall(auth.expires_in);
        let (csr_pem, eph_key) = if zenoh_connect::should_request_world_mtls() {
            let eph = zenoh_connect::EphemeralMtlsIdentity::generate()
                .context("ephemeral mTLS CSR (host)")?;
            (
                Some(eph.csr_pem.clone()),
                Some(eph.private_key_pem().to_string()),
            )
        } else {
            (None, None)
        };
        let bundle = fetch_host_token(world_url, room_id, &auth.access_token, csr_pem.as_deref())
            .context("fetch host Room Token")?;
        let claims = verifier
            .verify(&bundle.token)
            .context("host Room Token self-check")?;
        if claims.role != "host" {
            return Err(anyhow!(
                "host Room Token must have role=host (got {})",
                claims.role
            ));
        }
        if claims.sub.is_empty() {
            return Err(anyhow!("host Room Token missing sub"));
        }
        if let Err(err) = zenoh_connect::apply_world_mtls_or_allocate(
            bundle.mtls.as_ref().map(|m| m.client_cert_pem.as_str()),
            eph_key.as_deref(),
            &bundle.wire_cap,
            "host",
            &bundle.allocation_token,
            bundle
                .mtls
                .as_ref()
                .map(|m| m.expires_at.as_str())
                .filter(|s| !s.is_empty()),
        ) {
            log::warn!("host bootstrap mTLS: {err:#}");
        }
        let http_auth = SharedHostHttpAuth::new(
            bundle.token.clone(),
            bundle.pop_key.clone(),
            claims.sub.clone(),
        );
        let (host_attestation, host_generation, attest_ttl) =
            fetch_host_attestation(world_url, room_id, &bundle.token, &bundle.pop_key, host_pub)
                .context("fetch HostAttestation")?;
        Ok(Self {
            auth,
            auth_refresh_at,
            auth_refresh_wall_at,
            auth_hard_expire_at,
            auth_hard_expire_wall_at,
            host_token: bundle.token,
            pop_key: bundle.pop_key,
            host_sub: claims.sub,
            host_refresh_at: refresh_deadline_or_hint(
                bundle.expires_in,
                BYPASS_ROOM_TOKEN_TTL_HINT,
            ),
            host_refresh_wall_at: refresh_deadline_wall_or_hint(
                bundle.expires_in,
                BYPASS_ROOM_TOKEN_TTL_HINT,
            ),
            host_hard_expire_at: hard_expire_or_hint(bundle.expires_in, BYPASS_ROOM_TOKEN_TTL_HINT),
            host_hard_expire_wall_at: hard_expire_wall_or_hint(
                bundle.expires_in,
                BYPASS_ROOM_TOKEN_TTL_HINT,
            ),
            host_attestation,
            host_generation,
            attest_refresh_at: refresh_deadline_or_hint(attest_ttl, BYPASS_ROOM_TOKEN_TTL_HINT),
            attest_refresh_wall_at: refresh_deadline_wall_or_hint(
                attest_ttl,
                BYPASS_ROOM_TOKEN_TTL_HINT,
            ),
            attest_hard_expire_at: hard_expire_or_hint(attest_ttl, BYPASS_ROOM_TOKEN_TTL_HINT),
            attest_hard_expire_wall_at: hard_expire_wall_or_hint(
                attest_ttl,
                BYPASS_ROOM_TOKEN_TTL_HINT,
            ),
            wire_cap: bundle.wire_cap,
            room_key: bundle.room_key,
            room_key_epoch: bundle.room_key_epoch,
            room_key_prev: bundle.room_key_prev,
            allocation_token: bundle.allocation_token,
            http_auth,
        })
    }

    /// Earliest hard expiry across auth / host token / attestation.
    pub fn hard_expire_at(&self) -> Option<Instant> {
        earliest_hard_expire(&[
            self.auth_hard_expire_at,
            Some(self.host_hard_expire_at),
            Some(self.attest_hard_expire_at),
        ])
    }

    /// Earliest wall-clock hard expiry across auth / host token / attestation.
    pub fn hard_expire_wall_at(&self) -> Option<SystemTime> {
        earliest_hard_expire_wall(&[
            self.auth_hard_expire_wall_at,
            Some(self.host_hard_expire_wall_at),
            Some(self.attest_hard_expire_wall_at),
        ])
    }

    /// Apply a parent IPC `AUTH_PUSH` (x009f). Updates access JWT + hard expiry and
    /// schedules an immediate host Room Token re-issue on the next plan.
    ///
    /// Rejects when auth source is not [`AuthCredentialSource::ParentBroker`] so a
    /// PasswordSession / StaticEnv host cannot lose self-refresh via a mistaken push.
    ///
    /// Returns `true` when the access token string changed (caller should refresh host).
    pub fn apply_parent_auth_push(
        &mut self,
        push: &alchemy_protocol::host_ipc::AuthPush,
    ) -> Result<bool> {
        if self.auth.source != AuthCredentialSource::ParentBroker {
            return Err(anyhow!(
                "AUTH_PUSH rejected: auth source is {:?}, not ParentBroker",
                self.auth.source
            ));
        }
        if push.expires_in == 0 {
            return Err(anyhow!("AUTH_PUSH rejected: expires_in must be ≥ 1"));
        }
        let changed = self.auth.access_token != push.access_jwt;
        self.auth.access_token = push.access_jwt.clone();
        self.auth.refresh_token = None;
        self.auth.expires_in = push.expires_in;
        self.auth_refresh_at = None;
        self.auth_refresh_wall_at = None;
        self.auth_hard_expire_at = hard_expire_deadline(self.auth.expires_in);
        self.auth_hard_expire_wall_at = hard_expire_deadline_wall(self.auth.expires_in);
        // Soft-due host Token soon so the new Bearer is used before the old JWT dies.
        self.host_refresh_at = Instant::now();
        self.host_refresh_wall_at = SystemTime::now();
        log::info!(
            "applied parent AUTH_PUSH (expires_in={}s, access_changed={changed})",
            self.auth.expires_in
        );
        Ok(changed)
    }

    /// Apply a precomputed refresh plan (x003d: caller owns `plan_credential_refresh` timing).
    /// Returns `true` when `host_attestation` rotated (caller should rebuild sealed Manifest).
    pub fn apply_credential_plan(
        &mut self,
        plan: CredentialRefreshPlan,
        auth_url: &str,
        world_url: &str,
        room_id: &str,
        host_pub: &[u8],
        verifier: &RoomTokenVerifier,
    ) -> Result<bool> {
        if plan.refresh_auth {
            self.refresh_auth(auth_url)?;
        }
        if plan.refresh_host {
            match self.refresh_host_token(world_url, room_id, verifier) {
                Ok(()) => {}
                Err(err)
                    if !plan.refresh_auth
                        && self.auth.source != AuthCredentialSource::ParentBroker
                        && is_invalid_auth_token_error(&err) =>
                {
                    // Issue #311 path b: Instant soft TTL still green but wall JWT expired.
                    log::warn!(
                        "host Token refresh saw invalid_auth_token; forcing auth refresh then retry once: {err:#}"
                    );
                    self.refresh_auth(auth_url)?;
                    self.refresh_host_token(world_url, room_id, verifier)?;
                }
                Err(err) => return Err(err),
            }
        }
        if plan.refresh_attest {
            self.refresh_attestation(world_url, room_id, host_pub)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn refresh_auth(&mut self, auth_url: &str) -> Result<()> {
        if self.auth.source == AuthCredentialSource::ParentBroker {
            // Soft auth deadline is never set for ParentBroker; if we get here, wait for push.
            return Err(anyhow!(
                "ParentBroker auth soft-refresh skipped; awaiting parent AUTH_PUSH"
            ));
        }
        if let Some(rt) = self.auth.refresh_token.clone() {
            match refresh_auth_session(auth_url, &rt) {
                Ok(sess) => {
                    self.auth_refresh_at = refresh_deadline(sess.expires_in);
                    self.auth_refresh_wall_at = refresh_deadline_wall(sess.expires_in);
                    self.auth_hard_expire_at = hard_expire_deadline(sess.expires_in);
                    self.auth_hard_expire_wall_at = hard_expire_deadline_wall(sess.expires_in);
                    self.auth = sess;
                    log::info!("refreshed auth JWT via refresh_token");
                    return Ok(());
                }
                Err(err) => log::warn!("auth refresh_token failed ({err:#}); re-login"),
            }
        }
        let sess = fetch_auth_session(auth_url).context("re-login auth session")?;
        let (auth_refresh_at, auth_refresh_wall_at) = match sess.source {
            AuthCredentialSource::ParentBroker => (None, None),
            AuthCredentialSource::PasswordSession | AuthCredentialSource::StaticEnv => (
                refresh_deadline(sess.expires_in),
                refresh_deadline_wall(sess.expires_in),
            ),
        };
        self.auth_refresh_at = auth_refresh_at;
        self.auth_refresh_wall_at = auth_refresh_wall_at;
        self.auth_hard_expire_at = hard_expire_deadline(sess.expires_in);
        self.auth_hard_expire_wall_at = hard_expire_deadline_wall(sess.expires_in);
        self.auth = sess;
        log::info!("refreshed auth JWT via login / ALCHEMY_AUTH_TOKEN");
        Ok(())
    }

    fn refresh_host_token(
        &mut self,
        world_url: &str,
        room_id: &str,
        verifier: &RoomTokenVerifier,
    ) -> Result<()> {
        let (csr_pem, eph_key) = if zenoh_connect::should_request_world_mtls() {
            match zenoh_connect::EphemeralMtlsIdentity::generate() {
                Ok(eph) => (
                    Some(eph.csr_pem.clone()),
                    Some(eph.private_key_pem().to_string()),
                ),
                Err(err) => {
                    log::warn!("host refresh CSR failed: {err:#}");
                    (None, None)
                }
            }
        } else {
            (None, None)
        };
        let bundle = fetch_host_token_for_refresh(
            world_url,
            room_id,
            &self.auth.access_token,
            csr_pem.as_deref(),
        )
        .context("refresh host Room Token")?;
        let claims = verifier
            .verify(&bundle.token)
            .context("refreshed host Room Token verify")?;
        if claims.role != "host" {
            return Err(anyhow!(
                "refreshed host Room Token must have role=host (got {})",
                claims.role
            ));
        }
        if claims.sub.is_empty() {
            return Err(anyhow!("refreshed host Room Token missing sub"));
        }
        self.host_token = bundle.token.clone();
        self.pop_key = bundle.pop_key.clone();
        self.host_sub = claims.sub.clone();
        self.http_auth
            .update(bundle.token, bundle.pop_key, claims.sub)
            .context("update SharedHostHttpAuth")?;
        // wire_cap is room-lifetime stable (Zenoh keys fixed at boot).
        // room_key / epoch may rotate (x007e); caller syncs SharedRoomAead via apply_room_aead.
        if self.wire_cap.is_empty() {
            self.wire_cap = bundle.wire_cap.clone();
        } else if !bundle.wire_cap.is_empty() && bundle.wire_cap != self.wire_cap {
            log::warn!("host Token refresh wire_cap changed (ignored; keys stay on boot cap)");
        }
        self.room_key = bundle.room_key;
        self.room_key_epoch = bundle.room_key_epoch;
        self.room_key_prev = bundle.room_key_prev;
        self.allocation_token = bundle.allocation_token.clone();
        let ttl = bundle.expires_in;
        self.host_refresh_at = refresh_deadline_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.host_refresh_wall_at = refresh_deadline_wall_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.host_hard_expire_at = hard_expire_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.host_hard_expire_wall_at = hard_expire_wall_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        // Refresh mTLS PEM files (x0068 NotAfter ≈ soft TTL). Host does not mid-flight
        // reopen Zenoh; established TLS usually continues. Crash/restart or transport
        // reconnect uses these files — keep Token refresh healthy on WAN.
        match zenoh_connect::apply_world_mtls_or_allocate(
            bundle.mtls.as_ref().map(|m| m.client_cert_pem.as_str()),
            eph_key.as_deref(),
            &bundle.wire_cap,
            "host",
            &self.allocation_token,
            bundle
                .mtls
                .as_ref()
                .map(|m| m.expires_at.as_str())
                .filter(|s| !s.is_empty()),
        ) {
            Ok(Some(id)) => {
                log::info!(
                    "refreshed host mTLS cert files cn={} soft_ttl={}s (no mid-flight reopen; next open / reconnect)",
                    id.cn,
                    id.expires_in
                );
            }
            Ok(None) => {}
            Err(err) => log::warn!("host mTLS refresh failed: {err:#}"),
        }
        log::info!("refreshed host Room Token (ttl={ttl}s)");
        Ok(())
    }

    fn refresh_attestation(
        &mut self,
        world_url: &str,
        room_id: &str,
        host_pub: &[u8],
    ) -> Result<()> {
        let (attestation, generation, ttl) = fetch_host_attestation(
            world_url,
            room_id,
            &self.host_token,
            &self.pop_key,
            host_pub,
        )
        .context("refresh HostAttestation")?;
        self.host_attestation = attestation;
        self.host_generation = generation;
        self.attest_refresh_at = refresh_deadline_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.attest_refresh_wall_at =
            refresh_deadline_wall_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.attest_hard_expire_at = hard_expire_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        self.attest_hard_expire_wall_at = hard_expire_wall_or_hint(ttl, BYPASS_ROOM_TOKEN_TTL_HINT);
        log::info!("refreshed HostAttestation (ttl={ttl}s generation={generation})");
        Ok(())
    }
}
