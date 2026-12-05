//! world-server Room HTTP helpers (x0037 + x007c catalog + x0080 host session).
//!
//! Guarantees: create-with-visibility; owner visibility update; reports soft-skip distinctly;
//! catalog list returns visible rooms only (no room_key / Token / wire_cap);
//! Public catalog is `state=active` only; mine may include dormant (x0080).
//! Non-guarantees: room_id rename / Zenoh resubscribe; display-name persistence;
//! Frame reachability from catalog rows.
//!
//! Ownership note (x0021 / x0037): host normally `POST /rooms` first (same account as client).
//! Client may also `POST` when host has not created yet — then host must use the **same**
//! auth identity or host Token will 403. Prefer launcher order: host up → client Start.
//! x0080: compute host may differ from `owner_sub` after handover / takeover.

use anyhow::{bail, Context, Result};
use serde::Deserialize;

pub use crate::access_level::AccessLevel;

/// One visible room from `GET /api/v1/rooms` (x007c / x0080).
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
}

fn default_unknown_state() -> String {
    "unknown".into()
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

/// List rooms visible to the bearer (x007c). `mine_only` → `?mine=1`.
pub fn list_rooms(
    world_url: &str,
    access_token: &str,
    mine_only: bool,
) -> Result<Vec<RoomSummary>> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let url = if mine_only {
        format!("{base}/api/v1/rooms?mine=1")
    } else {
        format!("{base}/api/v1/rooms")
    };

    match ureq::get(&url).set("authorization", &authz).call() {
        Ok(resp) => {
            let body: RoomsListResponse = resp.into_json().context("parse rooms list")?;
            Ok(body.rooms)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            bail!("list rooms failed status={code} body={body}")
        }
        Err(err) => Err(err).context("list rooms request failed"),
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
pub fn ensure_room_visibility(
    world_url: &str,
    room_id: &str,
    access_token: &str,
    level: AccessLevel,
) -> Result<VisibilityEnsure> {
    let base = world_url.trim_end_matches('/');
    let authz = format!("Bearer {access_token}");
    let visibility = level.as_str();
    let create_url = format!("{base}/api/v1/rooms");

    match ureq::post(&create_url)
        .set("content-type", "application/json")
        .set("authorization", &authz)
        .send_json(serde_json::json!({
            "room_id": room_id,
            "visibility": visibility,
        })) {
        Ok(_) => {
            log::info!("created room={room_id} visibility={visibility}");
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
mod tests {
    use super::*;

    #[test]
    fn visibility_ensure_variants_are_distinct() {
        assert_ne!(VisibilityEnsure::Applied, VisibilityEnsure::LeftExisting);
        assert_eq!(AccessLevel::Public.as_str(), "public");
    }

    #[test]
    fn put_error_status_maps_soft_skip_only() {
        assert_eq!(
            map_put_visibility_http_status(403).unwrap(),
            VisibilityEnsure::LeftExisting
        );
        assert_eq!(
            map_put_visibility_http_status(404).unwrap(),
            VisibilityEnsure::LeftExisting
        );
        assert!(map_put_visibility_http_status(200).is_err());
        assert!(map_put_visibility_http_status(500).is_err());
        assert!(map_put_visibility_http_status(422).is_err());
    }

    fn summary(
        state: &str,
        active_host_sub: Option<&str>,
        handover_candidate_sub: Option<&str>,
    ) -> RoomSummary {
        RoomSummary {
            room_id: "r".into(),
            visibility: "public".into(),
            owner_sub: "owner".into(),
            role_hint: "joinable".into(),
            state: state.into(),
            active_host_sub: active_host_sub.map(str::to_string),
            handover_candidate_sub: handover_candidate_sub.map(str::to_string),
        }
    }

    #[test]
    fn waiting_can_takeover_requires_unclaimed_dormant() {
        assert!(waiting_can_takeover(&summary("dormant", None, None)));
        assert!(!waiting_can_takeover(&summary(
            "dormant",
            Some("claimer"),
            None
        )));
        assert!(!waiting_can_takeover(&summary(
            "dormant",
            None,
            Some("cand")
        )));
        assert!(!waiting_can_takeover(&summary("active", Some("h"), None)));
    }

    #[test]
    fn waiting_should_host_covers_nominate_and_claim() {
        let me = "me";
        assert!(waiting_should_host(&summary("dormant", None, Some(me)), me));
        // #445: nominate keeps prior host live — candidate may see active.
        assert!(waiting_should_host(
            &summary("active", Some("prior"), Some(me)),
            me
        ));
        assert!(waiting_claimed_by_local(
            &summary("dormant", Some(me), None),
            me
        ));
        assert!(waiting_should_host(&summary("dormant", Some(me), None), me));
        assert!(!waiting_claimed_by_local(
            &summary("dormant", None, Some(me)),
            me
        ));
        assert!(!waiting_should_host(
            &summary("dormant", Some("other"), None),
            me
        ));
        assert!(!waiting_should_host(&summary("dormant", None, None), me));
        assert!(!waiting_should_host(
            &summary("active", Some("prior"), None),
            me
        ));
    }
}
