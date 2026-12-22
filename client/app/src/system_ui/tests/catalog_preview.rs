//! Home / MainHub catalog preview display, fallback, sanitization, and layout tests (s-991).
//!
//! Covers:
//! - Displaying optional `display_name` and `description` on Participation and Organizing rows.
//! - Safe fallback to `"{room_id} - {visibility}"` when preview fields are absent (older servers)
//!   or blank / control-only.
//! - Sanitization of control / BiDi characters and truncation of very long ASCII / CJK strings
//!   without overlapping or overflowing row / button bounds across narrow and wide viewports.
//! - Home resume card preferring `display_name (room_id)` when available while keeping `room_id`.
//! - XR `WorldsMirror` preserving preview metadata across Desktop → XR sync.

use super::*;
use crate::api::auth::{
    AffiliatedMember, AffiliationBadge, AffiliationState, MemberId, OperatorIdentity,
};
use crate::prefs::operator::GatewayLocale;
use crate::scene::SharedState;

fn hub_ui(width: f32, height: f32) -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.locale = GatewayLocale::Ja;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.main_hub_tab = MainHubTab::Participation;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.state.canvas_w = width;
    ui.state.canvas_h = height;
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
fn s991_public_catalog_renders_preview_and_falls_back_for_legacy_rows() {
    let mut ui = hub_ui(1280.0, 720.0);
    ui.state.room.worlds_rooms = vec![
        WorldsCatalogRow::new("plaza-01", "public", "joinable", "host-a").with_preview(
            Some("Starlight Plaza"),
            Some("Evening hangout with procedural lanterns"),
        ),
        // Older server omitting display_name / description.
        WorldsCatalogRow::new("legacy-99", "public", "joinable", "host-b"),
        // Display name present, description absent -> ID subtitle fallback.
        WorldsCatalogRow::new("studio-07", "friends", "owner", "alice")
            .with_preview(Some("Workshop Studio"), None),
    ];
    ui.rebuild();

    assert!(page_label_contains(&ui, "Starlight Plaza - public"));
    assert!(page_label_contains(
        &ui,
        "Evening hangout with procedural lanterns"
    ));
    assert!(page_label_contains(&ui, "legacy-99 - public"));
    assert!(page_label_contains(&ui, "Workshop Studio - friends"));
    assert!(page_label_contains(&ui, "ID: studio-07"));

    // Selection still tracks stable room_id even when display_name is rendered.
    let row0 = require_hit(&ui, WidgetId::MainPublicRow0);
    assert_eq!(ui.on_click(row0.x + 4.0, row0.y + 4.0), UiAction::None);
    assert_eq!(ui.state.room.worlds_selected.as_deref(), Some("plaza-01"));
    assert!(page_has_hit(&ui, WidgetId::MainHubJoin));
}

#[test]
fn s991_control_chars_and_long_text_stay_sanitized_and_disjoint_across_viewports() {
    let long_name = "星降る夜の庭園ワールド".repeat(12);
    let long_desc =
        "非常に長い説明文が続きます。レイアウトを崩さずに省略される必要があります。".repeat(8);

    for (w, h) in [(480.0, 800.0), (960.0, 540.0), (1920.0, 1080.0)] {
        let mut ui = hub_ui(w, h);
        ui.state.room.worlds_rooms = vec![
            // Raw unsanitized struct injection (defense-in-depth at render time).
            WorldsCatalogRow {
                room_id: "ctrl-room".into(),
                visibility: "public".into(),
                role_hint: "joinable".into(),
                owner_sub: "host-a".into(),
                display_name: Some("Dawn\r\n\t\0\u{202E}Garden".into()),
                description: Some("First\nSecond\u{001B}[31m\tThird".into()),
                thumbnail_uri: None,
            },
            // Control-only display_name must fall back to room_id.
            WorldsCatalogRow {
                room_id: "blank-ctrl".into(),
                visibility: "public".into(),
                role_hint: "joinable".into(),
                owner_sub: "host-b".into(),
                display_name: Some("\r\n\t\0\u{202E}   ".into()),
                description: Some("   \0\n ".into()),
                thumbnail_uri: None,
            },
            WorldsCatalogRow::new("long-room", "public", "joinable", "host-c")
                .with_preview(Some(&long_name), Some(&long_desc)),
        ];
        ui.rebuild();

        assert!(page_label_contains(&ui, "Dawn Garden - public"));
        assert!(page_label_contains(&ui, "blank-ctrl - public"));

        let Some(overlay) = ui.page_overlay() else {
            panic!("expected page overlay for {w}x{h}");
        };
        for m in &overlay.meta {
            if let Some(label) = m.label.as_ref() {
                assert!(
                    !label
                        .text
                        .as_str()
                        .chars()
                        .any(|c| c.is_control() || c == '\u{202E}'),
                    "rendered label must not contain control/BiDi chars: {:?}",
                    label.text
                );
            }
        }

        let r0 = require_hit(&ui, WidgetId::MainPublicRow0);
        let r1 = require_hit(&ui, WidgetId::MainPublicRow1);
        assert!(
            rects_disjoint(r0, r1),
            "row0 & row1 must not overlap at {w}x{h}"
        );
        if let Some(r2) = page_hit_rect(&ui, WidgetId::MainPublicRow2) {
            assert!(
                rects_disjoint(r1, r2),
                "row1 & row2 must not overlap at {w}x{h}"
            );
        }
        assert_overlay_hits_match_paint(&ui, "s991_preview_layout");
    }
}

#[test]
fn s991_organizing_and_resume_card_and_xr_mirror_preserve_preview() {
    let mut ui = hub_ui(1280.0, 720.0);
    ui.state.server_operator = true;
    ui.state.main_hub_tab = MainHubTab::Organizing;
    ui.state.room.worlds_rooms =
        vec![
            WorldsCatalogRow::new("my-garden", "private", "owner", "alice")
                .with_preview(Some("Alice's Atelier"), Some("Private prototype space")),
        ];
    ui.rebuild();

    assert!(page_label_contains(&ui, "Alice's Atelier - private"));
    assert!(page_label_contains(&ui, "Private prototype space"));

    // Verified resume card surfaces display_name alongside room_id.
    let Some(operator) = OperatorIdentity::new(
        "11111111-1111-4111-8111-111111111111",
        "FRICK Lab",
        "lab.example",
    ) else {
        panic!("valid operator");
    };
    let Some(member_id) = MemberId::new(
        "11111111-1111-4111-8111-111111111111",
        "44444444-4444-4444-8444-444444444444",
    ) else {
        panic!("valid member_id");
    };
    ui.state.connection.home_affiliation = AffiliationState::Confirmed(AffiliatedMember {
        member_id,
        username: "alice".into(),
        operator,
        badge: AffiliationBadge::Lab,
    });
    ui.state.main_hub_tab = MainHubTab::Participation;
    ui.state.room.home_resume_room = Some("my-garden".into());
    ui.rebuild();

    assert!(page_label_contains(&ui, "Alice's Atelier (my-garden)"));

    // XR WorldsMirror round-trips display_name and description without loss.
    let shared = SharedState::new_for_test();
    shared.publish_worlds_mirror(
        ui.state.room.worlds_rooms.clone(),
        "1 visible room(s)".into(),
        WorldsCatalogState::Ready,
        Some("my-garden".into()),
    );
    let mut xr = SystemUi::new();
    assert!(xr.pull_worlds_mirror(&shared));
    assert_eq!(xr.state.room.worlds_rooms.len(), 1);
    assert_eq!(
        xr.state.room.worlds_rooms[0].display_name.as_deref(),
        Some("Alice's Atelier")
    );
    assert_eq!(
        xr.state.room.worlds_rooms[0].description.as_deref(),
        Some("Private prototype space")
    );
}
