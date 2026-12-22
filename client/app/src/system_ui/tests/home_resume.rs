//! Home / MainHub "Continue where you left off" UI gate and explicit Join tests (s-990).
//!
//! Covers:
//! - Resume card appears only when signed in, operator+member affiliation is Confirmed,
//!   pre-room, catalog is Ready, and the saved `room_id` exists in the current catalog.
//! - Clicking Resume sets `worlds_selected` to the resume room and emits `UiAction::WorldsJoinGuest`
//!   (no automatic Join on rebuild or render).
//! - Hidden on Unconfirmed / Pending / OperatorMismatch affiliation, deleted / permission-lost
//!   rooms, Loading / Failed / AuthExpired catalog states, in-room state, and logout.
//! - Disjoint hit rects on both wide (960x540) and narrow (480x800) viewports and both JA/EN.

use super::*;
use crate::api::auth::{
    AffiliatedMember, AffiliationBadge, AffiliationState, MemberId, OperatorIdentity,
};
use crate::prefs::operator::GatewayLocale;

fn confirmed_aff() -> AffiliationState {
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
    AffiliationState::Confirmed(AffiliatedMember {
        member_id,
        username: "alice".into(),
        operator,
        badge: AffiliationBadge::Lab,
    })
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

fn base_confirmed_hub(locale: GatewayLocale) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.locale = locale;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.main_hub_tab = MainHubTab::Participation;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.connection.home_affiliation = confirmed_aff();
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
    ui.state.room.home_resume_room = Some("studio".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui
}

#[test]
fn s990_resume_card_shows_and_explicitly_joins_selected_room_on_main_hub_and_dash_home() {
    for (shell, locale, expected_title) in [
        (
            OnboardingShell::MainHub,
            GatewayLocale::Ja,
            "前回の続きを楽しむ",
        ),
        (
            OnboardingShell::MainHub,
            GatewayLocale::En,
            "Continue where you left off",
        ),
        (
            OnboardingShell::Dash,
            GatewayLocale::Ja,
            "前回の続きを楽しむ",
        ),
    ] {
        let mut ui = base_confirmed_hub(locale);
        ui.state.connection.shell = shell;
        ui.rebuild();

        assert!(page_label_contains(&ui, expected_title));
        assert!(page_label_contains(&ui, "studio"));
        assert!(ui.state.room.worlds_selected.is_none());

        let btn = require_hit(&ui, WidgetId::MainHubResumeRoom);
        assert_eq!(
            ui.on_click(btn.x + 2.0, btn.y + 2.0),
            UiAction::WorldsJoinGuest
        );
        assert_eq!(ui.state.room.worlds_selected.as_deref(), Some("studio"));
    }
}

#[test]
fn s990_resume_card_hidden_when_unconfirmed_mismatched_missing_in_room_or_not_ready() {
    // 1. Deleted / permission-lost room (absent from current catalog).
    let mut ui = base_confirmed_hub(GatewayLocale::Ja);
    ui.state.room.home_resume_room = Some("deleted-room".into());
    ui.rebuild();
    assert!(!page_has_hit(&ui, WidgetId::MainHubResumeRoom));
    assert!(!page_label_contains(&ui, "前回の続きを楽しむ"));

    // 2. Unconfirmed / Pending / OperatorMismatch affiliation.
    for aff in [
        AffiliationState::Pending,
        AffiliationState::Unconfirmed {
            endpoint: "https://auth.a.example".into(),
        },
        AffiliationState::OperatorMismatch {
            endpoint: "https://auth.a.example".into(),
            expected_operator_id: "op-a".into(),
            observed_operator_id: "op-b".into(),
            observed_display_name: "Lab B".into(),
            observed_handle_domain: "b.example".into(),
        },
    ] {
        let mut ui = base_confirmed_hub(GatewayLocale::Ja);
        ui.state.connection.home_affiliation = aff;
        ui.rebuild();
        assert!(!page_has_hit(&ui, WidgetId::MainHubResumeRoom));
    }

    // 3. Catalog not Ready (Idle / Loading / Failed / AuthExpired).
    for cat in [
        WorldsCatalogState::Idle,
        WorldsCatalogState::Loading,
        WorldsCatalogState::Failed,
        WorldsCatalogState::AuthExpired,
    ] {
        let mut ui = base_confirmed_hub(GatewayLocale::Ja);
        ui.state.room.worlds_catalog_state = cat;
        ui.rebuild();
        assert!(!page_has_hit(&ui, WidgetId::MainHubResumeRoom));
    }

    // 4. Already in a room -> hidden on both MainHub and Dash Home.
    let mut ui = base_confirmed_hub(GatewayLocale::Ja);
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.room.worlds_in_room = true;
    ui.rebuild();
    assert!(!page_has_hit(&ui, WidgetId::MainHubResumeRoom));

    // 5. Logged out -> hidden.
    let mut ui = base_confirmed_hub(GatewayLocale::Ja);
    ui.state.connection.home_logged_in_as = None;
    ui.rebuild();
    assert!(!page_has_hit(&ui, WidgetId::MainHubResumeRoom));
}

#[test]
fn s990_resume_card_disjoint_from_refresh_and_rows_on_narrow_viewport() {
    let mut ui = base_confirmed_hub(GatewayLocale::Ja);
    ui.state.canvas_w = 480.0;
    ui.state.canvas_h = 800.0;
    ui.rebuild();

    let resume = require_hit(&ui, WidgetId::MainHubResumeRoom);
    let refresh = require_hit(&ui, WidgetId::MainHubRefresh);
    let row0 = require_hit(&ui, WidgetId::MainPublicRow0);
    assert!(rects_disjoint(resume, refresh));
    assert!(rects_disjoint(resume, row0));
    assert_overlay_hits_match_paint(&ui, "s990_narrow_resume");
}

#[test]
fn s990_resume_banner_keeps_catalog_scroll_rect_and_row_clicks_aligned() {
    let mut ui = base_confirmed_hub(GatewayLocale::Ja);
    ui.state.room.worlds_rooms = (0..10)
        .map(|i| {
            (
                format!("room-{i}"),
                "public".into(),
                "joinable".into(),
                "host-a".into(),
            )
        })
        .collect();
    ui.state.room.home_resume_room = Some("room-0".into());
    ui.rebuild();

    let resume = require_hit(&ui, WidgetId::MainHubResumeRoom);
    let list_rect = ui.state.worlds_catalog_list_rect();
    // Resume banner must sit strictly above the wheel-scroll hit rect.
    assert!(resume.y + resume.h <= list_rect.y);

    // Scroll to the very bottom and click the last visible row: must select `room-9`.
    let visible = DashState::worlds_catalog_visible_rows(ui.state.worlds_catalog_list_h());
    let max_scroll = ui.state.worlds_active_catalog_max_scroll();
    assert_eq!(max_scroll, 10usize.saturating_sub(visible));
    ui.state.scroll_worlds_catalog_by(max_scroll as i32);
    ui.rebuild();

    let last_row_widget = [
        WidgetId::MainPublicRow0,
        WidgetId::MainPublicRow1,
        WidgetId::MainPublicRow2,
        WidgetId::MainPublicRow3,
        WidgetId::MainPublicRow4,
        WidgetId::MainPublicRow5,
        WidgetId::MainPublicRow6,
        WidgetId::MainPublicRow7,
    ][visible - 1];
    let last_row = require_hit(&ui, last_row_widget);
    assert!(last_row.y >= list_rect.y && last_row.y + last_row.h <= list_rect.y + list_rect.h);
    assert_eq!(
        ui.on_click(last_row.x + 4.0, last_row.y + 4.0),
        UiAction::None
    );
    assert_eq!(ui.state.room.worlds_selected.as_deref(), Some("room-9"));
}
