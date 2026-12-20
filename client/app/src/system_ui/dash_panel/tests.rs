use super::*;
use crate::system_ui::layout::{Color, LayoutTree, Rect, WidgetId};
use crate::system_ui::paint::{adapt_layout_tree, AdaptedHit, AdaptedLayout, DrawMeta};
use alchemy_ui_core::{NodeKey, PaintKind, PaintPrim, PrimRange};
use alchemy_ui_text::{FLAG_TIER2, FLAG_TIER2_DASH};
use glam::{Mat4, Quat, Vec3};

fn chrome_rect(rect: Rect, color: Color) -> AdaptedLayout {
    let mut tree = LayoutTree::default();
    tree.push_rect(rect, color);
    let mut chrome = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut chrome);
    chrome
}

fn test_key(chrome_epoch: u64, w: f32, h: f32, width_m: f32, height_m: f32) -> DashPackKey {
    DashPackKey {
        chrome_epoch,
        page_epoch: 0,
        canvas_w: w,
        canvas_h: h,
        width_m,
        height_m,
    }
}

#[test]
fn pack_dash_emits_header_and_prims() {
    let chrome = chrome_rect(
        Rect::new(0.0, 0.0, 100.0, 50.0),
        Color::rgba(0.1, 0.1, 0.1, 0.9),
    );
    let mut pack = DashPanelPack::default();
    let skipped = pack.pack_dash(
        &chrome,
        960.0,
        540.0,
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        None,
        0,
        0,
        test_key(1, 960.0, 540.0, QUAD_WIDTH, QUAD_HEIGHT),
    );
    assert!(!skipped);
    let h = pack.header.expect("header");
    assert_eq!(h.prim_count, 1);
    assert_eq!(h.dimensions[2], QUAD_WIDTH);
    assert_eq!(h.dimensions[3], QUAD_HEIGHT);
    assert_eq!(pack.prims.len(), 1);
}

#[test]
fn pack_dash_meters_uses_desktop_size() {
    let chrome = chrome_rect(
        Rect::new(0.0, 0.0, 10.0, 10.0),
        Color::rgba(1.0, 1.0, 1.0, 1.0),
    );
    let mut pack = DashPanelPack::default();
    pack.pack_dash_meters(
        &chrome,
        960.0,
        540.0,
        Vec3::ZERO,
        Quat::IDENTITY,
        DESKTOP_QUAD_WIDTH,
        DESKTOP_QUAD_HEIGHT,
        DESKTOP_QUAD_DISTANCE,
        None,
        None,
        0,
        0,
        test_key(1, 960.0, 540.0, DESKTOP_QUAD_WIDTH, DESKTOP_QUAD_HEIGHT),
    );
    let h = pack.header.expect("header");
    assert_eq!(h.dimensions[2], DESKTOP_QUAD_WIDTH);
    assert_eq!(h.dimensions[3], DESKTOP_QUAD_HEIGHT);
    let t = h.world_matrix[3];
    assert!(
        (t[2] + DESKTOP_QUAD_DISTANCE).abs() < 1e-4,
        "center z={:?}",
        t
    );
}

#[test]
fn pack_dash_screen_is_identity_pose() {
    let mut tree = LayoutTree::default();
    tree.push_rect(
        Rect::new(10.4, 20.6, 30.2, 40.8),
        Color::rgba(1.0, 1.0, 1.0, 1.0),
    );
    tree.register_hit(WidgetId::TabHome, Rect::new(10.4, 20.6, 30.2, 40.8));
    let mut chrome = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut chrome);
    let mut pack = DashPanelPack::default();
    pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        test_key(1, 960.0, 540.0, 960.0, 540.0),
    );
    let h = pack.header.expect("header");
    assert_eq!(h.world_matrix, Mat4::IDENTITY.to_cols_array_2d());
    assert_eq!(h.dimensions, [960.0, 540.0, 960.0, 540.0]);
    let r = pack.prims[0].rect;
    assert_eq!(r[0], r[0].round());
    assert_eq!(r[1], r[1].round());
    assert_eq!(r[2], r[2].round());
    assert_eq!(r[3], r[3].round());
    let hit = chrome.hits[0].rect;
    assert_eq!(hit[0], hit[0].round());
    assert_eq!(hit[1], hit[1].round());
    assert_eq!(hit[2], hit[2].round());
    assert_eq!(hit[3], hit[3].round());
    assert_eq!(chrome.hits[0].widget, WidgetId::TabHome);
}

#[test]
fn screen_fit_integer_scale_and_pointer() {
    let fit = desktop_dash_screen_fit(1920.0, 1080.0, 960.0, 540.0);
    assert!((fit.scale - 2.0).abs() < f32::EPSILON);
    assert!((fit.pw - 1920.0).abs() < f32::EPSILON);
    assert!((fit.ph - 1080.0).abs() < f32::EPSILON);
    let (px, py) =
        desktop_dash_pointer_from_cursor(960.0, 540.0, 1920.0, 1080.0, 960.0, 540.0).unwrap();
    assert!((px - 480.0).abs() < 1.0, "px={px}");
    assert!((py - 270.0).abs() < 1.0, "py={py}");
    assert!(desktop_dash_pointer_from_cursor(-1.0, 0.0, 1920.0, 1080.0, 960.0, 540.0).is_none());
}

#[test]
fn pack_dash_screen_appends_overlay_prims() {
    use crate::spatial_lens::glass::TEXT;
    use crate::system_ui::paint::LabelRun;

    let mut chrome = chrome_rect(
        Rect::new(0.0, 0.0, 100.0, 50.0),
        Color::rgba(0.1, 0.1, 0.1, 0.9),
    );
    let mut overlay = AdaptedLayout::default();
    // Fractional canvas rects — pack_dash_screen must snap paint+hit in place (x00fa).
    overlay.paint.prims.push(PaintPrim {
        key: NodeKey::new(0),
        kind: PaintKind::GlyphRun,
        rect: [10.4, 20.6, 30.2, 16.3],
        color: TEXT,
        radius_dp: 0.0,
        border_dp: 0.0,
        interactive_control: false,
        base_color: TEXT,
    });
    overlay.paint.extras.push(alchemy_ui_core::PaintExtra::None);
    overlay.paint.ranges.push(PrimRange {
        key: NodeKey::new(0),
        start: 0,
        count: 1,
    });
    overlay.meta.push(DrawMeta {
        label: Some(LabelRun {
            text: crate::system_ui::paint::LabelText::Static("OK"),
            scale: 1.0,
        }),
        ..Default::default()
    });
    overlay.hits.push(AdaptedHit {
        widget: WidgetId::TabSettings,
        rect: [10.4, 20.6, 30.2, 16.3],
    });

    let mut pack = DashPanelPack::default();
    pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        Some(&mut overlay),
        None::<&mut AdaptedLayout>,
        0,
        0,
        test_key(1, 960.0, 540.0, 960.0, 540.0),
    );
    assert!(pack.prims.len() >= 3, "base rect + two glyphs for OK");
    assert_eq!(pack.adapted.hits.len(), 1);
    // x0=10, y0=21, x1=round(40.6)=41 → w=31; y1=round(36.9)=37 → h=16
    assert_eq!(overlay.paint.prims[0].rect, [10.0, 21.0, 31.0, 16.0]);
    assert_eq!(overlay.hits[0].rect, [10.0, 21.0, 31.0, 16.0]);
    assert_eq!(pack.adapted.hits[0].rect, overlay.hits[0].rect);
}

#[test]
fn pack_dash_screen_appends_popup_after_page() {
    // Occlusion fix: chrome → page → popup so mic-mode menu sits above the center board.
    let mut chrome = chrome_rect(
        Rect::new(0.0, 0.0, 40.0, 20.0),
        Color::rgba(0.1, 0.1, 0.1, 0.9),
    );
    let mut page = chrome_rect(
        Rect::new(10.0, 30.0, 40.0, 20.0),
        Color::rgba(0.2, 0.2, 0.2, 0.9),
    );
    let mut popup = chrome_rect(
        Rect::new(20.0, 40.0, 40.0, 20.0),
        Color::rgba(0.3, 0.3, 0.3, 0.9),
    );
    let mut pack = DashPanelPack::default();
    pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        Some(&mut page),
        Some(&mut popup),
        0,
        0,
        test_key(9, 960.0, 540.0, 960.0, 540.0),
    );
    assert_eq!(pack.adapted.paint.prims.len(), 3);
    assert_eq!(pack.adapted.paint.prims[0].rect, [0.0, 0.0, 40.0, 20.0]);
    assert_eq!(pack.adapted.paint.prims[1].rect, [10.0, 30.0, 40.0, 20.0]);
    assert_eq!(pack.adapted.paint.prims[2].rect, [20.0, 40.0, 40.0, 20.0]);
}

#[test]
fn pack_dash_screen_skips_when_key_unchanged() {
    let mut chrome = chrome_rect(
        Rect::new(0.0, 0.0, 100.0, 50.0),
        Color::rgba(0.1, 0.1, 0.1, 0.9),
    );
    let key = test_key(3, 960.0, 540.0, 960.0, 540.0);
    let mut pack = DashPanelPack::default();
    assert!(!pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        key,
    ));
    let first = pack.prims.clone();
    assert!(!pack.last_dash_pack_skipped());

    // Simulate pack_board clobbering the scratch buffer.
    pack.clear();
    assert!(pack.prims.is_empty());

    assert!(pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        key,
    ));
    assert!(pack.last_dash_pack_skipped());
    assert_eq!(pack.prims, first);
}

#[test]
fn pack_dash_screen_reppacks_when_chrome_epoch_advances() {
    let mut chrome = chrome_rect(
        Rect::new(0.0, 0.0, 100.0, 50.0),
        Color::rgba(0.1, 0.1, 0.1, 0.9),
    );
    let mut pack = DashPanelPack::default();
    assert!(!pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        test_key(1, 960.0, 540.0, 960.0, 540.0),
    ));
    assert!(!pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        test_key(2, 960.0, 540.0, 960.0, 540.0),
    ));
    assert!(!pack.last_dash_pack_skipped());
}

#[test]
fn pack_dash_screen_restamps_panel_index_on_reuse() {
    let mut chrome = chrome_rect(
        Rect::new(0.0, 0.0, 100.0, 50.0),
        Color::rgba(0.1, 0.1, 0.1, 0.9),
    );
    let key = test_key(1, 960.0, 540.0, 960.0, 540.0);
    let mut pack = DashPanelPack::default();
    assert!(!pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        key,
    ));
    assert_eq!(pack.prims[0].panel_and_kind & 0xffff, 0);

    assert!(pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        2,
        10,
        key,
    ));
    assert!(pack.last_dash_pack_skipped());
    assert_eq!(pack.prims[0].panel_and_kind & 0xffff, 2);
    let h = pack.header.expect("header");
    assert_eq!(h.prim_start_index, 10);
    assert_eq!(h.prim_count, pack.prims.len() as u32);
}

#[test]
fn pack_dash_reuse_updates_world_matrix() {
    let chrome = chrome_rect(
        Rect::new(0.0, 0.0, 10.0, 10.0),
        Color::rgba(1.0, 1.0, 1.0, 1.0),
    );
    let key = test_key(1, 960.0, 540.0, QUAD_WIDTH, QUAD_HEIGHT);
    let mut pack = DashPanelPack::default();
    assert!(!pack.pack_dash(
        &chrome,
        960.0,
        540.0,
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        None,
        0,
        0,
        key,
    ));
    let first_z = pack.header.as_ref().unwrap().world_matrix[3][2];

    assert!(pack.pack_dash(
        &chrome,
        960.0,
        540.0,
        Vec3::new(0.0, 0.0, 1.0),
        Quat::IDENTITY,
        None,
        None,
        0,
        0,
        key,
    ));
    let second_z = pack.header.as_ref().unwrap().world_matrix[3][2];
    assert!((second_z - first_z - 1.0).abs() < 1e-4);
}

fn chrome_with_cjk_label() -> AdaptedLayout {
    use crate::spatial_lens::glass::TEXT;
    use crate::system_ui::paint::{DrawMeta, LabelRun, LabelText};

    let mut chrome = chrome_rect(
        Rect::new(0.0, 0.0, 100.0, 50.0),
        Color::rgba(0.1, 0.1, 0.1, 0.9),
    );
    chrome.paint.prims.push(PaintPrim {
        key: NodeKey::new(1),
        kind: PaintKind::GlyphRun,
        rect: [8.0, 8.0, 80.0, 16.0],
        color: TEXT,
        radius_dp: 0.0,
        border_dp: 0.0,
        interactive_control: false,
        base_color: TEXT,
    });
    chrome.paint.extras.push(alchemy_ui_core::PaintExtra::None);
    chrome.paint.ranges.push(PrimRange {
        key: NodeKey::new(1),
        start: 1,
        count: 1,
    });
    chrome.meta.push(DrawMeta {
        label: Some(LabelRun {
            text: LabelText::Static("日本語"),
            scale: 1.0,
        }),
        ..Default::default()
    });
    chrome
}

#[test]
fn cjk_dash_reuse_survives_boards_begin_frame() {
    let mut chrome = chrome_with_cjk_label();
    let key = test_key(1, 960.0, 540.0, 960.0, 540.0);
    let mut pack = DashPanelPack::default();
    pack.begin_dash_tier2_frame();
    assert!(!pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        key,
    ));
    let dash_prims = pack.prims.clone();
    assert!(dash_prims.iter().any(|p| {
        let flags = ((p.panel_and_kind >> 24) & 0xff) as u8;
        flags & FLAG_TIER2 != 0 && flags & FLAG_TIER2_DASH != 0
    }));

    // Boards pack opens its own pin epoch — must not force Dash re-pack.
    pack.begin_boards_tier2_frame();
    let board = chrome_rect(
        Rect::new(0.0, 0.0, 20.0, 20.0),
        Color::rgba(0.2, 0.2, 0.2, 1.0),
    );
    pack.pack_board(&board, 320.0, 180.0, 0.4, 0.2, Mat4::IDENTITY, 1, 0);

    assert!(pack.can_reuse_dash(key));
    assert!(pack.pack_dash_screen(
        &mut chrome,
        960.0,
        540.0,
        None::<&mut AdaptedLayout>,
        None::<&mut AdaptedLayout>,
        0,
        0,
        key,
    ));
    assert!(pack.last_dash_pack_skipped());
    assert_eq!(pack.prims, dash_prims);
}

#[test]
fn pack_board_glyphs_use_boards_atlas_flag() {
    use crate::spatial_lens::glass::TEXT;
    use crate::system_ui::paint::{DrawMeta, LabelRun, LabelText};

    let mut board = AdaptedLayout::default();
    board.paint.prims.push(PaintPrim {
        key: NodeKey::new(0),
        kind: PaintKind::GlyphRun,
        rect: [0.0, 0.0, 80.0, 16.0],
        color: TEXT,
        radius_dp: 0.0,
        border_dp: 0.0,
        interactive_control: false,
        base_color: TEXT,
    });
    board.paint.extras.push(alchemy_ui_core::PaintExtra::None);
    board.paint.ranges.push(PrimRange {
        key: NodeKey::new(0),
        start: 0,
        count: 1,
    });
    board.meta.push(DrawMeta {
        label: Some(LabelRun {
            text: LabelText::Static("候補"),
            scale: 1.0,
        }),
        ..Default::default()
    });

    let mut pack = DashPanelPack::default();
    pack.begin_boards_tier2_frame();
    pack.pack_board(&board, 320.0, 180.0, 0.4, 0.2, Mat4::IDENTITY, 0, 0);
    assert!(!pack.prims.is_empty());
    assert!(pack.prims.iter().all(|p| {
        let flags = ((p.panel_and_kind >> 24) & 0xff) as u8;
        flags & FLAG_TIER2 != 0 && flags & FLAG_TIER2_DASH == 0
    }));
}

#[test]
fn hud_layer_packs_independently_of_static_dash_cache() {
    let mut pack = DashPanelPack::default();
    let chrome = chrome_rect(
        Rect::new(0.0, 0.0, 960.0, 540.0),
        Color::rgba(0.1, 0.1, 0.1, 1.0),
    );
    let hud1 = chrome_rect(
        Rect::new(200.0, 10.0, 80.0, 20.0),
        Color::rgba(0.8, 0.8, 0.8, 1.0),
    );
    let hud2 = chrome_rect(
        Rect::new(200.0, 10.0, 90.0, 20.0),
        Color::rgba(0.9, 0.2, 0.2, 1.0),
    );

    let static_key = DashPackKey {
        chrome_epoch: 1,
        page_epoch: 1,
        canvas_w: 960.0,
        canvas_h: 540.0,
        width_m: QUAD_WIDTH,
        height_m: QUAD_HEIGHT,
    };
    let hud_key1 = DashHudKey {
        hud_epoch: 1,
        canvas_w: 960.0,
        canvas_h: 540.0,
        width_m: QUAD_WIDTH,
        height_m: QUAD_HEIGHT,
    };
    let hud_key2 = DashHudKey {
        hud_epoch: 2,
        ..hud_key1
    };

    let mut headers = Vec::new();
    let mut prims = Vec::new();
    pack.pack_dash_with_hud_into(
        &chrome,
        960.0,
        540.0,
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        None,
        Some(&hud1),
        0,
        0,
        static_key,
        hud_key1,
        &mut headers,
        &mut prims,
    );
    assert!(!pack.last_dash_pack_skipped());
    assert_eq!(headers.len(), 1);
    assert_eq!(prims.len(), 2, "1 static + 1 hud");
    assert!(pack.can_reuse_hud(hud_key1));

    // Bumping only hud_epoch must reuse static cache and replace only the tail HUD prim.
    let first_static = prims[0];
    headers.clear();
    prims.clear();
    pack.pack_dash_with_hud_into(
        &chrome,
        960.0,
        540.0,
        Vec3::ZERO,
        Quat::IDENTITY,
        None,
        None,
        Some(&hud2),
        0,
        0,
        static_key,
        hud_key2,
        &mut headers,
        &mut prims,
    );
    assert!(pack.last_dash_pack_skipped(), "static pack must be reused");
    assert_eq!(prims.len(), 2);
    assert_eq!(prims[0], first_static, "static prefix stays bit-identical");
    assert_ne!(prims[1].color_rgba, 0);
}
