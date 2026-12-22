//! world-server Room HTTP helpers (x0037 + x007c catalog + x0080 host session + s-991 preview).
//!
//! Guarantees: create-with-visibility; owner visibility update; reports soft-skip distinctly;
//! catalog list returns visible rooms only (no room_key / Token / wire_cap);
//! Public catalog is `state=active` only; mine may include dormant (x0080).
//! x0148: create sends `content_rating`; catalog rows can be re-filtered by age tier in the UI.
//! s-991: `RoomSummary` deserializes optional `display_name` / `description` with backward
//! compatibility for older servers that omit them, and provides control-character / length
//! sanitization so missing, long, or control-laden preview strings never break layout.
//! Non-guarantees: room_id rename / Zenoh resubscribe; display-name persistence;
//! Frame reachability from catalog rows; content-rating enforcement (world AccessGate is the
//! SSoT — UI filtering is a convenience layer, never a substitute).
//!
//! Ownership note (x0021 / x0037): host normally `POST /rooms` first (same account as client).
//! Client may also `POST` when host has not created yet — then host must use the **same**
//! auth identity or host Token will 403. Prefer launcher order: host up → client Start.
//! x0080: compute host may differ from `owner_sub` after handover / takeover.

use anyhow::{bail, Context, Result};
use serde::Deserialize;

pub use crate::prefs::access_level::AccessLevel;
use crate::prefs::content_rating::{catalog_row_visible, AgeTier, ContentRating};

/// Maximum characters preserved for a catalog `display_name` preview (s-991).
pub const CATALOG_DISPLAY_NAME_MAX_CHARS: usize = 64;
/// Maximum characters preserved for a catalog `description` preview (s-991).
pub const CATALOG_DESCRIPTION_MAX_CHARS: usize = 160;

/// One visible room from `GET /api/v1/rooms` (x007c / x0080 / s-991).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct RoomSummary {
    pub room_id: String,
    pub visibility: String,
    pub owner_sub: String,
    pub role_hint: String,
    /// Missing/unknown → `"unknown"` (fail-closed for Takeover CTA; not treated as dormant).
    #[serde(default = "default_unknown_state")]
    pub state: String,
    #[serde(default)]
    pub active_host_sub: Option<String>,
    /// x00a1 / #445: nominated candidate waiting for accept (prior host may still be live).
    #[serde(default)]
    pub handover_candidate_sub: Option<String>,
    /// x0148: wire `content_rating`. Missing (older world) → `None` = `all_ages`.
    #[serde(default)]
    pub content_rating: Option<String>,
    /// s-991: optional human-readable display name. Missing (older world) → `None`.
    #[serde(default)]
    pub display_name: Option<String>,
    /// s-991: optional short description preview. Missing (older world) → `None`.
    #[serde(default)]
    pub description: Option<String>,
    /// s-992: optional `alch://` blob URI for lazy catalog thumbnail. Missing (older world) → `None`.
    #[serde(default)]
    pub thumbnail_uri: Option<String>,
}

impl RoomSummary {
    /// Sanitized optional `display_name` safe for single-line UI display (s-991).
    pub fn sanitized_display_name(&self) -> Option<String> {
        sanitize_catalog_preview_text(self.display_name.as_deref(), CATALOG_DISPLAY_NAME_MAX_CHARS)
    }

    /// Sanitized optional `description` safe for single-line UI preview (s-991).
    pub fn sanitized_description(&self) -> Option<String> {
        sanitize_catalog_preview_text(self.description.as_deref(), CATALOG_DESCRIPTION_MAX_CHARS)
    }
}

/// Sanitize an optional catalog preview string for safe UI display (s-991).
///
/// Replaces `\n`, `\r`, `\t` with ASCII spaces, drops other control characters and Unicode BiDi
/// format overrides, collapses runs of whitespace, trims, returns `None` when empty, and
/// truncates to at most `max_chars` Unicode scalar values using ASCII `"..."` when shortened.
pub fn sanitize_catalog_preview_text(raw: Option<&str>, max_chars: usize) -> Option<String> {
    let raw = raw?;
    if max_chars == 0 {
        return None;
    }

    let mut clean = String::with_capacity(raw.len().min(max_chars.saturating_mul(4)));
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = match ch {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() || is_bidi_or_line_sep_control(c) => None,
            c if c.is_whitespace() => Some(' '),
            c => Some(c),
        };
        let Some(c) = mapped else {
            continue;
        };
        if c == ' ' {
            if !prev_space {
                clean.push(' ');
                prev_space = true;
            }
        } else {
            clean.push(c);
            prev_space = false;
        }
    }
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return None;
    }

    let char_count = trimmed.chars().count();
    if char_count <= max_chars {
        return Some(trimmed.to_string());
    }

    if max_chars <= 3 {
        return Some(trimmed.chars().take(max_chars).collect());
    }
    let prefix: String = trimmed.chars().take(max_chars - 3).collect();
    let prefix = prefix.trim_end();
    Some(format!("{prefix}..."))
}

#[inline]
fn is_bidi_or_line_sep_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

fn default_unknown_state() -> String {
    "unknown".into()
}

/// x0148: drop catalog rows `tier` must not see (UI-side second layer; world already excludes
/// them for minors — x0146 — and still 403s direct entry). Fail-closed on unknown bands.
pub fn retain_rooms_for_tier(rooms: &mut Vec<RoomSummary>, tier: AgeTier) {
    rooms.retain(|r| catalog_row_visible(r.content_rating.as_deref(), tier));
}

/// Waiting Takeover CTA: unclaimed dormant only (#308 — claimed-dormant is not free).
pub fn waiting_can_takeover(summary: &RoomSummary) -> bool {
    summary.state == "dormant"
        && summary.handover_candidate_sub.is_none()
        && summary.active_host_sub.is_none()
}

/// #308: local already holds claimed-dormant (accept/takeover done; not yet Public-live).
pub fn waiting_claimed_by_local(summary: &RoomSummary, local_sub: &str) -> bool {
    summary.state == "dormant"
        && summary.active_host_sub.as_deref() == Some(local_sub)
        && summary.handover_candidate_sub.is_none()
}

/// Waiting Host Rescue / auto-start: pending nominate **or** already claimed by local (#308).
///
/// #445: nominate keeps the prior host live, so a pending candidate may see `state=active`.
pub fn waiting_should_host(summary: &RoomSummary, local_sub: &str) -> bool {
    if summary
        .handover_candidate_sub
        .as_deref()
        .is_some_and(|s| s == local_sub)
    {
        return true;
    }
    waiting_claimed_by_local(summary, local_sub)
}

#[derive(Debug, Deserialize)]
struct RoomsListResponse {
    rooms: Vec<RoomSummary>,
}

/// Classified failure from `GET /api/v1/rooms` (s-989).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListRoomsError {
    /// HTTP 401 Unauthorized — bearer token missing, invalid, or expired.
    AuthExpired,
    /// Network, JSON parse, or non-401 HTTP failure.
    Other(String),
}

impl std::fmt::Display for ListRoomsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AuthExpired => f.write_str("sign-in expired (HTTP 401)"),
            Self::Other(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for ListRoomsError {}

/// List rooms visible to the bearer (x007c). `mine_only` → `?mine=1`.
pub fn list_rooms(
    world_url: &str,
    access_token: &str,
    mine_only: bool,
) -> std::result::Result<Vec<RoomSummary>, ListRoomsError> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let url = if mine_only {
        format!("{base}/api/v1/rooms?mine=1")
    } else {
        format!("{base}/api/v1/rooms")
    };

    match ureq::get(&url).set("authorization", &authz).call() {
        Ok(resp) => {
            let body: RoomsListResponse = resp
                .into_json()
                .map_err(|e| ListRoomsError::Other(format!("parse rooms list: {e}")))?;
            Ok(body.rooms)
        }
        Err(ureq::Error::Status(401, _)) => Err(ListRoomsError::AuthExpired),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(ListRoomsError::Other(format!(
                "list rooms failed status={code} body={body}"
            )))
        }
        Err(err) => Err(ListRoomsError::Other(format!(
            "list rooms request failed: {err}"
        ))),
    }
}

/// Result of ensure-create / owner PUT (before join).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibilityEnsure {
    /// Created room or owner PUT applied the requested level.
    Applied,
    /// Room existed and caller is not owner (or missing): existing ACL unchanged.
    LeftExisting,
}

/// Ensure room exists with requested `visibility`.
///
/// - `201` create → [`VisibilityEnsure::Applied`]
/// - `409` + owner PUT ok → [`VisibilityEnsure::Applied`]
/// - `409` + PUT 403/404 → [`VisibilityEnsure::LeftExisting`] (join may still proceed)
///
/// x0148: `rating` is sent on **create only** (`content_rating`). An existing room keeps its
/// rating (the owner-only promote API is x0147, not wired here). A minor creating an adult band
/// is refused by world with 403 `content_rating_forbidden` — callers clamp first, but this
/// function never relaxes that gate.
pub fn ensure_room_visibility(
    world_url: &str,
    room_id: &str,
    access_token: &str,
    level: AccessLevel,
    rating: ContentRating,
) -> Result<VisibilityEnsure> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let visibility = level.as_str();
    let create_url = format!("{base}/api/v1/rooms");

    match ureq::post(&create_url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(create_room_body(room_id, level, rating))
    {
        Ok(_) => {
            log::info!(
                "created room={room_id} visibility={visibility} content_rating={}",
                rating.as_str()
            );
            Ok(VisibilityEnsure::Applied)
        }
        Err(ureq::Error::Status(409, _)) => {
            log::info!("room={room_id} exists; updating visibility if owner");
            set_visibility(world_url, room_id, access_token, level)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            bail!("create room failed status={code} body={body}")
        }
        Err(err) => Err(err).context("create room request failed"),
    }
}

/// `POST /api/v1/rooms` body (pure; unit-tested).
fn create_room_body(room_id: &str, level: AccessLevel, rating: ContentRating) -> serde_json::Value {
    serde_json::json!({
        "room_id": room_id,
        "visibility": level.as_str(),
        "content_rating": rating.as_str(),
    })
}

fn set_visibility(
    world_url: &str,
    room_id: &str,
    access_token: &str,
    level: AccessLevel,
) -> Result<VisibilityEnsure> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let visibility = level.as_str();
    let url = format!("{base}/api/v1/rooms/{room_id}/visibility");

    match ureq::put(&url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(serde_json::json!({ "visibility": visibility }))
    {
        Ok(_) => {
            log::info!("updated room={room_id} visibility={visibility}");
            Ok(VisibilityEnsure::Applied)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            // 2xx arrives as Ok(_); Status path only soft-skips 403/404.
            match map_put_visibility_http_status(code) {
                Ok(VisibilityEnsure::LeftExisting) => {
                    log::info!(
                        "visibility unchanged (not owner or missing); join will use current ACL"
                    );
                    Ok(VisibilityEnsure::LeftExisting)
                }
                Ok(VisibilityEnsure::Applied) | Err(_) => {
                    bail!("set visibility failed status={code} body={body}")
                }
            }
        }
        Err(err) => Err(err).context("set visibility request failed"),
    }
}

/// Pure mapping for owner PUT **error** statuses (unit-tested; no HTTP).
/// Success (2xx) is handled on the `Ok(_)` ureq path, not here.
fn map_put_visibility_http_status(status: u16) -> Result<VisibilityEnsure> {
    match status {
        403 | 404 => Ok(VisibilityEnsure::LeftExisting),
        code => bail!("set visibility failed status={code}"),
    }
}

/// Session summary from `GET /api/v1/rooms/:id` (x0080; no secrets).
pub fn get_room(world_url: &str, access_token: &str, room_id: &str) -> Result<RoomSummary> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let url = format!("{base}/api/v1/rooms/{room_id}");

    match ureq::get(&url).set("authorization", &authz).call() {
        Ok(resp) => resp.into_json().context("parse room session"),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            bail!("get room failed status={code} body={body}")
        }
        Err(err) => Err(err).context("get room request failed"),
    }
}

/// Graceful Handover stage A (`target_sub = None` → dormant).
/// Nominates candidate while keeping the prior host live (#445 / x00a1).
pub fn handover(
    world_url: &str,
    access_token: &str,
    room_id: &str,
    target_sub: Option<&str>,
) -> Result<RoomSummary> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let url = format!("{base}/api/v1/rooms/{room_id}/handover");
    let body = match target_sub {
        Some(sub) => serde_json::json!({ "target_sub": sub }),
        None => serde_json::json!({ "target_sub": null }),
    };

    match ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(body)
    {
        Ok(resp) => resp.into_json().context("parse handover"),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            bail!("handover failed status={code} body={body}")
        }
        Err(err) => Err(err).context("handover request failed"),
    }
}

/// Handover stage B: candidate accept CAS → active_host + lease (x00a1).
pub fn accept_handover(world_url: &str, access_token: &str, room_id: &str) -> Result<RoomSummary> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let url = format!("{base}/api/v1/rooms/{room_id}/handover/accept");

    match ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(serde_json::json!({}))
    {
        Ok(resp) => resp.into_json().context("parse handover accept"),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            bail!("handover accept failed status={code} body={body}")
        }
        Err(err) => Err(err).context("handover accept request failed"),
    }
}

/// x0105: owner kick — add `sub` to denied_subs + rotate key in one CAS.
pub fn kick_member(world_url: &str, access_token: &str, room_id: &str, sub: &str) -> Result<()> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let url = format!("{base}/api/v1/rooms/{room_id}/kick");
    let body = serde_json::json!({ "sub": sub });

    match ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(body)
    {
        Ok(_resp) => Ok(()),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            bail!("kick failed status={code} body={body}")
        }
        Err(err) => Err(err).context("kick request failed"),
    }
}

/// Manual Takeover CAS while dormant / lease-expired (x0080).
pub fn takeover(world_url: &str, access_token: &str, room_id: &str) -> Result<RoomSummary> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let url = format!("{base}/api/v1/rooms/{room_id}/takeover");

    match ureq::post(&url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(serde_json::json!({}))
    {
        Ok(resp) => resp.into_json().context("parse takeover"),
        Err(ureq::Error::Status(409, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            // x0080: another caller won CAS — stay joined as guest; do not re-login.
            bail!("takeover_conflict (409): another host claimed; body={body}")
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            bail!("takeover failed status={code} body={body}")
        }
        Err(err) => Err(err).context("takeover request failed"),
    }
}

#[cfg(test)]
mod tests;
