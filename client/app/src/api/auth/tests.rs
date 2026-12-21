use super::*;
use std::time::{Duration, Instant};

fn status_err(code: u16) -> anyhow::Error {
    let resp = ureq::Response::new(code, "status", "").expect("response");
    anyhow::Error::new(ureq::Error::Status(code, resp)).context("auth login failed")
}

#[test]
fn is_http_status_matches_only_the_given_code_through_context() {
    assert!(is_http_status(&status_err(401), 401));
    assert!(!is_http_status(&status_err(500), 401));
    assert!(!is_http_status(&anyhow::anyhow!("network down"), 401));
    let auth_http = anyhow::Error::new(AuthHttpError {
        status: 401,
        message: "invalid credentials".into(),
        field_keys: Vec::new(),
    });
    assert!(is_http_status(&auth_http, 401));
    assert!(!is_http_status(&auth_http, 422));
}

#[test]
fn parse_auth_http_error_keeps_field_order_for_focus() {
    let body = r#"{"errors":{"detail":"x","fields":{"email":["is required"],"password":["is required"]}}}"#;
    let parsed = parse_auth_http_error(422, body);
    assert_eq!(parsed.field_keys, vec!["email", "password"]);
    assert!(parsed.message.starts_with("Email is required"));
}

#[test]
fn parse_auth_http_error_skips_empty_field_arrays() {
    let body = r#"{"errors":{"fields":{"email":[],"username":["is required"]}}}"#;
    let parsed = parse_auth_http_error(422, body);
    assert_eq!(parsed.field_keys, vec!["username"]);
    assert_eq!(parsed.message, "Username is required");
}

#[test]
fn auth_gate_clear_resets_join() {
    let mut g = AuthGate::default();
    g.apply_auth_session(AuthSession {
        access_token: "a".into(),
        token_type: "Bearer".into(),
        expires_in: 1,
        refresh_token: Some("r".into()),
        user: AuthUser {
            user_id: "u".into(),
            username: "alice".into(),
            email: "a@b.c".into(),
            email_verified: true,
        },
    });
    g.apply_room("rt".into(), "sub".into(), 300, true);
    g.set_host_room_token(Some("hrt".into()));
    assert!(g.is_authenticated());
    assert!(g.is_joined());
    assert!(g.host_room_token.is_some());
    assert!(g.room_deadline.is_some());
    assert!(g.access_deadline.is_some());
    assert!(g.access_hard_expire.is_some());
    assert!(g.access_expires_in_remaining().is_some_and(|s| s >= 1));
    assert!(g.allow_p2p);
    g.clear_session();
    assert!(!g.is_authenticated());
    assert!(!g.is_joined());
    assert!(!g.allow_p2p);
    assert!(g.host_room_token.is_none());
    assert!(g.room_deadline.is_none());
    assert!(g.access_deadline.is_none());
    assert!(g.access_hard_expire.is_none());
}

#[test]
fn allow_p2p_follows_room_token_and_clears_on_leave() {
    let mut g = AuthGate::default();
    assert!(!g.allow_p2p, "fail-closed default");
    g.apply_room("rt".into(), "sub".into(), 300, false);
    assert!(!g.allow_p2p);
    g.apply_room_refresh("rt2".into(), "sub".into(), 300, true);
    assert!(g.allow_p2p);
    g.apply_room_refresh("rt3".into(), "sub".into(), 300, false);
    assert!(!g.allow_p2p);
    g.apply_room_refresh("rt4".into(), "sub".into(), 300, true);
    g.clear_room();
    assert!(!g.allow_p2p);
}

fn session_with_refresh(access: &str, refresh: Option<&str>) -> AuthSession {
    AuthSession {
        access_token: access.into(),
        token_type: "Bearer".into(),
        expires_in: 900,
        refresh_token: refresh.map(str::to_string),
        user: AuthUser {
            user_id: "u".into(),
            username: "alice".into(),
            email: "a@b.c".into(),
            email_verified: true,
        },
    }
}

#[test]
fn format_auth_http_error_prefers_field_messages() {
    let body = r#"{"errors":{"detail":"email required","fields":{"email":["is required"]}}}"#;
    assert_eq!(format_auth_http_error(422, body), "Email is required");
    let multi = r#"{"errors":{"fields":{"email":["is required"],"username":["is required"]}}}"#;
    assert_eq!(
        format_auth_http_error(422, multi),
        "Username is required; Email is required"
    );
    assert_eq!(
        format_auth_http_error(422, r#"{"errors":{"detail":"could not create account"}}"#),
        "could not create account"
    );
    assert_eq!(format_auth_http_error(422, ""), "request failed (HTTP 422)");
}

#[test]
fn auth_user_defaults_email_verified_false() {
    let user: AuthUser = serde_json::from_str(r#"{"user_id":"u","username":"a","email":"a@b.c"}"#)
        .expect("AuthUser");
    assert!(!user.email_verified);
}

#[test]
fn reconsent_session_swaps_access_and_keeps_refresh() {
    let mut g = AuthGate::default();
    g.apply_auth_session(session_with_refresh("old", Some("r1")));
    // POST /tos issues no refresh token.
    g.apply_reconsent_session(session_with_refresh("new", None));
    assert_eq!(g.access_token.as_deref(), Some("new"));
    assert_eq!(g.refresh_token.as_deref(), Some("r1"));
    assert!(g.access_deadline.is_some());
    assert!(g.access_hard_expire.is_some());
}

#[test]
fn reconsent_session_takes_a_refresh_token_if_one_is_ever_issued() {
    let mut g = AuthGate::default();
    g.apply_auth_session(session_with_refresh("old", Some("r1")));
    g.apply_reconsent_session(session_with_refresh("new", Some("r2")));
    assert_eq!(g.refresh_token.as_deref(), Some("r2"));
}

#[test]
fn access_expires_in_remaining_none_when_expired() {
    let g = AuthGate {
        access_hard_expire: Some(Instant::now() - Duration::from_secs(1)),
        ..Default::default()
    };
    assert!(g.access_expires_in_remaining().is_none());
}

#[test]
fn refresh_deadline_none_when_ttl_zero() {
    assert!(refresh_deadline(0).is_none());
}

#[test]
fn refresh_deadline_at_80_percent() {
    let before = Instant::now();
    let d = refresh_deadline(100).expect("deadline");
    let after = Instant::now();
    let wait = d.saturating_duration_since(before);
    assert!(
        wait.as_secs() >= 79 && wait.as_secs() <= 81,
        "wait={wait:?}"
    );
    let _ = after;
}
