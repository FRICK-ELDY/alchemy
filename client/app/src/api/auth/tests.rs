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

// --- s-964: MemberId / affiliation / /me guard tests ---

const FIXTURE_SHARED_UUID: &str = "44444444-4444-4444-8444-444444444444";
const FIXTURE_OPERATOR_A: &str = "11111111-1111-4111-8111-111111111111";
const FIXTURE_OPERATOR_B: &str = "22222222-2222-4222-8222-222222222222";

#[test]
fn fixed_fixture_same_uuid_and_username_across_operators_are_distinct_members() {
    let Some(alice_a) = MemberId::new(FIXTURE_OPERATOR_A, FIXTURE_SHARED_UUID) else {
        panic!("valid fixture A");
    };
    let Some(alice_b) = MemberId::new(FIXTURE_OPERATOR_B, FIXTURE_SHARED_UUID) else {
        panic!("valid fixture B");
    };
    assert_ne!(alice_a, alice_b);
    assert_eq!(format_handle("alice", "a.example"), "@alice@a.example");
    assert_eq!(format_handle("alice", "b.example"), "@alice@b.example");
}

#[test]
fn fixed_fixture_same_operator_and_user_id_remains_same_member_after_rename() {
    let Some(before_rename) = MemberId::new(FIXTURE_OPERATOR_A, FIXTURE_SHARED_UUID) else {
        panic!("valid before");
    };
    let Some(after_rename) = MemberId::new(FIXTURE_OPERATOR_A, FIXTURE_SHARED_UUID) else {
        panic!("valid after");
    };
    assert_eq!(before_rename, after_rename);
    assert_eq!(
        canonical_handle_key("Alice", "A.Example"),
        "@alice@a.example"
    );
    assert_ne!(
        canonical_handle_key("alice", "a.example"),
        canonical_handle_key("alice_renamed", "a.example")
    );
}

#[test]
fn truncate_handle_preserves_domain_before_username() {
    // Full fits: "@alice@a.example" (16 chars)
    assert_eq!(
        truncate_handle_prefer_domain("alice", "a.example", 20),
        "@alice@a.example"
    );
    // Narrow: keep "@a.example" (10 chars) and truncate username
    let mid = truncate_handle_prefer_domain("very_long_alice_name", "a.example", 18);
    assert!(mid.ends_with("@a.example"), "mid={mid}");
    assert!(mid.chars().count() <= 18, "mid={mid}");
    assert_eq!(mid, "@very...@a.example");

    // Very narrow: exact domain width keeps "@a.example"
    assert_eq!(
        truncate_handle_prefer_domain("very_long_alice_name", "a.example", 10),
        "@a.example"
    );
}

#[test]
fn classify_handle_domain_only_final_example_label_is_lab() {
    assert_eq!(classify_handle_domain("a.example"), AffiliationBadge::Lab);
    assert_eq!(
        classify_handle_domain("lab.a.EXAMPLE"),
        AffiliationBadge::Lab
    );
    assert_eq!(AffiliationBadge::Lab.label(), "ラボ");

    assert_eq!(
        classify_handle_domain("example.com"),
        AffiliationBadge::SelfDeclared
    );
    assert_eq!(
        classify_handle_domain("a.example.org"),
        AffiliationBadge::SelfDeclared
    );
    assert_eq!(
        classify_handle_domain("myexample"),
        AffiliationBadge::SelfDeclared
    );
    assert_eq!(
        classify_handle_domain("example"),
        AffiliationBadge::SelfDeclared
    );
    assert_eq!(AffiliationBadge::SelfDeclared.label(), "自己申告");
}

#[test]
fn parse_me_ignores_verified_flag_and_drops_email_and_raw_payload() {
    let body = r#"{
        "user_id": "44444444-4444-4444-8444-444444444444",
        "username": "alice",
        "email": "secret-alice@private.test",
        "status": "active",
        "email_verified": true,
        "raw_sentinel": "DO_NOT_LEAK_ME_BODY",
        "operator": {
            "operator_id": "11111111-1111-4111-8111-111111111111",
            "display_name": "Example Prod",
            "handle_domain": "frick-eldy.com",
            "verified": true,
            "official": true
        }
    }"#;
    let me = match parse_me_affiliation(body) {
        Ok(m) => m,
        Err(err) => panic!("parse_me_affiliation failed: {err}"),
    };
    let Some(op) = me.operator.clone() else {
        panic!("expected operator");
    };
    // Server self-declared verified=true must be ignored; non-example domain stays 自己申告.
    assert_eq!(op.badge(), AffiliationBadge::SelfDeclared);
    assert_eq!(op.badge().label(), "自己申告");

    let state = resolve_affiliation_outcome(
        1,
        1,
        FIXTURE_SHARED_UUID,
        Some(FIXTURE_SHARED_UUID),
        "https://auth.frick-eldy.com",
        Ok(me.clone()),
    );
    let Some(state) = state else {
        panic!("expected resolved state");
    };
    let debug_me = format!("{me:?}");
    let debug_state = format!("{state:?}");
    let display_state = format!("{state}");
    for rendered in [&debug_me, &debug_state, &display_state] {
        assert!(!rendered.contains("secret-alice@private.test"));
        assert!(!rendered.contains("DO_NOT_LEAK_ME_BODY"));
        assert!(!rendered.contains("verified"));
    }
}

#[test]
fn resolve_affiliation_outcome_enforces_epoch_user_id_and_fallbacks() {
    let me_a = MeAffiliation {
        user_id: FIXTURE_SHARED_UUID.into(),
        username: "alice".into(),
        operator: OperatorIdentity::new(FIXTURE_OPERATOR_A, "FRICK Lab A", "a.example"),
    };
    // Stale epoch is dropped.
    assert!(resolve_affiliation_outcome(
        1,
        2,
        FIXTURE_SHARED_UUID,
        Some(FIXTURE_SHARED_UUID),
        "http://127.0.0.1:4000",
        Ok(me_a.clone()),
    )
    .is_none());

    // Signed out (current_user_id == None) is dropped.
    assert!(resolve_affiliation_outcome(
        2,
        2,
        FIXTURE_SHARED_UUID,
        None,
        "http://127.0.0.1:4000",
        Ok(me_a.clone()),
    )
    .is_none());

    // Mismatched user_id in response is dropped.
    let wrong_user = MeAffiliation {
        user_id: "99999999-9999-4999-8999-999999999999".into(),
        username: "bob".into(),
        operator: OperatorIdentity::new(FIXTURE_OPERATOR_A, "FRICK Lab A", "a.example"),
    };
    assert!(resolve_affiliation_outcome(
        2,
        2,
        FIXTURE_SHARED_UUID,
        Some(FIXTURE_SHARED_UUID),
        "http://127.0.0.1:4000",
        Ok(wrong_user),
    )
    .is_none());

    // Legacy / unconfigured server (operator: None) → Unconfirmed with endpoint.
    let legacy = MeAffiliation {
        user_id: FIXTURE_SHARED_UUID.into(),
        username: "alice".into(),
        operator: None,
    };
    assert_eq!(
        resolve_affiliation_outcome(
            2,
            2,
            FIXTURE_SHARED_UUID,
            Some(FIXTURE_SHARED_UUID),
            "http://127.0.0.1:4000",
            Ok(legacy),
        ),
        Some(AffiliationState::Unconfirmed {
            endpoint: "http://127.0.0.1:4000".into(),
        })
    );

    // Fetch failure → Unconfirmed with endpoint.
    assert_eq!(
        resolve_affiliation_outcome(
            2,
            2,
            FIXTURE_SHARED_UUID,
            Some(FIXTURE_SHARED_UUID),
            "http://127.0.0.1:4000",
            Err(()),
        ),
        Some(AffiliationState::Unconfirmed {
            endpoint: "http://127.0.0.1:4000".into(),
        })
    );
}
