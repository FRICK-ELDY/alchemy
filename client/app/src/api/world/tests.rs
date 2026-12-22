//! Unit tests for `api::world` (visibility, content rating, waiting host state, and s-991 catalog preview).

use super::*;

#[test]
fn visibility_ensure_variants_are_distinct() {
    assert_ne!(VisibilityEnsure::Applied, VisibilityEnsure::LeftExisting);
    assert_eq!(AccessLevel::Public.as_str(), "public");
}

#[test]
fn put_error_status_maps_soft_skip_only() -> Result<()> {
    assert_eq!(
        map_put_visibility_http_status(403)?,
        VisibilityEnsure::LeftExisting
    );
    assert_eq!(
        map_put_visibility_http_status(404)?,
        VisibilityEnsure::LeftExisting
    );
    assert!(map_put_visibility_http_status(200).is_err());
    assert!(map_put_visibility_http_status(500).is_err());
    assert!(map_put_visibility_http_status(422).is_err());
    Ok(())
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
        content_rating: None,
        display_name: None,
        description: None,
        thumbnail_uri: None,
    }
}

#[test]
fn create_body_carries_content_rating() {
    let body = create_room_body("r1", AccessLevel::Public, ContentRating::AdultSocial);
    assert_eq!(body["room_id"], "r1");
    assert_eq!(body["visibility"], "public");
    assert_eq!(body["content_rating"], "adult_social");
    let default = create_room_body("r1", AccessLevel::Friends, ContentRating::default());
    assert_eq!(default["content_rating"], "all_ages");
}

#[test]
fn room_summary_content_rating_defaults_to_none() -> Result<()> {
    let old: RoomSummary = serde_json::from_str(
        r#"{"room_id":"a","visibility":"public","owner_sub":"o","role_hint":"joinable"}"#,
    )?;
    assert_eq!(old.content_rating, None);
    let nsfw: RoomSummary = serde_json::from_str(
        r#"{"room_id":"a","visibility":"public","owner_sub":"o","role_hint":"joinable","content_rating":"nsfw"}"#,
    )?;
    assert_eq!(nsfw.content_rating.as_deref(), Some("nsfw"));
    Ok(())
}

#[test]
fn s991_room_summary_preview_compat_old_and_new_servers() -> Result<()> {
    // Older world-server omitting display_name / description -> both None.
    let old: RoomSummary = serde_json::from_str(
        r#"{"room_id":"legacy-1","visibility":"public","owner_sub":"o","role_hint":"joinable"}"#,
    )?;
    assert_eq!(old.display_name, None);
    assert_eq!(old.description, None);
    assert_eq!(old.sanitized_display_name(), None);
    assert_eq!(old.sanitized_description(), None);

    // Explicit JSON nulls -> None.
    let nulls: RoomSummary = serde_json::from_str(
        r#"{"room_id":"null-1","visibility":"public","owner_sub":"o","role_hint":"joinable","display_name":null,"description":null}"#,
    )?;
    assert_eq!(nulls.sanitized_display_name(), None);
    assert_eq!(nulls.sanitized_description(), None);

    // New server with preview fields and unknown future fields -> safely ignored.
    let modern: RoomSummary = serde_json::from_str(
        r#"{"room_id":"plaza-1","visibility":"public","owner_sub":"o","role_hint":"joinable","display_name":"Starlight Plaza","description":"Evening hangout","thumbnail_hash":"future"}"#,
    )?;
    assert_eq!(
        modern.sanitized_display_name().as_deref(),
        Some("Starlight Plaza")
    );
    assert_eq!(
        modern.sanitized_description().as_deref(),
        Some("Evening hangout")
    );
    Ok(())
}

#[test]
fn s991_sanitize_catalog_preview_strips_controls_and_truncates_multibyte() {
    assert_eq!(
        sanitize_catalog_preview_text(Some("  Dawn\r\nGarden\0\u{202E}  "), 64).as_deref(),
        Some("Dawn Garden")
    );
    assert_eq!(
        sanitize_catalog_preview_text(Some("\t\r\n\0\u{001B}\u{202E}   "), 64),
        None
    );
    assert_eq!(sanitize_catalog_preview_text(None, 64), None);

    // Long Japanese string truncated cleanly at Unicode scalar boundary with ASCII "...".
    let long_ja = "あ".repeat(100);
    let Some(short) = sanitize_catalog_preview_text(Some(&long_ja), 20) else {
        panic!("expected non-empty truncated Japanese preview");
    };
    assert_eq!(short.chars().count(), 20);
    assert!(short.ends_with("..."));

    // Tiny cap never panics.
    assert_eq!(
        sanitize_catalog_preview_text(Some("abcdef"), 3).as_deref(),
        Some("abc")
    );
    assert_eq!(sanitize_catalog_preview_text(Some("abcdef"), 0), None);
}

#[test]
fn retain_rooms_for_tier_hides_adult_bands_from_minor() {
    let mk = |id: &str, rating: Option<&str>, name: &str| RoomSummary {
        room_id: id.into(),
        content_rating: rating.map(str::to_string),
        display_name: Some(name.into()),
        description: Some(format!("desc for {id}")),
        ..summary("active", Some("h"), None)
    };
    let rooms = vec![
        mk("old", None, "Old World"),
        mk("all", Some("all_ages"), "All Ages Plaza"),
        mk("adult", Some("adult_social"), "Adult Lounge"),
        mk("nsfw", Some("nsfw"), "NSFW Room"),
        mk("future", Some("future_band"), "Future Band"),
    ];

    let mut minor = rooms.clone();
    retain_rooms_for_tier(&mut minor, AgeTier::Minor);
    let ids: Vec<&str> = minor.iter().map(|r| r.room_id.as_str()).collect();
    assert_eq!(ids, ["old", "all"]);
    assert!(!minor
        .iter()
        .any(|r| r.display_name.as_deref() == Some("Adult Lounge")));
    assert!(!minor
        .iter()
        .any(|r| r.display_name.as_deref() == Some("NSFW Room")));

    let mut adult = rooms;
    retain_rooms_for_tier(&mut adult, AgeTier::Adult);
    let ids: Vec<&str> = adult.iter().map(|r| r.room_id.as_str()).collect();
    assert_eq!(ids, ["old", "all", "adult", "nsfw"]);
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
