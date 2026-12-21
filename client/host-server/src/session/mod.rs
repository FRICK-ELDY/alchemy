//! Intent session binding (x0023 P2-2) + role→capability (x002a) + cnf (x003e).
//!
//! Guarantees: Room Token alone cannot forge steady Intent; seq must advance;
//! bind requires JWT + matching Ed25519 sig + `cnf.spk` == `session_pub`;
//! bind stores Intent caps **and JWT `role`** from `role` (frozen until re-bind —
//! mid-session role change is non-goal). Stolen JWT cannot bind with a different
//! session key. Inventory control Dual (x0081 / x0098): **`(role=host ∧ sub ==`
//! current host Token sub)** **or** **`sub == room.owner_sub`** (guest bind OK for
//! owner; `owner_sub` missing → fail-closed host-role path only).
//! x0040: [`SessionTable::evaluate_*`] does not mutate; callers rate-limit then
//! [`commit_*`] so forged sigs cannot drain buckets and rate drops do not advance seq.
//! Non-guarantees: Zenoh ACL; client private-key theft; same-key last-wins rebind;
//! Invite / arbitrary-guest ACL; HTTP caps (world-server enforces `role == "host"`;
//! table in `sim_capability`).

use std::collections::HashMap;

use alchemy_protocol::sim_capability::{
    edit_caps_for_context, intent_caps_for_role, resolve_edit_auth_tier, EditAuthTier,
    RoomEditContext,
};
use alchemy_protocol::wire_crypto::{self, PUBLIC_KEY_LENGTH};
use alchemy_protocol::InputEvent;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;

use crate::room_token::{RoomClaims, RoomTokenVerifier};

pub(crate) fn decode_cnf_spk(spk: &str) -> Result<Vec<u8>> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(spk)
        .context("cnf.spk base64url decode")?;
    if bytes.len() != PUBLIC_KEY_LENGTH {
        bail!(
            "cnf.spk length {}, expected {PUBLIC_KEY_LENGTH}",
            bytes.len()
        );
    }
    Ok(bytes)
}

#[derive(Debug, Clone)]
pub struct SessionBinding {
    pub sub: String,
    pub jti: String,
    pub last_seq: u64,
    /// Inventory control-plane seq (x0081); independent of Intent `intent_seq`.
    pub last_control_seq: u64,
    /// Intent-path capability bits from Room Token `role` at bind (x002a).
    pub caps: u32,
    /// Room Token `role` at bind (`host` / `guest`); host-role path of control Dual (x0081 / x0098).
    pub role: String,
}

/// Bind path after Ed25519 + JWT; not yet written to the table.
#[derive(Debug, Clone)]
pub struct PendingBind {
    pub sub: String,
    pub jti: String,
    pub caps: u32,
    pub role: String,
}

/// Steady path after Ed25519 + seq check; `last_seq` not yet advanced.
#[derive(Debug, Clone)]
pub struct PendingSteady {
    pub sub: String,
    pub jti: String,
    pub caps: u32,
}

/// Edit-lane authorization tier resolved from Room Token role + Co-Editor allowlist (S9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAuthLevel {
    /// Host (`role == "host" && sub == host_sub`) or room owner (`sub == owner_sub`).
    /// May edit locked entities and toggle `SCENE_FLAG_LOCKED`.
    Privileged,
    /// Co-Editor (`role == "editor"` or listed in `co_editor_subs`).
    /// May edit unlocked entities; fail-closed rejected on `SCENE_FLAG_LOCKED` entities.
    CoEditor,
}

#[derive(Debug, Default)]
pub struct SessionTable {
    /// `session_pub` bytes → binding.
    by_pub: HashMap<Vec<u8>, SessionBinding>,
    /// Explicit Co-Editor `sub` allowlist (S9 RBAC).
    co_editor_subs: std::collections::HashSet<String>,
}

impl SessionTable {
    #[cfg(test)]
    fn get(&self, session_pub: &[u8]) -> Option<&SessionBinding> {
        self.by_pub.get(session_pub)
    }

    /// True if `session_pub` already has a Session binding (successful prior bind).
    pub fn is_bound(&self, session_pub: &[u8]) -> bool {
        self.by_pub.contains_key(session_pub)
    }

    /// Room Token `sub` for a bound `session_pub` (SoftLease / future actor_id).
    ///
    /// Dual-auth still compares the string `sub`; this lookup only feeds numeric
    /// SoftLease holder ids via [`alchemy_shared_sim::actor_id_from_sub`].
    pub fn sub_for_pub(&self, session_pub: &[u8]) -> Option<&str> {
        self.by_pub.get(session_pub).map(|b| b.sub.as_str())
    }

    /// Remove all bindings for `sub`. Returns removed `session_pub` keys (for rate cleanup).
    pub fn remove_by_sub(&mut self, sub: &str) -> Vec<Vec<u8>> {
        let mut removed = Vec::new();
        self.by_pub.retain(|k, b| {
            if b.sub == sub {
                removed.push(k.clone());
                false
            } else {
                true
            }
        });
        removed
    }

    fn require_session_pub_len(event: &InputEvent) -> Result<()> {
        if event.session_pub.len() != PUBLIC_KEY_LENGTH {
            bail!(
                "session_pub length {}, expected {PUBLIC_KEY_LENGTH}",
                event.session_pub.len()
            );
        }
        Ok(())
    }

    /// Ed25519 over Intent body (shared by bind / steady).
    pub fn verify_intent_sig(event: &InputEvent) -> Result<()> {
        Self::require_session_pub_len(event)?;
        wire_crypto::verify_input(event).map_err(|e| anyhow::anyhow!("intent sig: {e}"))
    }

    /// JWT + bind policy checks; **no table mutation**.
    pub fn evaluate_bind(
        &self,
        event: &InputEvent,
        verifier: &RoomTokenVerifier,
    ) -> Result<PendingBind> {
        Self::require_session_pub_len(event)?;
        if event.room_token.is_empty() {
            bail!("evaluate_bind requires room_token");
        }
        let claims: RoomClaims = verifier.verify(&event.room_token)?;
        if claims.jti.is_empty() || claims.jti.contains('/') {
            bail!("Room Token jti missing or contains '/'");
        }
        if claims.sub.contains('/') {
            bail!("Room Token sub contains '/'");
        }
        let cnf_pub = decode_cnf_spk(&claims.cnf.spk)?;
        if cnf_pub.as_slice() != event.session_pub.as_slice() {
            return Err(anyhow!("cnf.spk does not match Intent session_pub (x003e)"));
        }
        let caps = intent_caps_for_role(&claims.role);
        if caps == 0 {
            bail!("role {:?} has no Intent capabilities", claims.role);
        }
        match self.by_pub.get(&event.session_pub) {
            Some(existing) if existing.sub != claims.sub => {
                bail!(
                    "session_pub rebound to different sub (was {}, now {})",
                    existing.sub,
                    claims.sub
                );
            }
            Some(existing) if event.intent_seq <= existing.last_seq => {
                bail!(
                    "intent_seq {} not after last {}",
                    event.intent_seq,
                    existing.last_seq
                );
            }
            _ => {}
        }
        Ok(PendingBind {
            sub: claims.sub,
            jti: claims.jti,
            caps,
            role: claims.role,
        })
    }

    /// Seq / binding checks; **no `last_seq` update**.
    pub fn evaluate_steady(&self, event: &InputEvent) -> Result<PendingSteady> {
        Self::require_session_pub_len(event)?;
        let Some(binding) = self.by_pub.get(&event.session_pub) else {
            bail!("steady Intent with unknown session_pub (bind with room_token first)");
        };
        if event.intent_seq <= binding.last_seq {
            bail!(
                "intent_seq {} not after last {}",
                event.intent_seq,
                binding.last_seq
            );
        }
        Ok(PendingSteady {
            sub: binding.sub.clone(),
            jti: binding.jti.clone(),
            caps: binding.caps,
        })
    }

    /// Apply bind. Returns `(sub, jti, caps, removed_other_session_pubs)`.
    /// `removed` excludes the pub being bound so rate GC does not reset its bucket.
    /// Same `session_pub` re-bind keeps `last_control_seq` (host JWT upgrade must not
    /// rewind control-plane anti-replay).
    pub fn commit_bind(
        &mut self,
        event: &InputEvent,
        pending: PendingBind,
    ) -> (String, String, u32, Vec<Vec<u8>>) {
        let prior_control_seq = self
            .by_pub
            .get(&event.session_pub)
            .map(|b| b.last_control_seq)
            .unwrap_or(0);
        let mut removed = self.remove_by_sub(&pending.sub);
        removed.retain(|p| p.as_slice() != event.session_pub.as_slice());
        self.by_pub.insert(
            event.session_pub.clone(),
            SessionBinding {
                sub: pending.sub.clone(),
                jti: pending.jti.clone(),
                last_seq: event.intent_seq,
                last_control_seq: prior_control_seq,
                caps: pending.caps,
                role: pending.role.clone(),
            },
        );
        (pending.sub, pending.jti, pending.caps, removed)
    }

    /// Control-plane checks without mutating `last_control_seq` (x0081 / x0098).
    /// Callers rate-limit then [`commit_control`] so forged/unbound traffic cannot burn rate.
    ///
    /// Accepts host-role bind whose `sub` matches `expected_host_sub`, **or** any bound
    /// session whose `sub` matches `owner_sub` (when known). Missing/empty `owner_sub`
    /// fails closed to the host-role path only.
    pub fn evaluate_control(
        &self,
        session_pub: &[u8],
        control_seq: u64,
        expected_host_sub: &str,
        owner_sub: Option<&str>,
    ) -> Result<()> {
        let Some(binding) = self.by_pub.get(session_pub) else {
            bail!("control plane with unknown session_pub (bind Intent first)");
        };
        if control_seq <= binding.last_control_seq {
            bail!(
                "control_seq {} not after last {}",
                control_seq,
                binding.last_control_seq
            );
        }
        let host_ok = binding.role == "host" && binding.sub == expected_host_sub;
        let owner_ok = owner_sub
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some_and(|owner| binding.sub == owner);
        if host_ok || owner_ok {
            return Ok(());
        }
        if binding.role != "host" {
            bail!(
                "control plane requires host-role Intent bind or owner_sub match (got role={}, sub={})",
                binding.role,
                binding.sub
            );
        }
        bail!(
            "control plane sub mismatch (session {}, host {}, owner_sub={:?})",
            binding.sub,
            expected_host_sub,
            owner_sub
        );
    }

    /// Grant Co-Editor permission to `sub` for Edit-lane proposals (S9 RBAC).
    #[allow(dead_code)]
    pub fn grant_co_editor(&mut self, sub: impl Into<String>) {
        let s = sub.into();
        if !s.trim().is_empty() {
            self.co_editor_subs.insert(s);
        }
    }

    /// Revoke Co-Editor permission from `sub` (S9 RBAC).
    #[allow(dead_code)]
    pub fn revoke_co_editor(&mut self, sub: &str) -> bool {
        self.co_editor_subs.remove(sub)
    }

    /// Build the protocol [`RoomEditContext`] for a bound `session_pub` (single permission gate · s-887).
    fn edit_context_for_binding<'a>(
        &self,
        binding: &'a SessionBinding,
        expected_host_sub: &'a str,
        owner_sub: Option<&'a str>,
    ) -> RoomEditContext<'a> {
        RoomEditContext {
            role: binding.role.as_str(),
            sub: binding.sub.as_str(),
            expected_host_sub: Some(expected_host_sub),
            owner_sub,
            is_co_editor: self.co_editor_subs.contains(&binding.sub),
        }
    }

    /// Resolve room edit & inspector capability bits (`EDIT_SCENE` / `OPERATE_INSPECTOR`) for
    /// a bound `session_pub` via the single protocol permission gate (fail-closed · s-887).
    pub fn edit_caps_for_session(
        &self,
        session_pub: &[u8],
        expected_host_sub: &str,
        owner_sub: Option<&str>,
    ) -> u32 {
        let Some(binding) = self.by_pub.get(session_pub) else {
            return 0;
        };
        let ctx = self.edit_context_for_binding(binding, expected_host_sub, owner_sub);
        edit_caps_for_context(&ctx)
    }

    /// Evaluate Edit-lane RBAC without advancing `last_control_seq` (S9 / s-887).
    ///
    /// Delegates to [`alchemy_protocol::sim_capability::resolve_edit_auth_tier`] so role checks
    /// stay centralized in one permission gate:
    /// - Host (`role == "host" && sub == expected_host_sub`) or room owner → `Privileged`
    /// - `role == "editor"` or `sub` in `co_editor_subs` → `CoEditor`
    /// - View-only `guest` or unknown `session_pub` → fail-closed `Err`
    pub fn evaluate_edit_control(
        &self,
        session_pub: &[u8],
        control_seq: u64,
        expected_host_sub: &str,
        owner_sub: Option<&str>,
    ) -> Result<EditAuthLevel> {
        let Some(binding) = self.by_pub.get(session_pub) else {
            bail!("edit lane with unknown session_pub (bind Intent first)");
        };
        if control_seq <= binding.last_control_seq {
            bail!(
                "control_seq {} not after last {}",
                control_seq,
                binding.last_control_seq
            );
        }
        let ctx = self.edit_context_for_binding(binding, expected_host_sub, owner_sub);
        match resolve_edit_auth_tier(&ctx) {
            Some(EditAuthTier::Privileged) => Ok(EditAuthLevel::Privileged),
            Some(EditAuthTier::CoEditor) => Ok(EditAuthLevel::CoEditor),
            None => bail!(
                "edit lane forbidden for role={} sub={} (view-only guest)",
                binding.role,
                binding.sub
            ),
        }
    }

    /// Advance `last_control_seq` after rate allow for Edit-lane proposals (S9).
    pub fn commit_edit_control(
        &mut self,
        session_pub: &[u8],
        control_seq: u64,
        expected_host_sub: &str,
        owner_sub: Option<&str>,
    ) -> Result<EditAuthLevel> {
        let level =
            self.evaluate_edit_control(session_pub, control_seq, expected_host_sub, owner_sub)?;
        let binding = self.by_pub.get_mut(session_pub).ok_or_else(|| {
            anyhow::anyhow!("edit lane with unknown session_pub (bind Intent first)")
        })?;
        binding.last_control_seq = control_seq;
        Ok(level)
    }

    /// Advance `last_control_seq` after rate allow (re-checks binding).
    pub fn commit_control(
        &mut self,
        session_pub: &[u8],
        control_seq: u64,
        expected_host_sub: &str,
        owner_sub: Option<&str>,
    ) -> Result<()> {
        self.evaluate_control(session_pub, control_seq, expected_host_sub, owner_sub)?;
        let binding = self.by_pub.get_mut(session_pub).ok_or_else(|| {
            anyhow!("commit_control: session_pub unbound between evaluate and commit")
        })?;
        binding.last_control_seq = control_seq;
        Ok(())
    }

    /// Test helper: evaluate + commit (no external rate gate).
    #[cfg(test)]
    pub fn authorize_control(
        &mut self,
        session_pub: &[u8],
        control_seq: u64,
        expected_host_sub: &str,
        owner_sub: Option<&str>,
    ) -> Result<()> {
        self.evaluate_control(session_pub, control_seq, expected_host_sub, owner_sub)?;
        self.commit_control(session_pub, control_seq, expected_host_sub, owner_sub)
    }

    /// Advance `last_seq` after rate allow. Err if binding vanished (reclaim race).
    pub fn commit_steady(
        &mut self,
        event: &InputEvent,
        pending: PendingSteady,
    ) -> Result<(String, String, u32)> {
        let Some(binding) = self.by_pub.get_mut(&event.session_pub) else {
            bail!("commit_steady: session_pub unbound between evaluate and commit");
        };
        binding.last_seq = event.intent_seq;
        // jti/caps frozen at bind; keep pending as SSoT for return.
        Ok((pending.sub, pending.jti, pending.caps))
    }

    /// Convenience for tests: evaluate + commit (no external rate gate).
    #[cfg(test)]
    pub fn authorize(
        &mut self,
        event: &InputEvent,
        verifier: &RoomTokenVerifier,
    ) -> Result<(String, String, u32)> {
        Self::verify_intent_sig(event)?;
        if !event.room_token.is_empty() {
            let pending = self.evaluate_bind(event, verifier)?;
            let (sub, jti, caps, _) = self.commit_bind(event, pending);
            Ok((sub, jti, caps))
        } else {
            let pending = self.evaluate_steady(event)?;
            self.commit_steady(event, pending)
        }
    }
}

#[cfg(test)]
mod tests;
