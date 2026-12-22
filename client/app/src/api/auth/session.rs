//! Auth session state, token refresh deadlines, and room-join gate transitions.

use serde::Deserialize;
use std::time::{Duration, Instant};

/// Fraction of TTL at which client re-fetches (P1-1).
pub const TOKEN_REFRESH_FRACTION: f64 = 0.8;

#[derive(Debug, Clone, Deserialize)]
pub struct AuthUser {
    pub user_id: String,
    pub username: String,
    pub email: String,
    /// From auth session payload; absent / false → treat as unverified (#527).
    #[serde(default)]
    pub email_verified: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthSession {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: u64,
    #[serde(default)]
    pub refresh_token: Option<String>,
    pub user: AuthUser,
}

#[derive(Debug, Clone, Default)]
pub struct AuthGate {
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub room_token: Option<String>,
    /// Compute-host path: JWT `role=host` for Intent re-bind (non-owner takeover · x0081).
    /// Owner take-out uses guest+session / `owner_sub` on the host (x0098) and does not
    /// require this slot. Live Intent / Presence / mTLS stay on [`Self::room_token`]
    /// (`guest` CN — WAN ACL).
    pub host_room_token: Option<String>,
    pub local_sub: Option<String>,
    /// Known room owner `sub` (from worlds catalog / join metadata) for UI permission gate (s-887).
    pub room_owner_sub: Option<String>,
    /// When `Instant::now() >= deadline`, refresh access (None = do not auto-refresh).
    pub access_deadline: Option<Instant>,
    /// Full access JWT expiry (x009f parent→host AUTH_PUSH remaining TTL).
    pub access_hard_expire: Option<Instant>,
    /// When `Instant::now() >= deadline`, re-issue Room Token.
    pub room_deadline: Option<Instant>,
    /// After Room Token refresh: declare new `…/alive/{sub}/{jti}` after the next Intent put (x0022).
    pub liveliness_rebind: bool,
    /// After rebind declare: drop the previous liveliness token on the *following* Intent put.
    /// Keeps old key alive one more put; host also defers liveliness reclaim with grace.
    pub liveliness_retire_prev: bool,
    /// x014b: `allow_p2p` from the latest **guest** Room Token response (the live session Token
    /// in [`Self::room_token`]; `host_room_token` responses are not recorded). `false` when
    /// absent / not joined.
    /// Informational this wave: the voice WAN is Relay-only (mTLS client to the configured
    /// Relay); a `true` value must not open any peer path.
    pub allow_p2p: bool,
}

impl AuthGate {
    pub fn is_authenticated(&self) -> bool {
        self.access_token.is_some()
    }

    pub fn is_joined(&self) -> bool {
        self.room_token.is_some()
    }

    pub fn clear_session(&mut self) {
        self.access_token = None;
        self.refresh_token = None;
        self.user_id = None;
        self.username = None;
        self.room_token = None;
        self.allow_p2p = false;
        self.host_room_token = None;
        self.local_sub = None;
        self.room_owner_sub = None;
        self.access_deadline = None;
        self.access_hard_expire = None;
        self.room_deadline = None;
        self.liveliness_rebind = false;
        self.liveliness_retire_prev = false;
    }

    pub fn apply_auth_session(&mut self, session: AuthSession) {
        self.access_deadline = refresh_deadline(session.expires_in);
        self.access_hard_expire = hard_expire_deadline(session.expires_in);
        self.access_token = Some(session.access_token);
        self.refresh_token = session.refresh_token;
        self.user_id = Some(session.user.user_id);
        self.username = Some(session.user.username);
    }

    /// Swap in the access token issued by Terms re-consent (x014a) and **keep** the current
    /// refresh token: `POST /tos` issues no refresh token, and its next rotation already
    /// mints a JWT carrying the updated `tos_version`.
    pub fn apply_reconsent_session(&mut self, session: AuthSession) {
        let keep_refresh = self.refresh_token.take();
        self.apply_auth_session(session);
        if self.refresh_token.is_none() {
            self.refresh_token = keep_refresh;
        }
    }

    /// Remaining access JWT TTL seconds for host AUTH_PUSH (≥1).
    /// `None` when hard expiry is untracked **or already past** (do not push expired JWT).
    pub fn access_expires_in_remaining(&self) -> Option<u64> {
        let at = self.access_hard_expire?;
        let now = Instant::now();
        if now >= at {
            return None;
        }
        let secs = at.duration_since(now).as_secs();
        Some(secs.max(1))
    }

    pub fn apply_room(
        &mut self,
        room_token: String,
        local_sub: String,
        expires_in: u64,
        allow_p2p: bool,
    ) {
        self.room_token = Some(room_token);
        self.allow_p2p = allow_p2p;
        self.local_sub = Some(local_sub);
        // Reset prior room's owner_sub fail-closed on room switch; `room_bind` / `WorldsList`
        // repopulates it for the newly joined room (s-887).
        self.room_owner_sub = None;
        self.room_deadline = refresh_deadline(expires_in);
        // Initial join declares liveliness explicitly; refresh sets rebind via `apply_room_refresh`.
        self.liveliness_rebind = false;
        self.liveliness_retire_prev = false;
    }

    /// Room Token refresh: keep join, schedule liveliness rebind after next Intent put.
    /// Caller should also `intent_session.mark_bind_pending()` (x0023).
    pub fn apply_room_refresh(
        &mut self,
        room_token: String,
        local_sub: String,
        expires_in: u64,
        allow_p2p: bool,
    ) {
        self.room_token = Some(room_token);
        self.allow_p2p = allow_p2p;
        self.local_sub = Some(local_sub);
        self.room_deadline = refresh_deadline(expires_in);
        self.liveliness_rebind = true;
        self.liveliness_retire_prev = false;
    }

    pub fn clear_room(&mut self) {
        self.room_token = None;
        self.allow_p2p = false;
        self.host_room_token = None;
        self.local_sub = None;
        self.room_owner_sub = None;
        self.room_deadline = None;
        self.liveliness_rebind = false;
        self.liveliness_retire_prev = false;
    }

    pub fn set_host_room_token(&mut self, token: Option<String>) {
        self.host_room_token = token;
    }

    pub fn set_room_owner_sub(&mut self, owner_sub: Option<String>) {
        self.room_owner_sub = owner_sub.filter(|s| !s.trim().is_empty());
    }
}

/// Instant at which a token with `expires_in` seconds should be refreshed, or `None` if TTL is 0.
pub fn refresh_deadline(expires_in: u64) -> Option<Instant> {
    if expires_in == 0 {
        return None;
    }
    let secs = ((expires_in as f64) * TOKEN_REFRESH_FRACTION).floor() as u64;
    Some(Instant::now() + Duration::from_secs(secs.max(1)))
}

/// Instant at which a token with `expires_in` is fully expired, or `None` if TTL is 0.
pub fn hard_expire_deadline(expires_in: u64) -> Option<Instant> {
    if expires_in == 0 {
        return None;
    }
    Some(Instant::now() + Duration::from_secs(expires_in))
}
