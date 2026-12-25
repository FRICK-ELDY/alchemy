//! Home / MainHub lazy catalog thumbnail rendering, Join resilience, and isolation tests (s-992).
//!
//! Covers:
//! - Cards with no thumbnail, in-flight (delayed), corrupt/failed, or rejected external URLs
//!   all remain selectable and joinable without blocking `MainHubJoin`.
//! - Ready thumbnails emit `DrawMeta.thumbnail_uv` -> `UiPrimKind::ImageQuad` (flags = 1)
//!   strictly for the matching `(room_id, thumbnail_uri)` card.
//! - Scrolling across rows and clearing on logout / operator switch never leaks a thumbnail UV
//!   onto another card or another account.

use super::*;
use crate::api::assets_fetch::{ThumbnailFetchError, THUMBNAIL_TILE_RGBA_BYTES};
use crate::prefs::operator::GatewayLocale;
use crate::spatial_lens::prim::{unpack_kind, UiPrimKind};
use crate::system_ui::catalog_thumbnails::{
    CatalogThumbnailCache, ThumbnailFetchOutcome, ThumbnailKey,
};

const HASH_1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const HASH_2: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const HASH_3: &str = "3333333333333333333333333333333333333333333333333333333333333333";

fn hub_ui() -> SystemUi {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.locale = GatewayLocale::Ja;
    ui.state.tab = DashTab::Home;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.main_hub_tab = MainHubTab::Participation;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.room.worlds_catalog_state = WorldsCatalogState::Ready;
    ui.state.canvas_w = 1280.0;
    ui.state.canvas_h = 720.0;
    ui
}

fn require_hit(ui: &SystemUi, id: WidgetId) -> Rect {
    match page_hit_rect(ui, id) {
        Some(r) => r,
        None => panic!("expected hit rect for {id:?}"),
    }
}

#[test]
fn s992_missing_delayed_corrupt_and_rejected_thumbnails_never_block_join() {
    let mut ui = hub_ui();
    let uri_delayed = format!("alch:///blob/{HASH_1}");
    let uri_corrupt = format!("alch:///blob/{HASH_2}");
    ui.state.room.worlds_rooms = vec![
        // Row 0: no thumbnail at all
        WorldsCatalogRow::new("no-thumb", "public", "joinable", "host-a")
            .with_preview(Some("Plain World"), None),
        // Row 1: delayed (in-flight, never completes yet)
        WorldsCatalogRow::new("delayed-thumb", "public", "joinable", "host-b")
            .with_preview(Some("Delayed World"), None)
            .with_thumbnail_uri(Some(&uri_delayed)),
        // Row 2: corrupt / failed decode
        WorldsCatalogRow::new("corrupt-thumb", "public", "joinable", "host-c")
            .with_preview(Some("Corrupt World"), None)
            .with_thumbnail_uri(Some(&uri_corrupt)),
        // Row 3: external URL rejected fail-closed
        WorldsCatalogRow::new("external-thumb", "public", "joinable", "host-d")
            .with_preview(Some("External World"), None)
            .with_thumbnail_uri(Some("https://evil.example.org/thumb.png")),
    ];

    let mut cache = CatalogThumbnailCache::new();
    let mut spawned = Vec::new();
    cache.sync_visible_rows_with(
        &ui.state.room.worlds_rooms,
        "https://assets.example.com",
        Some("tok"),
        true,
        |ep, key, _, _| {
            spawned.push((ep, key));
            true
        },
    );
    // Only the two permitted alch:// rows spawned; external URL was rejected with zero HTTP.
    assert_eq!(spawned.len(), 2);

    // Row 2 fails with corrupt PNG decode; Row 1 stays in-flight (delayed).
    let (ep_corrupt, key_corrupt) = spawned
        .iter()
        .find(|(_, k)| k.room_id == "corrupt-thumb")
        .cloned()
        .unwrap_or_else(|| panic!("expected corrupt-thumb fetch"));
    assert!(!cache.apply_outcome(ThumbnailFetchOutcome {
        scope_epoch: ep_corrupt,
        key: key_corrupt,
        result: Err(ThumbnailFetchError::Decode("corrupt png".into())),
    }));

    let _ = cache.apply_to_dash_state(&mut ui.state.room);
    ui.rebuild();

    // Every single row remains selectable and Joinable regardless of thumbnail state.
    let row_widgets = [
        (WidgetId::MainPublicRow0, "no-thumb"),
        (WidgetId::MainPublicRow1, "delayed-thumb"),
        (WidgetId::MainPublicRow2, "corrupt-thumb"),
        (WidgetId::MainPublicRow3, "external-thumb"),
    ];
    for (widget, expected_room) in row_widgets {
        let row_rect = require_hit(&ui, widget);
        assert_eq!(
            ui.on_click(row_rect.x + 8.0, row_rect.y + 8.0),
            UiAction::None
        );
        assert_eq!(
            ui.state.room.worlds_selected.as_deref(),
            Some(expected_room)
        );
        let join_rect = require_hit(&ui, WidgetId::MainHubJoin);
        assert_eq!(
            ui.on_click(join_rect.x + 8.0, join_rect.y + 8.0),
            UiAction::WorldsJoinGuest,
            "Join must work for {expected_room}"
        );
    }
}

#[test]
fn s992_ready_thumbnail_packs_image_quad_and_does_not_bleed_on_scroll_or_clear() {
    let mut ui = hub_ui();
    let uri_ready = format!("alch:///blob/{HASH_3}");
    ui.state.room.worlds_rooms = vec![
        WorldsCatalogRow::new("room-thumb", "public", "joinable", "host-a")
            .with_preview(Some("Thumb World"), Some("Has thumbnail"))
            .with_thumbnail_uri(Some(&uri_ready)),
        WorldsCatalogRow::new("room-plain-1", "public", "joinable", "host-b"),
        WorldsCatalogRow::new("room-plain-2", "public", "joinable", "host-c"),
        WorldsCatalogRow::new("room-plain-3", "public", "joinable", "host-d"),
        WorldsCatalogRow::new("room-plain-4", "public", "joinable", "host-e"),
        WorldsCatalogRow::new("room-plain-5", "public", "joinable", "host-f"),
        WorldsCatalogRow::new("room-plain-6", "public", "joinable", "host-g"),
        WorldsCatalogRow::new("room-plain-7", "public", "joinable", "host-h"),
        WorldsCatalogRow::new("room-plain-8", "public", "joinable", "host-i"),
    ];

    let mut cache = CatalogThumbnailCache::new();
    let mut ep = 0u64;
    cache.sync_visible_rows_with(
        &ui.state.room.worlds_rooms[..1],
        "https://assets.example.com",
        Some("tok"),
        true,
        |e, _, _, _| {
            ep = e;
            true
        },
    );
    assert!(cache.apply_outcome(ThumbnailFetchOutcome {
        scope_epoch: ep,
        key: ThumbnailKey::new("room-thumb", &uri_ready),
        result: Ok(vec![200u8; THUMBNAIL_TILE_RGBA_BYTES]),
    }));
    assert!(cache.apply_to_dash_state(&mut ui.state.room));
    ui.rebuild();

    // Verify DrawMeta has exactly 1 thumbnail_uv and packs to ImageQuad with flags == 1.
    let overlay = match ui.page_overlay() {
        Some(o) => o,
        None => panic!("expected page overlay"),
    };
    let thumb_metas: Vec<_> = overlay
        .meta
        .iter()
        .filter(|m| m.thumbnail_uv.is_some())
        .collect();
    assert_eq!(thumb_metas.len(), 1);

    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    crate::system_ui::paint::pack_slices_to_gpu(
        &overlay.paint.prims,
        &overlay.meta,
        1280.0,
        720.0,
        0,
        &mut gpu,
        &mut spans,
        None,
    );
    let thumb_quads: Vec<_> = gpu
        .iter()
        .filter(|p| {
            unpack_kind(p.panel_and_kind) == UiPrimKind::ImageQuad
                && ((p.panel_and_kind >> 24) & 0xff) == 1
        })
        .collect();
    assert_eq!(thumb_quads.len(), 1);

    // Scroll past row 0 -> room-thumb is off-screen, so zero thumbnail quads are rendered
    // (never bleeds onto room-plain-1 which now occupies slot 0).
    ui.state.room.worlds_catalog_scroll = 1;
    ui.rebuild();
    let scrolled_overlay = match ui.page_overlay() {
        Some(o) => o,
        None => panic!("expected scrolled page overlay"),
    };
    assert_eq!(
        scrolled_overlay
            .meta
            .iter()
            .filter(|m| m.thumbnail_uv.is_some())
            .count(),
        0
    );

    // Logout / operator switch clears both cache and projected UVs.
    cache.clear_for_boundary_change();
    ui.state.room.worlds_catalog_scroll = 0;
    assert!(cache.apply_to_dash_state(&mut ui.state.room));
    assert!(ui.state.room.worlds_thumbnail_uvs.is_empty());
    ui.rebuild();
    let cleared_overlay = match ui.page_overlay() {
        Some(o) => o,
        None => panic!("expected cleared page overlay"),
    };
    assert_eq!(
        cleared_overlay
            .meta
            .iter()
            .filter(|m| m.thumbnail_uv.is_some())
            .count(),
        0
    );
}

#[test]
fn s992_main_hub_catalog_visible_respects_modals_and_session_state() {
    let mut ui = hub_ui();
    assert!(ui.main_hub_catalog_visible());

    // Closed Dash -> not visible.
    ui.state.open = false;
    assert!(!ui.main_hub_catalog_visible());
    ui.state.open = true;

    // Covered by GatewayPrefs modal -> not visible.
    ui.state.gateway_prefs_open = true;
    assert!(!ui.main_hub_catalog_visible());
    ui.state.gateway_prefs_open = false;

    // Covered by SessionEnter modal -> not visible.
    ui.state.room.session_enter_active = true;
    assert!(!ui.main_hub_catalog_visible());
    ui.state.room.session_enter_active = false;

    // Already in a session -> MainHub is not the active page overlay.
    ui.state.room.worlds_in_room = true;
    assert!(!ui.main_hub_catalog_visible());
}
