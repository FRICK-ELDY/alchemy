//! Home / MainHub destination clarity, catalog state separation, and gate tests (s-989).
//!
//! Covers:
//! - Empty (0 public rooms), multiple rooms, loading, catalog failure, and auth expiration.
//! - `server_operator` ON/OFF gating for Create / Host / Organizing.
//! - Removal of unimplemented "Friends coming soon" / "Popular catalog" placeholders.
//! - Preservation of operator affiliation display and room visibility/owner constraints.
//! - Pre-room "Try the garden" handoff (closes Dash only when not in a room).

use super::*;
use crate::api::auth::{
    AffiliatedMember, AffiliationBadge, AffiliationState, MemberId, OperatorIdentity,
};
use crate::prefs::operator::GatewayLocale;

fn signed_in_main_hub(locale: GatewayLocale, server_operator: bool) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.locale = locale;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.server_operator = server_operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui
}

fn require_hit(ui: &SystemUi, id: WidgetId) -> Rect {
    match page_hit_rect(ui, id) {
        Some(r) => r,
        None => panic!("expected hit rect for {id:?}"),
    }
}

fn rects_disjoint(a: Rect, b: Rect) -> bool {
    a.x + a.w <= b.x + 0.5
        || b.x + b.w <= a.x + 0.5
        || a.y + a.h <= b.y + 0.5
        || b.y + b.h <= a.y + 0.5
}

#[test]
fn s989_public_empty_offers_reload_garden_and_gated_create() {
    // server_operator = OFF: reload + garden available; create & join unavailable.
    let mut ui = signed_in_main_hub(GatewayLocale::En, false);
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.state.room.worlds_rooms.clear();
    ui.rebuild();

    assert!(page_label_contains(&ui, "No public worlds right now"));
    assert!(page_has_hit(&ui, WidgetId::MainHubRefresh));
    assert!(page_has_hit(&ui, WidgetId::MainHubRetry));
    assert!(page_has_hit(&ui, WidgetId::MainHubTryGarden));
    assert!(!page_has_hit(&ui, WidgetId::MainHubCreateWorld));
    assert!(!page_has_hit(&ui, WidgetId::MainHubJoin));

    // Clicking Reload requests a catalog refresh.
    let retry = require_hit(&ui, WidgetId::MainHubRetry);
    assert_eq!(
        ui.on_click(retry.x + 2.0, retry.y + 2.0),
        UiAction::WorldsRefresh
    );

    // server_operator = ON: Create world CTA also appears on the empty state card.
    ui.state.server_operator = true;
    ui.rebuild();
    assert!(page_has_hit(&ui, WidgetId::MainHubRetry));
    assert!(page_has_hit(&ui, WidgetId::MainHubTryGarden));
    assert!(page_has_hit(&ui, WidgetId::MainHubCreateWorld));
    assert!(!page_has_hit(&ui, WidgetId::MainHubJoin));

    let create = require_hit(&ui, WidgetId::MainHubCreateWorld);
    assert_eq!(ui.on_click(create.x + 2.0, create.y + 2.0), UiAction::None);
    assert!(ui.state.room.home_create_open);
    assert_eq!(ui.state.connection.shell, OnboardingShell::Dash);
}

#[test]
fn s989_public_multiple_rooms_allow_selection_and_join_preserving_visibility() {
    let mut ui = signed_in_main_hub(GatewayLocale::En, false);
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.state.room.worlds_rooms = vec![
        (
            "plaza".into(),
            "public".into(),
            "joinable".into(),
            "host-a".into(),
        ),
        (
            "studio".into(),
            "public".into(),
            "owner".into(),
            "alice".into(),
        ),
    ];
    ui.rebuild();

    assert!(page_label_contains(&ui, "plaza - public"));
    assert!(page_label_contains(&ui, "studio - public"));
    // Join stays disabled until a room row is explicitly selected.
    assert!(!page_has_hit(&ui, WidgetId::MainHubJoin));
    assert!(!page_has_hit(&ui, WidgetId::MainHubRetry));

    let row0 = require_hit(&ui, WidgetId::MainPublicRow0);
    assert_eq!(ui.on_click(row0.x + 2.0, row0.y + 2.0), UiAction::None);
    assert_eq!(ui.state.room.worlds_selected.as_deref(), Some("plaza"));

    let join = require_hit(&ui, WidgetId::MainHubJoin);
    assert_eq!(
        ui.on_click(join.x + 2.0, join.y + 2.0),
        UiAction::WorldsJoinGuest
    );
}

#[test]
fn s989_loading_and_failure_are_distinct_from_empty_and_offer_recovery() {
    let mut ui = signed_in_main_hub(GatewayLocale::En, true);

    // Loading state: distinct from empty & failure; offers garden + allowed create; Join off.
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Loading;
    ui.rebuild();
    assert!(page_label_contains(&ui, "Loading public worlds"));
    assert!(!page_label_contains(&ui, "No public worlds right now"));
    assert!(page_has_hit(&ui, WidgetId::MainHubTryGarden));
    assert!(page_has_hit(&ui, WidgetId::MainHubCreateWorld));
    assert!(!page_has_hit(&ui, WidgetId::MainHubJoin));

    // Failure state: distinct from empty; offers Retry, Try garden, and Create (since operator ON).
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Failed;
    ui.state.room.worlds_status = "Catalog failed: network timeout".into();
    ui.rebuild();
    assert!(page_label_contains(&ui, "Could not load public worlds"));
    assert!(!page_label_contains(&ui, "No public worlds right now"));
    assert!(page_has_hit(&ui, WidgetId::MainHubRetry));
    assert!(page_has_hit(&ui, WidgetId::MainHubTryGarden));
    assert!(page_has_hit(&ui, WidgetId::MainHubCreateWorld));
    assert!(!page_has_hit(&ui, WidgetId::MainHubJoin));

    // Narrow viewport: all three recovery buttons remain disjoint and inside bounds.
    ui.state.canvas_w = 480.0;
    ui.state.canvas_h = 800.0;
    ui.rebuild();
    let r_retry = require_hit(&ui, WidgetId::MainHubRetry);
    let r_garden = require_hit(&ui, WidgetId::MainHubTryGarden);
    let r_create = require_hit(&ui, WidgetId::MainHubCreateWorld);
    assert!(rects_disjoint(r_retry, r_garden));
    assert!(rects_disjoint(r_retry, r_create));
    assert!(rects_disjoint(r_garden, r_create));

    // Retry triggers WorldsRefresh.
    assert_eq!(
        ui.on_click(r_retry.x + 2.0, r_retry.y + 2.0),
        UiAction::WorldsRefresh
    );
}

#[test]
fn s989_auth_expired_blocks_join_host_create_and_offers_sign_in_and_garden() {
    let mut ui = signed_in_main_hub(GatewayLocale::En, true);
    ui.state.room.worlds_catalog_state = WorldsCatalogState::AuthExpired;
    ui.state.room.worlds_rooms.clear();
    ui.rebuild();

    assert!(page_label_contains(&ui, "Sign-in expired"));
    assert!(page_has_hit(&ui, WidgetId::MainHubSignInAgain));
    assert!(page_has_hit(&ui, WidgetId::MainHubTryGarden));
    assert!(!page_has_hit(&ui, WidgetId::MainHubJoin));
    assert!(!page_has_hit(&ui, WidgetId::MainHubCreateWorld));

    // Organizing tab also blocks Host and Create when auth is expired.
    ui.state.main_hub_tab = MainHubTab::Organizing;
    ui.rebuild();
    assert!(page_label_contains(&ui, "Sign-in expired"));
    assert!(page_has_hit(&ui, WidgetId::MainHubSignInAgain));
    assert!(page_has_hit(&ui, WidgetId::MainHubTryGarden));
    assert!(!page_has_hit(&ui, WidgetId::WorldsHostRoom));
    assert!(!page_has_hit(&ui, WidgetId::MainHubCreateWorld));

    // Clicking Sign in again resets shell to Step1Operator and emits AuthLogout
    // (Desktop `auth_logout` then clears tokens, vault, and runtime caches).
    let sign_in = require_hit(&ui, WidgetId::MainHubSignInAgain);
    assert_eq!(
        ui.on_click(sign_in.x + 2.0, sign_in.y + 2.0),
        UiAction::AuthLogout
    );
    assert_eq!(ui.state.connection.shell, OnboardingShell::Step1Operator);
}

#[test]
fn s989_server_operator_and_owner_host_gates_are_not_bypassed() {
    // OFF: Organizing tab stays on Participation and shows Settings guidance.
    let mut ui = signed_in_main_hub(GatewayLocale::En, false);
    ui.rebuild();
    let org_tab = require_hit(&ui, WidgetId::MainTabOrganizing);
    assert_eq!(
        ui.on_click(org_tab.x + 2.0, org_tab.y + 2.0),
        UiAction::None
    );
    assert_eq!(ui.state.main_hub_tab, MainHubTab::Participation);

    // ON: Organizing allows Host ONLY for rooms where role_hint == "owner".
    ui.state.server_operator = true;
    ui.state.main_hub_tab = MainHubTab::Organizing;
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.state.room.worlds_rooms = vec![
        (
            "guest-room".into(),
            "private".into(),
            "joinable".into(),
            "bob".into(),
        ),
        (
            "my-room".into(),
            "private".into(),
            "owner".into(),
            "alice".into(),
        ),
    ];
    ui.state.room.worlds_selected = Some("guest-room".into());
    ui.rebuild();
    assert!(!page_has_hit(&ui, WidgetId::WorldsHostRoom));

    ui.state.room.worlds_selected = Some("my-room".into());
    ui.rebuild();
    let host = require_hit(&ui, WidgetId::WorldsHostRoom);
    assert_eq!(
        ui.on_click(host.x + 2.0, host.y + 2.0),
        UiAction::WorldsHostRoom
    );
}

#[test]
fn s989_try_garden_closes_dash_only_when_pre_room() {
    let mut ui = signed_in_main_hub(GatewayLocale::Ja, false);
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.rebuild();
    assert!(page_label_contains(&ui, "庭で試す"));

    let garden = require_hit(&ui, WidgetId::MainHubTryGarden);
    assert_eq!(ui.on_click(garden.x + 2.0, garden.y + 2.0), UiAction::None);
    assert!(!ui.state.open, "pre-room Try garden should close Dash");

    // While in a room, signed-in Dash Home must not offer Try garden.
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.room.worlds_in_room = true;
    ui.rebuild();
    assert!(!page_has_hit(&ui, WidgetId::MainHubTryGarden));
}

#[test]
fn s989_no_unimplemented_friends_or_popular_stubs_and_affiliation_preserved() {
    let Some(operator) = OperatorIdentity::new(
        "11111111-1111-4111-8111-111111111111",
        "FRICK Lab A",
        "a.example",
    ) else {
        panic!("valid operator");
    };
    let Some(member_id) = MemberId::new(
        "11111111-1111-4111-8111-111111111111",
        "44444444-4444-4444-8444-444444444444",
    ) else {
        panic!("valid member_id");
    };
    let aff = AffiliationState::Confirmed(AffiliatedMember {
        member_id,
        username: "alice".into(),
        operator,
        badge: AffiliationBadge::Lab,
    });

    for (shell, tab, width) in [
        (OnboardingShell::MainHub, MainHubTab::Participation, 960.0),
        (OnboardingShell::MainHub, MainHubTab::Participation, 560.0),
        (OnboardingShell::MainHub, MainHubTab::Organizing, 960.0),
        (OnboardingShell::Dash, MainHubTab::Participation, 960.0),
    ] {
        let mut ui = signed_in_main_hub(GatewayLocale::Ja, true);
        ui.state.connection.shell = shell;
        ui.state.main_hub_tab = tab;
        ui.state.connection.home_affiliation = aff.clone();
        ui.state.canvas_w = width;
        ui.rebuild();

        assert!(!page_label_contains(&ui, "Friends coming soon"));
        assert!(!page_label_contains(&ui, "Friend list coming soon"));
        assert!(!page_label_contains(&ui, "Popular catalog"));
        assert!(page_label_contains(&ui, "FRICK Lab A (ラボ)"));
        assert!(page_label_contains(&ui, "@alice@a.example"));
    }
}
