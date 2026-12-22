//! Client-side member identity and operator affiliation model (s-964).
//!
//! Guarantees:
//! - Internal member identity is always the tuple `(operator_id, user_id)` via [`MemberId`];
//!   `@`-joined handle strings are never used as internal IDs.
//! - Human-readable handles (`@username@handle_domain`) use ASCII lowercase for comparison
//!   and preserve the domain side first when truncated for narrow UI widths.
//! - Only the three affiliation fields (`operator_id`, `display_name`, `handle_domain`) are
//!   extracted from `GET /api/v1/auth/me`; `email`, server self-declared `verified` flags,
//!   and raw response bodies are never stored or formatted in `Debug` / `Display`.
//! - Trust badges classify only domains whose final DNS label is `example` as `"ラボ"`,
//!   all other unverified operators as `"自己申告"`, and missing/failed responses as
//!   `"所属未確認"` with the endpoint shown separately.
//!
//! Non-guarantees:
//! - Pre-connect operator verification via `GET /api/v1/operator` (handled in `crate::api::operator`, s-966).
//! - Other room participants' affiliation display or `protocol/` wire changes.

use serde::Deserialize;
use std::fmt;

/// Internal member identifier: `(operator_id, user_id)`.
///
/// Equality and hashing depend solely on `(operator_id, user_id)` — never on `username`
/// or `@`-joined display handles.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MemberId {
    operator_id: String,
    user_id: String,
}

impl MemberId {
    /// Construct a [`MemberId`] when both `operator_id` and `user_id` are non-empty.
    pub fn new(operator_id: impl Into<String>, user_id: impl Into<String>) -> Option<Self> {
        let operator_id = operator_id.into().trim().to_string();
        let user_id = user_id.into().trim().to_string();
        if operator_id.is_empty() || user_id.is_empty() {
            return None;
        }
        Some(Self {
            operator_id,
            user_id,
        })
    }

    pub fn operator_id(&self) -> &str {
        &self.operator_id
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }
}

/// Minimal self-declared operator metadata retained from `GET /api/v1/auth/me`.
///
/// Deliberately omits any server-supplied `verified` flag or extra fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorIdentity {
    pub operator_id: String,
    pub display_name: String,
    /// Normalized to ASCII lowercase.
    pub handle_domain: String,
}

impl OperatorIdentity {
    /// Construct from raw strings, rejecting blank fields and normalizing `handle_domain`.
    pub fn new(
        operator_id: impl Into<String>,
        display_name: impl Into<String>,
        handle_domain: impl Into<String>,
    ) -> Option<Self> {
        let operator_id = operator_id.into().trim().to_string();
        let display_name = display_name.into().trim().to_string();
        let handle_domain = handle_domain.into().trim().to_ascii_lowercase();
        if operator_id.is_empty() || display_name.is_empty() || handle_domain.is_empty() {
            return None;
        }
        Some(Self {
            operator_id,
            display_name,
            handle_domain,
        })
    }

    /// Classify the operator badge from `handle_domain` alone (never from server flags).
    pub fn badge(&self) -> AffiliationBadge {
        classify_handle_domain(&self.handle_domain)
    }
}

/// Display badge for the current affiliation state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AffiliationBadge {
    /// Local/experimental domain whose final label is `example`.
    Lab,
    /// Unverified operator self-declaration.
    SelfDeclared,
}

impl AffiliationBadge {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Lab => "ラボ",
            Self::SelfDeclared => "自己申告",
        }
    }
}

/// Classify `handle_domain` into [`AffiliationBadge`].
///
/// Only domains with at least two labels whose final label is ASCII `example`
/// (e.g. `a.example`, `lab.a.example`) are classified as [`AffiliationBadge::Lab`].
pub fn classify_handle_domain(handle_domain: &str) -> AffiliationBadge {
    let trimmed = handle_domain.trim().trim_end_matches('.');
    let mut parts = trimmed.rsplit('.');
    let last = parts.next();
    let has_parent = parts.next().is_some_and(|p| !p.is_empty());
    if has_parent && last.is_some_and(|l| l.eq_ignore_ascii_case("example")) {
        AffiliationBadge::Lab
    } else {
        AffiliationBadge::SelfDeclared
    }
}

/// Confirmed affiliation for the signed-in user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AffiliatedMember {
    pub member_id: MemberId,
    pub username: String,
    pub operator: OperatorIdentity,
    pub badge: AffiliationBadge,
}

impl AffiliatedMember {
    /// Full human-readable handle (`@username@handle_domain`).
    pub fn full_handle(&self) -> String {
        format_handle(&self.username, &self.operator.handle_domain)
    }

    /// Canonical ASCII-lowercase handle for case-insensitive comparison.
    pub fn canonical_handle(&self) -> String {
        canonical_handle_key(&self.username, &self.operator.handle_domain)
    }

    /// Handle truncated to `max_chars` while preserving the `@handle_domain` suffix first.
    pub fn truncated_handle(&self, max_chars: usize) -> String {
        truncate_handle_prefer_domain(&self.username, &self.operator.handle_domain, max_chars)
    }
}

impl fmt::Display for AffiliatedMember {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}) {}",
            self.operator.display_name,
            self.badge.label(),
            self.full_handle()
        )
    }
}

/// UI-facing affiliation state for the signed-in session.
///
/// Never stores `email` or raw `/me` response payloads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AffiliationState {
    /// Not yet fetched or cleared on sign-out / operator switch.
    #[default]
    Pending,
    /// Confirmed via `GET /api/v1/auth/me` with valid `operator` metadata.
    Confirmed(AffiliatedMember),
    /// `/me` fetch failed, legacy server without `operator`, or unconfigured server.
    Unconfirmed { endpoint: String },
    /// Post-hoc detection (s-965): saved `operator_id` for `endpoint` disagreed with `/me`.
    /// Auto-resend is halted until the user explicitly confirms and resets the connection.
    OperatorMismatch {
        endpoint: String,
        expected_operator_id: String,
        observed_operator_id: String,
        observed_display_name: String,
        observed_handle_domain: String,
    },
}

impl AffiliationState {
    pub const UNCONFIRMED_LABEL: &'static str = "所属未確認";
    pub const MISMATCH_LABEL: &'static str = "運営 ID 不一致 — 自動再送を停止しました";

    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending)
    }

    /// Return the confirmed `operator_id` only when affiliation is [`Self::Confirmed`].
    pub fn confirmed_operator_id(&self) -> Option<&str> {
        match self {
            Self::Confirmed(member) => Some(member.operator.operator_id.as_str()),
            _ => None,
        }
    }

    /// Return the confirmed `(operator_id, user_id)` member scope only when affiliation is
    /// [`Self::Confirmed`] (s-990).
    pub fn confirmed_member_scope(&self) -> Option<(&str, &str)> {
        match self {
            Self::Confirmed(member) => {
                Some((member.member_id.operator_id(), member.member_id.user_id()))
            }
            _ => None,
        }
    }

    /// True when post-hoc mismatch detection halted this session.
    pub fn is_operator_mismatch(&self) -> bool {
        matches!(self, Self::OperatorMismatch { .. })
    }
}

impl fmt::Display for AffiliationState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => f.write_str("確認中"),
            Self::Confirmed(member) => fmt::Display::fmt(member, f),
            Self::Unconfirmed { endpoint } => {
                write!(f, "{} ({})", Self::UNCONFIRMED_LABEL, endpoint)
            }
            Self::OperatorMismatch {
                endpoint,
                expected_operator_id,
                observed_operator_id,
                ..
            } => write!(
                f,
                "{} ({endpoint}: expected={expected_operator_id}, observed={observed_operator_id})",
                Self::MISMATCH_LABEL
            ),
        }
    }
}

/// Parsed subset of `GET /api/v1/auth/me`.
///
/// Drops `email`, `verified`, and any unknown fields at deserialize time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeAffiliation {
    pub user_id: String,
    pub username: String,
    pub operator: Option<OperatorIdentity>,
}

#[derive(Deserialize)]
struct RawMeResponse {
    user_id: String,
    username: String,
    #[serde(default)]
    operator: Option<RawOperator>,
}

#[derive(Deserialize)]
struct RawOperator {
    #[serde(default)]
    operator_id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    handle_domain: String,
}

/// Parse `GET /api/v1/auth/me` JSON into [`MeAffiliation`], discarding `email`,
/// `verified`, and all other fields.
pub fn parse_me_affiliation(body: &str) -> Result<MeAffiliation, serde_json::Error> {
    let raw: RawMeResponse = serde_json::from_str(body)?;
    let operator = raw
        .operator
        .and_then(|op| OperatorIdentity::new(op.operator_id, op.display_name, op.handle_domain));
    Ok(MeAffiliation {
        user_id: raw.user_id.trim().to_string(),
        username: raw.username.trim().to_string(),
        operator,
    })
}

/// Format a human-readable handle `@username@handle_domain` (domain normalized to ASCII lowercase).
pub fn format_handle(username: &str, handle_domain: &str) -> String {
    format!(
        "@{}@{}",
        username.trim(),
        handle_domain.trim().to_ascii_lowercase()
    )
}

/// Canonical ASCII-lowercase handle for comparison (`@username@handle_domain`).
pub fn canonical_handle_key(username: &str, handle_domain: &str) -> String {
    format!(
        "@{}@{}",
        username.trim().to_ascii_lowercase(),
        handle_domain.trim().to_ascii_lowercase()
    )
}

/// Truncate `@username@handle_domain` to at most `max_chars` characters,
/// preserving `@handle_domain` first and shortening `username` when needed.
pub fn truncate_handle_prefer_domain(
    username: &str,
    handle_domain: &str,
    max_chars: usize,
) -> String {
    let username = username.trim();
    let domain = handle_domain.trim().to_ascii_lowercase();
    let domain_part = format!("@{domain}");
    let full = format!("@{username}{domain_part}");
    if full.chars().count() <= max_chars {
        return full;
    }
    let d_len = domain_part.chars().count();
    let ellipsis = "...";
    let e_len = ellipsis.len();
    // Keep "@<prefix>...@<domain>" only when at least 1 username character fits.
    if max_chars >= 1 + 1 + e_len + d_len {
        let keep_user = max_chars - (1 + e_len + d_len);
        let prefix: String = username.chars().take(keep_user).collect();
        return format!("@{prefix}{ellipsis}{domain_part}");
    }
    // Not enough room for username + ellipsis: keep "@domain" intact if it fits.
    if max_chars >= d_len {
        return domain_part;
    }
    // Extreme narrow width: keep the tail of "@domain" with leading ellipsis when possible.
    if max_chars > e_len {
        let keep = max_chars - e_len;
        let tail: String = domain_part
            .chars()
            .rev()
            .take(keep)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return format!("{ellipsis}{tail}");
    }
    domain_part.chars().take(max_chars).collect()
}

/// Guarded conversion from a completed `/me` fetch into [`AffiliationState`].
///
/// Returns `None` (drop stale/mismatched response) when:
/// - `request_epoch != current_epoch` (logout or operator switch occurred),
/// - `current_user_id` is `None` or does not match `expected_user_id`, or
/// - `outcome` is `Ok(me)` whose `me.user_id != expected_user_id`.
pub fn resolve_affiliation_outcome(
    request_epoch: u64,
    current_epoch: u64,
    expected_user_id: &str,
    current_user_id: Option<&str>,
    auth_url: &str,
    outcome: Result<MeAffiliation, ()>,
) -> Option<AffiliationState> {
    if request_epoch != current_epoch {
        return None;
    }
    if current_user_id != Some(expected_user_id) {
        return None;
    }
    match outcome {
        Ok(me) => {
            if me.user_id != expected_user_id {
                return None;
            }
            if let Some(op) = me.operator {
                if let Some(member_id) = MemberId::new(op.operator_id.clone(), me.user_id) {
                    let badge = op.badge();
                    return Some(AffiliationState::Confirmed(AffiliatedMember {
                        member_id,
                        username: me.username,
                        operator: op,
                        badge,
                    }));
                }
            }
            Some(AffiliationState::Unconfirmed {
                endpoint: auth_url.to_string(),
            })
        }
        Err(()) => Some(AffiliationState::Unconfirmed {
            endpoint: auth_url.to_string(),
        }),
    }
}
