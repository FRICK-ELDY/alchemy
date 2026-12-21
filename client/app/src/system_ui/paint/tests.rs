use super::super::layout::{Color, LayoutTree, Rect, WidgetId};
use super::*;
use crate::spatial_lens::glass::TEXT;
use crate::spatial_lens::prim::{unpack_kind, UiPrimKind};
use crate::spatial_lens::Tier2GpuSlot;
use alchemy_ui_core::{NodeKey, PaintKind, PaintPrim, PrimRange};
use alchemy_ui_text::Tier2Atlas;

fn sample_tree() -> LayoutTree {
    let mut tree = LayoutTree::default();
    tree.push_rect(
        Rect::new(10.0, 20.0, 100.0, 40.0),
        Color::rgba(0.1, 0.2, 0.3, 0.9),
    );
    tree.push_label(
        Rect::new(12.0, 24.0, 80.0, 16.0),
        "Hi",
        Color::rgba(1.0, 1.0, 1.0, 1.0),
        2.0,
    );
    tree.push_icon(Rect::new(200.0, 10.0, 24.0, 24.0), "close");
    tree.register_hit(WidgetId::CloseSession, Rect::new(200.0, 10.0, 24.0, 24.0));
    tree
}

#[test]
fn adapt_snapshot_is_stable() {
    let tree = sample_tree();
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let lines = adapted.paint.snapshot_lines();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].starts_with("Rect key=0 "));
    assert!(lines[0].contains("r=0.00"), "CPU-matching flat rect");
    assert!(lines[1].starts_with("GlyphRun key=1 "));
    assert!(lines[2].starts_with("GlyphRun key=2 "), "icon is GlyphRun");
    assert_eq!(adapted.meta.len(), 3);
    assert_eq!(adapted.meta[1].label.as_ref().unwrap().text.as_str(), "Hi");
    assert_eq!(adapted.meta[2].icon, Some("close"));
    assert_eq!(adapted.hits.len(), 1);
    assert_eq!(adapted.hits[0].widget, WidgetId::CloseSession);
}

#[test]
fn push_rect_styled_packs_card_payload_and_border() {
    use crate::spatial_lens::glass::{card_payload, SHELL_BORDER};

    let mut adapted = AdaptedLayout::default();
    {
        let mut view = AdaptedViewBuilder::new(&mut adapted);
        view.push_rect_styled(
            Rect::new(8.0, 12.0, 200.0, 48.0),
            Color::rgba(0.12, 0.13, 0.16, 0.98),
            Some(card_payload()),
            Some(SHELL_BORDER.packed()),
        );
    }
    assert_eq!(adapted.meta.len(), 1);
    assert_eq!(adapted.meta[0].rounded_payload, Some(card_payload()));
    assert_eq!(adapted.meta[0].border_rgba, Some(SHELL_BORDER.packed()));

    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 400.0, 300.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(spans.len(), 1);
    assert_eq!(gpu[0].payload, card_payload());
    assert_eq!(gpu[0].border_rgba, SHELL_BORDER.packed());
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
}

#[test]
fn pack_flips_y_and_emits_msdf_for_ascii_and_close() {
    let tree = sample_tree();
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let panel_h = 540.0;
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 960.0, panel_h, 0, &mut gpu, &mut spans, None);

    assert_eq!(spans.len(), 3);
    assert_eq!(spans[0].count, 1);
    assert_eq!(spans[1].count, 2, "Hi -> 2 glyphs");
    assert_eq!(spans[2].count, 1);

    let rect_prim = &gpu[spans[0].start as usize];
    assert_eq!(unpack_kind(rect_prim.panel_and_kind), UiPrimKind::FlatRect);
    assert_eq!(rect_prim.rect, [10.0, 480.0, 100.0, 40.0]);

    let icon = &gpu[spans[2].start as usize];
    assert_eq!(unpack_kind(icon.panel_and_kind), UiPrimKind::MsdfGlyph);
    assert_eq!(icon.rect, [200.0, 506.0, 24.0, 24.0]);
    assert_eq!(
        icon.color_rgba,
        TEXT.packed(),
        "mapped close uses TEXT not MUTED"
    );
}

#[test]
fn label_and_icon_clip_reach_gpu() {
    let mut tree = LayoutTree {
        clip: Some(Rect::new(0.0, 50.0, 200.0, 100.0)),
        ..Default::default()
    };
    tree.push_label(
        Rect::new(10.0, 60.0, 40.0, 16.0),
        "A",
        Color::rgba(1.0, 1.0, 1.0, 1.0),
        1.0,
    );
    tree.push_icon(Rect::new(10.0, 80.0, 16.0, 16.0), "close");
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    assert_eq!(adapted.meta[0].clip, Some([0.0, 50.0, 200.0, 100.0]));
    assert_eq!(adapted.meta[1].clip, Some([0.0, 50.0, 200.0, 100.0]));

    let panel_h = 200.0;
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 200.0, panel_h, 0, &mut gpu, &mut spans, None);
    // clip xywh (0,50,200,100) → flip y: y' = 200-50-100 = 50 → minmax [0,50,200,150]
    let expect = [0.0, 50.0, 200.0, 150.0];
    assert_eq!(gpu[0].clip_rect, expect);
    assert_eq!(gpu[spans[1].start as usize].clip_rect, expect);
}

#[test]
fn missing_clip_defaults_to_full_panel() {
    let mut tree = LayoutTree::default();
    tree.push_label(
        Rect::new(10.0, 10.0, 20.0, 14.0),
        "A",
        Color::rgba(1.0, 1.0, 1.0, 1.0),
        1.0,
    );
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    assert!(adapted.meta[0].clip.is_none());
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 320.0, 200.0, 0, &mut gpu, &mut spans, None);
    // Full panel [0,0,320,200] → flip → minmax [0,0,320,200]
    assert_eq!(gpu[0].clip_rect, [0.0, 0.0, 320.0, 200.0]);
}

#[test]
fn non_ascii_labels_emit_tier2_glyphs() {
    let mut atlas = Tier2Atlas::new();
    atlas.begin_frame();
    for text in ["日本語", "Hi日本語"] {
        let mut tree = LayoutTree::default();
        tree.push_label(
            Rect::new(0.0, 0.0, 120.0, 16.0),
            text,
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        let mut adapted = AdaptedLayout::default();
        adapt_layout_tree(&tree, &mut adapted);
        let mut gpu = Vec::new();
        let mut spans = Vec::new();
        pack_paint_to_gpu(
            &adapted,
            100.0,
            100.0,
            0,
            &mut gpu,
            &mut spans,
            Some((&mut atlas, Tier2GpuSlot::Boards)),
        );
        assert!(gpu.len() >= 2, "text={text:?} len={}", gpu.len());
        assert!(gpu
            .iter()
            .all(|p| unpack_kind(p.panel_and_kind) == UiPrimKind::MsdfGlyph));
        assert!(gpu.iter().all(|p| (p.panel_and_kind >> 24) & 0x02 != 0));
        assert!(gpu.iter().all(|p| (p.panel_and_kind >> 24) & 0x04 == 0));
    }
}

#[test]
fn dash_tier2_sets_dash_atlas_flag() {
    let mut atlas = Tier2Atlas::new();
    atlas.begin_frame();
    let mut tree = LayoutTree::default();
    tree.push_label(
        Rect::new(0.0, 0.0, 120.0, 16.0),
        "日本語",
        Color::rgba(1.0, 1.0, 1.0, 1.0),
        1.0,
    );
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(
        &adapted,
        100.0,
        100.0,
        0,
        &mut gpu,
        &mut spans,
        Some((&mut atlas, Tier2GpuSlot::Dash)),
    );
    assert!(!gpu.is_empty());
    assert!(gpu.iter().all(|p| {
        let flags = (p.panel_and_kind >> 24) & 0xff;
        flags & 0x02 != 0 && flags & 0x04 != 0
    }));
}

#[test]
fn empty_or_no_tier2_stays_placeholder() {
    let mut tree = LayoutTree::default();
    tree.push_label(
        Rect::new(0.0, 0.0, 40.0, 16.0),
        "日本語",
        Color::rgba(1.0, 1.0, 1.0, 1.0),
        1.0,
    );
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(gpu.len(), 1);
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
}

#[test]
fn unknown_icon_is_muted_placeholder() {
    let mut tree = LayoutTree::default();
    tree.push_icon(Rect::new(0.0, 0.0, 24.0, 24.0), "not_an_icon");
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
    assert_eq!(adapted.meta[0].icon, Some("not_an_icon"));
}

#[test]
fn mic_normal_icon_emits_msdf() {
    let mut tree = LayoutTree::default();
    tree.push_icon(Rect::new(0.0, 0.0, 24.0, 24.0), "mic");
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::MsdfGlyph);
    assert_eq!(adapted.meta[0].icon, Some("mic"));
}

#[test]
fn link_and_server_icons_emit_msdf() {
    let mut tree = LayoutTree::default();
    tree.push_icon(Rect::new(0.0, 0.0, 24.0, 24.0), "link");
    tree.push_icon(Rect::new(30.0, 0.0, 24.0, 24.0), "server");
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(gpu.len(), 2);
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::MsdfGlyph);
    assert_eq!(unpack_kind(gpu[1].panel_and_kind), UiPrimKind::MsdfGlyph);
    assert_eq!(adapted.meta[0].icon, Some("link"));
    assert_eq!(adapted.meta[1].icon, Some("server"));
}

#[test]
fn brand_mark_emits_image_quad() {
    let mut adapted = AdaptedLayout::default();
    {
        let mut view = AdaptedViewBuilder::new(&mut adapted);
        view.push_brand_mark(Rect::new(8.0, 8.0, 28.0, 28.0));
    }
    assert!(adapted.meta[0].brand_mark);
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 100.0, 100.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(gpu.len(), 1);
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::ImageQuad);
    assert_eq!(
        gpu[0].payload,
        crate::spatial_lens::brand::brand_mark_payload()
    );
}

#[test]
fn empty_label_placeholder() {
    let mut tree = LayoutTree::default();
    tree.push_label(
        Rect::new(0.0, 0.0, 10.0, 10.0),
        "",
        Color::rgba(1.0, 1.0, 1.0, 1.0),
        1.0,
    );
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 50.0, 50.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(gpu.len(), 1);
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::RoundedBox);
}

#[test]
fn view_builder_skips_empty_and_whitespace_labels() {
    let mut adapted = AdaptedLayout::default();
    {
        let mut view = AdaptedViewBuilder::new(&mut adapted);
        view.push_label(
            Rect::new(0.0, 0.0, 100.0, 20.0),
            "",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        view.push_label(
            Rect::new(0.0, 24.0, 100.0, 20.0),
            "   ",
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
        );
        view.push_label_bound(
            42,
            Rect::new(0.0, 48.0, 100.0, 20.0),
            LabelText::Static(""),
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
            None,
        );
        view.push_label_bound(
            43,
            Rect::new(0.0, 72.0, 100.0, 20.0),
            LabelText::Static("  \t "),
            Color::rgba(1.0, 1.0, 1.0, 1.0),
            1.0,
            None,
        );
    }
    assert!(adapted.paint.prims.is_empty());
    assert!(adapted.meta.is_empty());
    assert!(adapted.paint.ranges.is_empty());
}

#[test]
fn hits_keep_widget_id_for_s3_layout_tree_path() {
    let tree = sample_tree();
    let mut adapted = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut adapted);
    assert_eq!(adapted.hits[0].widget, WidgetId::CloseSession);
    assert_eq!(adapted.hits[0].rect, [200.0, 10.0, 24.0, 24.0]);
    // Geometric hit still works on LayoutTree (S3 contract).
    assert_eq!(tree.hit_test(210.0, 20.0), Some(WidgetId::CloseSession));
}

#[test]
fn flip_y_roundtrip_height() {
    let r = [10.0, 20.0, 30.0, 40.0];
    let f = flip_y(r, 200.0);
    assert_eq!(f, [10.0, 140.0, 30.0, 40.0]);
    assert_eq!(flip_y(f, 200.0), r);
}

#[test]
fn append_layout_rebases_keys_but_keeps_hits() {
    let tree = sample_tree();
    let mut a = AdaptedLayout::default();
    let mut b = AdaptedLayout::default();
    adapt_layout_tree(&tree, &mut a);
    adapt_layout_tree(&tree, &mut b);
    append_adapted_layout(&mut a, &b);
    assert_eq!(a.paint.prims.len(), 6);
    assert_eq!(a.meta.len(), 6);
    assert_eq!(a.hits.len(), 2);
    assert_eq!(a.paint.prims[0].key, NodeKey::new(0));
    assert_eq!(a.paint.prims[3].key, NodeKey::new(3));
    assert_eq!(a.hits[1].widget, WidgetId::CloseSession);
}

#[test]
fn snap_adapted_layout_rounds_paint_clip_and_hit() {
    let mut adapted = AdaptedLayout::default();
    adapted.paint.prims.push(PaintPrim {
        key: NodeKey::new(1),
        kind: PaintKind::Rect,
        rect: [10.4, 20.6, 30.2, 40.8],
        color: TEXT,
        radius_dp: 0.0,
        border_dp: 0.0,
        interactive_control: false,
        base_color: TEXT,
    });
    adapted.paint.extras.push(alchemy_ui_core::PaintExtra::None);
    adapted.paint.ranges.push(PrimRange {
        key: NodeKey::new(1),
        start: 0,
        count: 1,
    });
    adapted.meta.push(DrawMeta {
        clip: Some([1.2, 2.7, 30.1, 40.6]),
        ..Default::default()
    });
    adapted.hits.push(AdaptedHit {
        widget: WidgetId::TabHome,
        rect: [10.4, 20.6, 30.2, 40.8],
    });
    snap_adapted_layout_pixels(&mut adapted);
    assert_eq!(adapted.paint.prims[0].rect, [10.0, 21.0, 31.0, 40.0]);
    assert_eq!(adapted.meta[0].clip, Some([1.0, 3.0, 30.0, 40.0]));
    assert_eq!(adapted.hits[0].rect, [10.0, 21.0, 31.0, 40.0]);
}

#[test]
fn invisible_transparent_rect_is_skipped_and_flat_rect_uses_flat_kind() {
    let mut adapted = AdaptedLayout::default();
    {
        let mut view = AdaptedViewBuilder::new(&mut adapted);
        // Fully transparent hit-only pad: must emit 0 GPU quads (#574).
        view.push_rect(
            Rect::new(0.0, 0.0, 40.0, 40.0),
            Color::rgba(0.0, 0.0, 0.0, 0.0),
        );
        // Flat opaque rect (no radius/border): must emit FlatRect (#574).
        view.push_rect(
            Rect::new(50.0, 0.0, 40.0, 40.0),
            Color::rgba(0.2, 0.3, 0.4, 1.0),
        );
        // Rounded card: must stay RoundedBox.
        view.push_rect_styled(
            Rect::new(100.0, 0.0, 80.0, 40.0),
            Color::rgba(0.1, 0.1, 0.1, 0.9),
            Some(crate::spatial_lens::glass::card_payload()),
            Some(crate::spatial_lens::glass::SHELL_BORDER.packed()),
        );
    }
    let mut gpu = Vec::new();
    let mut spans = Vec::new();
    pack_paint_to_gpu(&adapted, 400.0, 200.0, 0, &mut gpu, &mut spans, None);
    assert_eq!(spans.len(), 3, "spans stay 1:1 with adapted prims");
    assert_eq!(
        spans[0].count, 0,
        "invisible transparent rect emits 0 GPU prims"
    );
    assert_eq!(spans[1].count, 1);
    assert_eq!(spans[2].count, 1);
    assert_eq!(gpu.len(), 2);
    assert_eq!(unpack_kind(gpu[0].panel_and_kind), UiPrimKind::FlatRect);
    assert_eq!(unpack_kind(gpu[1].panel_and_kind), UiPrimKind::RoundedBox);
}
