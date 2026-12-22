//! Operator identity binding & post-hoc mismatch halt helpers on [`OnboardingPrefs`] (s-965).
//!
//! Guarantees:
//! - Saved `operator_id` lookups match strictly by normalized `auth_url` — never by display
//!   name, handle domain, username, or email.
//! - Observing a differing `operator_id` for the same `auth_url` never overwrites the saved
//!   binding; it records [`OperatorMismatchRecord`] so automatic credential resend / boot
//!   remember-me restore stays halted until an explicit [`OnboardingPrefs::reset_operator_binding`].
//! - Legacy prefs lacking `remembered_auth_url` or `confirmed_operator_id` remain unconfirmed
//!   and are never auto-migrated or auto-restored.
//!
//! Non-guarantees:
//! - Pre-connect TLS pinning or public-key verification before `/me` is fetched.

use crate::api::refresh_vault::normalize_auth_url;
use serde::{Deserialize, Serialize};

use super::endpoints::OFFICIAL_AUTH_URL;
use super::store::OnboardingPrefs;

/// Persisted confirmed operator metadata keyed by normalized `auth_url` (s-965).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmedOperatorRecord {
    pub operator_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_domain: Option<String>,
}

/// Persisted mismatch record halting automatic credential resend for `auth_url` (s-965).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorMismatchRecord {
    pub auth_url: String,
    pub expected_operator_id: String,
    pub observed_operator_id: String,
    #[serde(default)]
    pub observed_handle_domain: Option<String>,
}

/// Outcome of comparing an observed `/me` `operator_id` against saved prefs for `auth_url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperatorBindingCheck {
    /// No prior `operator_id` was recorded for this `auth_url`; bound now.
    BoundFirstTime,
    /// Observed `operator_id` matched the saved value for this `auth_url`.
    Matched,
    /// Saved `operator_id` disagreed with the observed value (or endpoint is already halted).
    Mismatch {
        expected_operator_id: String,
        observed_operator_id: String,
    },
}

impl OnboardingPrefs {
    /// Look up the saved confirmed `operator_id` strictly by normalized `auth_url` (s-965).
    /// Never matches by display name, handle domain, or username/email.
    pub fn expected_operator_id_for_auth_url(&self, auth_url: &str) -> Option<&str> {
        let norm = normalize_auth_url(auth_url);
        if norm.is_empty() {
            return None;
        }
        if let Some(rec) = self.confirmed_operators.get(&norm) {
            let trimmed = rec.operator_id.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
        if norm == OFFICIAL_AUTH_URL {
            return self
                .official_confirmed_operator_id
                .as_deref()
                .filter(|s| !s.trim().is_empty());
        }
        if let Some(p) = self
            .profiles
            .iter()
            .find(|p| normalize_auth_url(&p.auth_url) == norm)
        {
            return p
                .confirmed_operator_id
                .as_deref()
                .filter(|s| !s.trim().is_empty());
        }
        if normalize_auth_url(&self.auth_url) == norm {
            return self
                .confirmed_operator_id
                .as_deref()
                .filter(|s| !s.trim().is_empty());
        }
        None
    }

    /// Sync active `confirmed_operator_id` / `confirmed_handle_domain` from history for `auth_url`.
    /// Unknown or legacy unconfirmed endpoints become `None` (never inherits a prior operator).
    pub fn sync_active_confirmed_operator_from_history(&mut self, auth_url: &str) {
        let norm = normalize_auth_url(auth_url);
        if let Some(rec) = self.confirmed_operators.get(&norm) {
            self.confirmed_operator_id = Some(rec.operator_id.clone());
            self.confirmed_handle_domain = rec.handle_domain.clone();
            return;
        }
        if norm == OFFICIAL_AUTH_URL {
            self.confirmed_operator_id = self.official_confirmed_operator_id.clone();
            self.confirmed_handle_domain = self.official_confirmed_handle_domain.clone();
            return;
        }
        if let Some(p) = self
            .profiles
            .iter()
            .find(|p| normalize_auth_url(&p.auth_url) == norm)
        {
            self.confirmed_operator_id = p.confirmed_operator_id.clone();
            self.confirmed_handle_domain = p.confirmed_handle_domain.clone();
        } else {
            self.confirmed_operator_id = None;
            self.confirmed_handle_domain = None;
        }
    }

    /// Look up the persisted mismatch halt record for `auth_url`, if any (s-965).
    pub fn mismatch_record_for(&self, auth_url: &str) -> Option<&OperatorMismatchRecord> {
        let norm = normalize_auth_url(auth_url);
        if norm.is_empty() {
            return None;
        }
        if let Some(rec) = self
            .operator_mismatches
            .iter()
            .find(|m| normalize_auth_url(&m.auth_url) == norm)
        {
            return Some(rec);
        }
        self.operator_mismatch
            .as_ref()
            .filter(|m| normalize_auth_url(&m.auth_url) == norm)
    }

    /// Record (or update) a per-URL mismatch halt without clobbering other halted URLs (s-965).
    pub fn record_mismatch(&mut self, rec: OperatorMismatchRecord) {
        let norm = normalize_auth_url(&rec.auth_url);
        if norm.is_empty() {
            return;
        }
        let normalized = OperatorMismatchRecord {
            auth_url: norm.clone(),
            ..rec
        };
        if let Some(existing) = self
            .operator_mismatches
            .iter_mut()
            .find(|m| normalize_auth_url(&m.auth_url) == norm)
        {
            *existing = normalized;
        } else {
            self.operator_mismatches.push(normalized);
        }
        // Clear legacy single slot once migrated into the per-URL list.
        if self
            .operator_mismatch
            .as_ref()
            .is_some_and(|m| normalize_auth_url(&m.auth_url) == norm)
        {
            self.operator_mismatch = None;
        }
    }

    /// True when post-hoc mismatch halted automatic credential resend for `auth_url` (s-965).
    pub fn is_auto_resend_blocked_for(&self, auth_url: &str) -> bool {
        self.mismatch_record_for(auth_url).is_some()
    }

    /// Strict boot remember-me gate bound to `(auth_url, operator_id)` (s-965).
    ///
    /// Rejects legacy prefs lacking `remembered_auth_url`, cross-endpoint targets,
    /// mismatched or half-bound `operator_id` bindings, and halted mismatch records.
    pub fn can_auto_restore_for(&self, auth_url: &str, now_secs: u64) -> bool {
        if !self.operator_chosen
            || !self.session_still_valid(now_secs)
            || !self.has_remembered_refresh()
            || self.is_auto_resend_blocked_for(auth_url)
        {
            return false;
        }
        let norm = normalize_auth_url(auth_url);
        if norm.is_empty() {
            return false;
        }
        let Some(bound_url) = self.remembered_auth_url.as_deref() else {
            return false;
        };
        if normalize_auth_url(bound_url) != norm {
            return false;
        }
        match (
            self.remembered_operator_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            self.expected_operator_id_for_auth_url(&norm),
        ) {
            (Some(rem_op), Some(exp_op)) => rem_op == exp_op,
            (None, None) => true,
            (Some(_), None) | (None, Some(_)) => false,
        }
    }

    /// Reconcile an observed `/me` `(operator_id, handle_domain)` against saved prefs for `auth_url`.
    ///
    /// Never overwrites a differing saved `operator_id` and never silently clears an active
    /// mismatch halt; explicit [`Self::reset_operator_binding`] is required to clear a halt.
    pub fn reconcile_observed_operator(
        &mut self,
        auth_url: &str,
        operator_id: &str,
        handle_domain: &str,
    ) -> OperatorBindingCheck {
        let norm = normalize_auth_url(auth_url);
        let op_id = operator_id.trim();
        let domain = handle_domain.trim().to_ascii_lowercase();
        let domain_opt = (!domain.is_empty()).then_some(domain.clone());

        if let Some(existing_halt) = self.mismatch_record_for(&norm).cloned() {
            // Preserve the originally recorded unexpected operator_id so re-observing the old
            // expected ID before explicit reset never clobbers the mismatch evidence.
            return OperatorBindingCheck::Mismatch {
                expected_operator_id: existing_halt.expected_operator_id,
                observed_operator_id: existing_halt.observed_operator_id,
            };
        }

        if norm.is_empty() || op_id.is_empty() {
            return OperatorBindingCheck::Mismatch {
                expected_operator_id: self
                    .expected_operator_id_for_auth_url(&norm)
                    .unwrap_or_default()
                    .to_string(),
                observed_operator_id: op_id.to_string(),
            };
        }

        if let Some(expected) = self.expected_operator_id_for_auth_url(&norm) {
            if expected != op_id {
                let expected_owned = expected.to_string();
                self.record_mismatch(OperatorMismatchRecord {
                    auth_url: norm,
                    expected_operator_id: expected_owned.clone(),
                    observed_operator_id: op_id.to_string(),
                    observed_handle_domain: domain_opt,
                });
                return OperatorBindingCheck::Mismatch {
                    expected_operator_id: expected_owned,
                    observed_operator_id: op_id.to_string(),
                };
            }
            self.write_confirmed_operator_for_url(&norm, op_id, &domain);
            return OperatorBindingCheck::Matched;
        }
        self.write_confirmed_operator_for_url(&norm, op_id, &domain);
        OperatorBindingCheck::BoundFirstTime
    }

    fn write_confirmed_operator_for_url(&mut self, norm_url: &str, op_id: &str, domain: &str) {
        if norm_url.is_empty() || op_id.is_empty() {
            return;
        }
        let domain_opt = (!domain.is_empty()).then(|| domain.to_string());
        self.confirmed_operators.insert(
            norm_url.to_string(),
            ConfirmedOperatorRecord {
                operator_id: op_id.to_string(),
                handle_domain: domain_opt.clone(),
            },
        );
        if norm_url == OFFICIAL_AUTH_URL {
            self.official_confirmed_operator_id = Some(op_id.to_string());
            self.official_confirmed_handle_domain = domain_opt.clone();
        } else {
            for p in self
                .profiles
                .iter_mut()
                .filter(|p| normalize_auth_url(&p.auth_url) == norm_url)
            {
                p.bind_confirmed_operator(op_id, domain);
            }
        }
        if normalize_auth_url(&self.auth_url) == norm_url {
            self.confirmed_operator_id = Some(op_id.to_string());
            self.confirmed_handle_domain = domain_opt;
        }
    }

    /// Explicitly clear saved `operator_id` binding and mismatch halt for `auth_url` (user reset).
    pub fn reset_operator_binding(&mut self, auth_url: &str) {
        let norm = normalize_auth_url(auth_url);
        self.confirmed_operators.remove(&norm);
        if norm == OFFICIAL_AUTH_URL {
            self.official_confirmed_operator_id = None;
            self.official_confirmed_handle_domain = None;
        } else {
            for p in self
                .profiles
                .iter_mut()
                .filter(|p| normalize_auth_url(&p.auth_url) == norm)
            {
                p.clear_confirmed_operator();
            }
        }
        if normalize_auth_url(&self.auth_url) == norm {
            self.confirmed_operator_id = None;
            self.confirmed_handle_domain = None;
        }
        self.operator_mismatches
            .retain(|m| normalize_auth_url(&m.auth_url) != norm);
        if self
            .operator_mismatch
            .as_ref()
            .is_some_and(|m| normalize_auth_url(&m.auth_url) == norm)
        {
            self.operator_mismatch = None;
        }
    }
}
