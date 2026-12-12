//! Create-world panel and content-rating picker (x0148).

use super::*;

/// x0148: signed-in Home create panel at `w × h`.
fn create_panel_ui(tier: AgeTier, w: f32, h: f32) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.home_create_open = true;
    ui.state.canvas_w = w;
    ui.state.canvas_h = h;
    ui.state.apply_viewer_age_tier(tier);
    ui.rebuild();
    ui
}

const RATING_WIDGETS: [WidgetId; 3] = [
    WidgetId::HomeRatingAllAges,
    WidgetId::HomeRatingAdultSocial,
    WidgetId::HomeRatingNsfw,
];

#[test]
fn x0148_minor_create_panel_has_no_rating_picker() {
    for (w, h) in [(960.0, 540.0), (1280.0, 720.0)] {
        let ui = create_panel_ui(AgeTier::Minor, w, h);
        for id in RATING_WIDGETS {
            assert!(
                !page_has_hit(&ui, id),
                "minor must not see {id:?} at {w}x{h}"
            );
        }
    }
}

#[test]
fn x0148_adult_create_panel_picks_rating_and_keeps_access_grid() {
    for (w, h) in [(960.0, 540.0), (1280.0, 720.0)] {
        let mut ui = create_panel_ui(AgeTier::Adult, w, h);
        for id in RATING_WIDGETS {
            assert!(page_has_hit(&ui, id), "adult must see {id:?} at {w}x{h}");
        }
        assert!(
            page_has_hit(&ui, WidgetId::HomeAccessPublic),
            "access grid must stay reachable at {w}x{h}"
        );
        assert_eq!(ui.state.room.home_content_rating, ContentRating::AllAges);
        let nsfw = page_hit_rect(&ui, WidgetId::HomeRatingNsfw).expect("nsfw");
        let _ = ui.on_click(nsfw.x + 1.0, nsfw.y + 1.0);
        assert_eq!(ui.state.room.home_content_rating, ContentRating::Nsfw);
        let all = page_hit_rect(&ui, WidgetId::HomeRatingAllAges).expect("all ages");
        let _ = ui.on_click(all.x + 1.0, all.y + 1.0);
        assert_eq!(ui.state.room.home_content_rating, ContentRating::AllAges);
    }
}

#[test]
fn x0148_viewer_age_tier_downgrade_clamps_adult_selection() {
    let mut ui = create_panel_ui(AgeTier::Adult, 1280.0, 720.0);
    ui.state.room.home_content_rating = ContentRating::AdultSocial;
    // Account switch / re-login as a minor must not keep an adult band selected.
    ui.state.apply_viewer_age_tier(AgeTier::Minor);
    assert_eq!(ui.state.room.home_content_rating, ContentRating::AllAges);
    ui.rebuild();
    for id in RATING_WIDGETS {
        assert!(!page_has_hit(&ui, id));
    }
}

#[test]
fn x0148_desktop_never_adopts_peer_tier_or_adult_rating() {
    // XR (no token) pushes a form claiming Adult + Nsfw.
    let mut xr = DashState {
        room: RoomSession {
            home_session_actions_enabled: false,
            ..Default::default()
        },
        ..DashState::default()
    };
    xr.room.viewer_age_tier = AgeTier::Adult;
    xr.room.home_content_rating = ContentRating::Nsfw;
    let forged = SharedDashLogic::from_state(&xr);

    // Desktop holds a minor token.
    let mut desktop = DashState::default();
    assert!(desktop.room.home_session_actions_enabled);
    desktop.connection.home_logged_in_as = Some("alice".into());
    desktop.apply_viewer_age_tier(AgeTier::Minor);
    forged.apply_form_to(&mut desktop);
    assert_eq!(desktop.room.viewer_age_tier, AgeTier::Minor);
    assert_eq!(desktop.room.home_content_rating, ContentRating::AllAges);
    assert!(!desktop.content_rating_picker_visible());
}

#[test]
fn x0148_xr_latches_desktop_tier_and_only_desktop_writes_it() {
    let mut desktop = DashState::default();
    desktop.apply_viewer_age_tier(AgeTier::Adult);
    let mut store = SharedDashLogic::from_state(&desktop);
    assert_eq!(store.viewer_age_tier, AgeTier::Adult);

    // XR latches Desktop's tier from the store.
    let mut xr = DashState {
        room: RoomSession {
            home_session_actions_enabled: false,
            ..Default::default()
        },
        ..DashState::default()
    };
    assert!(store.apply_form_to(&mut xr));
    assert_eq!(xr.room.viewer_age_tier, AgeTier::Adult);
    // XR's own push must not overwrite the store tier (nor count as a diff).
    xr.room.viewer_age_tier = AgeTier::Minor;
    assert!(store.form_eq(&xr));
    store.write_form_from(&xr);
    assert_eq!(store.viewer_age_tier, AgeTier::Adult);
}

#[test]
fn x0148_create_panel_picker_fits_inside_panel() {
    for (w, h) in [(960.0, 540.0), (1280.0, 720.0)] {
        let ui = create_panel_ui(AgeTier::Adult, w, h);
        // Start button is anchored 8 px above the create body's bottom edge.
        let start = page_hit_rect(&ui, WidgetId::HomeStartSession).expect("start");
        let panel_bottom = start.y + start.h + 8.0;
        let all = page_hit_rect(&ui, WidgetId::HomeRatingAllAges).expect("all ages");
        let social = page_hit_rect(&ui, WidgetId::HomeRatingAdultSocial).expect("social");
        let nsfw = page_hit_rect(&ui, WidgetId::HomeRatingNsfw).expect("nsfw");
        for r in [all, social, nsfw] {
            assert!(
                r.y + r.h <= panel_bottom + 0.5,
                "rating row clipped at {w}x{h}: bottom {} > panel {}",
                r.y + r.h,
                panel_bottom
            );
            // "(*) Adult social" at 0.9 needs roughly 110 px.
            assert!(r.w >= 100.0, "rating button too narrow at {w}x{h}: {}", r.w);
        }
        assert!(all.x + all.w <= social.x && social.x + social.w <= nsfw.x);
    }
}

#[test]
fn x0148_picker_requires_signed_in_adult() {
    let mut state = DashState::default();
    state.room.viewer_age_tier = AgeTier::Adult;
    state.connection.home_logged_in_as = None;
    assert!(!state.content_rating_picker_visible());
    state.connection.home_logged_in_as = Some("alice".into());
    assert!(state.content_rating_picker_visible());
    state.apply_viewer_age_tier(AgeTier::Minor);
    assert!(!state.content_rating_picker_visible());
}
