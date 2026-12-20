use super::*;
use crate::interaction::{PointerButtons, PointerInput};
use crate::node::NodeKey;
use crate::paint::{PaintExtra, PaintIcon, PaintKind, PaintLabel};
use crate::resp::PanelSize;
use crate::style::{
    BadgeTone, ButtonVariant, FieldAction, ListRowSpec, StatusChipKind, TabItem, TabState,
    TextColor, TextSize,
};
use crate::text::FixedAdvanceShaper;
use crate::theme::Theme;

#[test]
fn paint_snapshot_is_stable() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    let panel = PanelSize::new(400.0, 300.0);

    {
        let mut ui = UiBuilder::begin(&mut frame, panel, 0, &mut shaper);
        ui.card(NodeKey(1), |ui| {
            ui.label(NodeKey(2), "Hello");
            ui.button(NodeKey(3), "OK");
        });
    }

    assert!(frame.paint.extras.len() == frame.paint.prims.len());
    assert!(matches!(
        frame.paint.extras[1],
        PaintExtra::Label(PaintLabel { .. })
    ));
    let btn_paint = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(3) && p.kind == PaintKind::Rect)
        .unwrap();
    let btn_hit = frame
        .hits
        .rects
        .iter()
        .find(|h| h.key == NodeKey(3))
        .unwrap();
    assert_eq!(btn_hit.rect, btn_paint.rect);
    assert_eq!(frame.hits.hit_test(20.0, 40.0), Some(NodeKey(3)));
}

#[test]
fn row_advances_on_width_and_hit_matches_paint() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
        ui.row(NodeKey(1)).show(|ui| {
            ui.button(NodeKey(2), "A");
            ui.button(NodeKey(3), "B");
        });
    }

    let a = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
        .unwrap();
    let b = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(3) && p.kind == PaintKind::Rect)
        .unwrap();
    assert!(
        b.rect[0] >= a.rect[0] + a.rect[2],
        "row must advance on width; a={:?} b={:?}",
        a.rect,
        b.rect
    );
    assert!((a.rect[1] - b.rect[1]).abs() < 1e-3, "same row baseline");
}

#[test]
fn column_gap_separates_header_and_title() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
        ui.column(NodeKey(1))
            .gap(6)
            .px(0)
            .py(0)
            .w_full()
            .show(|ui| {
                ui.row(NodeKey(2))
                    .gap(3)
                    .px(0)
                    .py(0)
                    .items_center()
                    .h(36.0)
                    .show(|ui| {
                        ui.brand_mark(NodeKey(3), 36.0);
                        ui.text(NodeKey(4), "Alchemy")
                            .size(TextSize::Lg)
                            .min_h(36.0)
                            .show();
                    });
                ui.text(NodeKey(5), "Choose where to connect")
                    .size(TextSize::Xl)
                    .show();
            });
    }
    let brand = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(3))
        .unwrap();
    let alchemy = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(4) && p.kind == PaintKind::GlyphRun)
        .unwrap();
    let title = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(5) && p.kind == PaintKind::GlyphRun)
        .unwrap();
    let gap = title.rect[1] - (brand.rect[1] + brand.rect[3]);
    let mid_delta =
        (alchemy.rect[1] + alchemy.rect[3] * 0.5) - (brand.rect[1] + brand.rect[3] * 0.5);
    assert!(gap >= 20.0, "column gap too small: {gap}");
    assert!(
        mid_delta.abs() < 1.0,
        "Alchemy box should share brand midline, delta={mid_delta}"
    );
    assert!(
        (alchemy.rect[3] - 36.0).abs() < 1e-3,
        "Alchemy paint box should match brand height"
    );
}

#[test]
fn stepper_row_gaps_are_equal() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(900.0, 80.0), 0, &mut shaper);
        ui.row(NodeKey(1))
            .gap(3)
            .px(0)
            .items_center()
            .w_full()
            .h(44.0)
            .justify_between()
            .show(|ui| {
                ui.text(NodeKey(2), "Alchemy").size(TextSize::Lg).show();
                ui.row(NodeKey(3)).gap(3).px(0).items_center().show(|ui| {
                    for (i, label) in ["1 Server", "2 Sign in", "3 Home"].iter().enumerate() {
                        ui.text(NodeKey(70 + i as u32), *label)
                            .size(TextSize::Sm)
                            .min_w(84.0)
                            .show();
                    }
                });
                ui.button_ex(NodeKey(4), "EN", ButtonVariant::Neutral);
            });
    }
    let xs: Vec<(u32, f32, f32)> = [70u32, 71, 72]
        .into_iter()
        .map(|id| {
            let p = frame
                .paint
                .prims
                .iter()
                .find(|p| p.key == NodeKey(id) && p.kind == PaintKind::GlyphRun)
                .unwrap();
            (id, p.rect[0], p.rect[2])
        })
        .collect();
    let g01 = xs[1].1 - (xs[0].1 + xs[0].2);
    let g12 = xs[2].1 - (xs[1].1 + xs[1].2);
    let min_gap = Theme::DEFAULT.space.get(3);
    assert!(
        g01 + 1e-3 >= min_gap && g12 + 1e-3 >= min_gap,
        "step gaps too small: {g01} {g12}; want >= {min_gap}; {xs:?}"
    );
    assert!(xs.iter().all(|(_, _, w)| *w >= 84.0 - 1e-3));
}

#[test]
fn host_row_field_connect_geometry() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(900.0, 400.0), 0, &mut shaper);
        ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
            ui.card_ex(NodeKey(2), false, |ui| {
                ui.field_with_action(FieldAction {
                    field_key: NodeKey(4),
                    shown: "127.0.0.1",
                    focused: false,
                    select_all: false,
                    leading_icon: Some("link"),
                    actions: &[
                        crate::FieldActionButton {
                            key: NodeKey(6),
                            label: "Advanced",
                            variant: ButtonVariant::Ghost,
                        },
                        crate::FieldActionButton {
                            key: NodeKey(5),
                            label: "Connect",
                            variant: ButtonVariant::Primary,
                        },
                    ],
                });
            });
        });
    }
    let card = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
        .unwrap();
    let field = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(4) && p.kind == PaintKind::Rect)
        .unwrap();
    let btn = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(5) && p.kind == PaintKind::Rect)
        .unwrap();
    let card_right = card.rect[0] + card.rect[2];
    let pad = Theme::DEFAULT.space.get(2);
    assert!(
        field.rect[0] + field.rect[2] <= btn.rect[0] + 1.0,
        "field must not overlap Connect; field={:?} btn={:?}",
        field.rect,
        btn.rect
    );
    assert!(
        (btn.rect[0] + btn.rect[2] - (card_right - pad)).abs() < 1.0,
        "Connect should pack to the card's right inset; btn={:?} card_right={card_right}",
        btn.rect
    );
    assert!(
        field.rect[0] + field.rect[2] <= card_right + 1.0
            && btn.rect[0] + btn.rect[2] <= card_right + 1.0,
        "field/actions must stay inside card"
    );
}

#[test]
fn field_with_action_does_not_overflow_narrow_parent() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    // Tight enough that natural Advanced(hide)+Connect exceeds parent; buttons must shrink.
    let parent_w = 200.0;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 80.0), 0, &mut shaper);
        ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
            ui.field_with_action(FieldAction {
                field_key: NodeKey(4),
                shown: "host",
                focused: false,
                select_all: false,
                leading_icon: Some("link"),
                actions: &[
                    crate::FieldActionButton {
                        key: NodeKey(6),
                        label: "Advanced (hide)",
                        variant: ButtonVariant::Ghost,
                    },
                    crate::FieldActionButton {
                        key: NodeKey(5),
                        label: "Connect",
                        variant: ButtonVariant::Primary,
                    },
                ],
            });
        });
    }
    let field = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(4) && p.kind == PaintKind::Rect)
        .unwrap();
    let connect = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(5) && p.kind == PaintKind::Rect)
        .unwrap();
    let adv = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(6) && p.kind == PaintKind::Rect)
        .unwrap();
    let right = [field, adv, connect]
        .into_iter()
        .map(|p| p.rect[0] + p.rect[2])
        .fold(0.0_f32, f32::max);
    assert!(
        right <= parent_w + 1.0,
        "row must not exceed parent; right={right} parent={parent_w}; field={:?} adv={:?} connect={:?}",
        field.rect,
        adv.rect,
        connect.rect
    );
}

#[test]
fn badge_and_status_chip_emit_pills() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 120.0), 0, &mut shaper);
        ui.row(NodeKey(1)).gap(2).px(0).show(|ui| {
            ui.badge(NodeKey(2), "Beta", BadgeTone::Accent);
            ui.status_chip(
                NodeKey(3),
                "All systems operational",
                StatusChipKind::Operational,
            );
        });
    }
    let badge = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
        .unwrap();
    assert!(
        badge.radius_dp > 8.0,
        "badge should be pill-ish: {}",
        badge.radius_dp
    );
    assert!(frame.paint.extras.iter().any(|e| matches!(
        e,
        PaintExtra::Label(PaintLabel { text, .. }) if text == "All systems operational"
    )));
}

#[test]
fn list_row_ex_taller_with_status() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(640.0, 200.0), 0, &mut shaper);
        ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
            ui.list_row_ex(
                NodeKey(10),
                ListRowSpec {
                    icon: "server",
                    title: "Official",
                    subtitle: "ops.example",
                    selected: true,
                    status: Some(("All systems operational", StatusChipKind::Operational)),
                    meta: Some("online"),
                },
                |ui| ui.button_ex(NodeKey(11), "Connect", ButtonVariant::Primary),
            );
        });
    }
    let row = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(10) && p.kind == PaintKind::Rect)
        .unwrap();
    assert!(
        row.rect[3] >= 64.0 - 1e-3,
        "status row must fit chip under subtitle, got {}",
        row.rect[3]
    );
    let title = frame
        .paint
        .prims
        .iter()
        .zip(&frame.paint.extras)
        .find(|(p, e)| {
            p.key == NodeKey(10)
                && p.kind == PaintKind::GlyphRun
                && matches!(e, PaintExtra::Label(PaintLabel { text, .. }) if text == "Official")
        })
        .map(|(p, _)| p)
        .unwrap();
    let status_chip = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(10).child(1) && p.kind == PaintKind::Rect)
        .unwrap();
    let connect = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(11) && p.kind == PaintKind::Rect)
        .unwrap();
    assert!(
        title.rect[0] + title.rect[2] <= connect.rect[0] + 1.0,
        "text column must not overlap trail; title={:?} connect={:?}",
        title.rect,
        connect.rect
    );
    assert!(
        status_chip.rect[0] + status_chip.rect[2] <= connect.rect[0] + 1.0,
        "status chip must stay left of trail; chip={:?} connect={:?}",
        status_chip.rect,
        connect.rect
    );
}

#[test]
fn list_row_meta_stays_inside_narrow_trail() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    let parent_w = 100.0;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 160.0), 0, &mut shaper);
        ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
            ui.list_row_ex(
                NodeKey(10),
                ListRowSpec {
                    icon: "server",
                    title: "T",
                    subtitle: "s",
                    selected: false,
                    status: None,
                    meta: Some("1,248 online"),
                },
                |ui| ui.button_ex(NodeKey(11), "Go", ButtonVariant::Primary),
            );
        });
    }
    let row = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(10) && p.kind == PaintKind::Rect)
        .unwrap();
    let meta = frame
        .paint
        .prims
        .iter()
        .zip(&frame.paint.extras)
        .find(|(p, e)| {
            p.key == NodeKey(10).child(2)
                && matches!(e, PaintExtra::Label(PaintLabel { text, .. }) if text == "1,248 online")
        })
        .map(|(p, _)| p)
        .unwrap();
    assert!(
        meta.rect[0] + meta.rect[2] <= row.rect[0] + row.rect[2] + 1.0,
        "meta must not overflow row; meta={:?} row={:?}",
        meta.rect,
        row.rect
    );
}

#[test]
fn card_ex_narrow_parent_matches_parent_width() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    let parent_w = 100.0;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 120.0), 0, &mut shaper);
        ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
            ui.card_ex(NodeKey(2), false, |ui| {
                ui.label(NodeKey(3), "x");
            });
        });
    }
    let card = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
        .unwrap();
    assert!(
        (card.rect[2] - parent_w).abs() < 1e-3,
        "card must not exceed parent; got {}",
        card.rect[2]
    );
}

#[test]
fn list_row_narrow_parent_stays_inside() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    let parent_w = 100.0;
    // Formerly: clamp panic and/or w=max(120) overflowing the parent.
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(parent_w, 120.0), 0, &mut shaper);
        ui.column(NodeKey(1)).gap(0).pad(0).w_full().show(|ui| {
            ui.list_row(NodeKey(10), "server", "A", "b", false, |ui| {
                ui.button_ex(NodeKey(12), "Delete", ButtonVariant::Neutral);
                ui.button_ex(NodeKey(11), "Connect", ButtonVariant::Primary);
            });
        });
    }
    let row = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(10) && p.kind == PaintKind::Rect)
        .unwrap();
    assert!(
        (row.rect[2] - parent_w).abs() < 1e-3,
        "row must match parent width, got {}",
        row.rect[2]
    );
    let delete = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(12) && p.kind == PaintKind::Rect)
        .unwrap();
    let connect = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(11) && p.kind == PaintKind::Rect)
        .unwrap();
    let right = (delete.rect[0] + delete.rect[2]).max(connect.rect[0] + connect.rect[2]);
    assert!(
        right <= row.rect[0] + row.rect[2] + 1.0,
        "trailing buttons must stay in row; right={right} row={:?} delete={:?} connect={:?}",
        row.rect,
        delete.rect,
        connect.rect
    );
}

#[test]
fn badge_success_differs_from_accent() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(300.0, 80.0), 0, &mut shaper);
        ui.badge(NodeKey(1), "Ok", BadgeTone::Success);
        ui.badge(NodeKey(2), "Go", BadgeTone::Accent);
    }
    let success = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(1) && p.kind == PaintKind::Rect)
        .unwrap();
    let accent = frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == NodeKey(2) && p.kind == PaintKind::Rect)
        .unwrap();
    assert_ne!(success.color, accent.color);
}

#[test]
fn text_stores_label_extra() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(200.0, 100.0), 0, &mut shaper);
        ui.text(NodeKey(1), "Hi")
            .size(TextSize::Sm)
            .color(TextColor::Muted)
            .show();
    }
    assert!(matches!(
        &frame.paint.extras[0],
        PaintExtra::Label(PaintLabel { text, size_dp }) if text == "Hi" && (*size_dp - 14.0).abs() < 1e-3
    ));
    assert_eq!(frame.paint.prims[0].color, Theme::DEFAULT.colors.muted);
}

#[test]
fn tab_strip_locked_has_no_hit() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(600.0, 80.0), 0, &mut shaper);
        ui.tab_strip(
            NodeKey(1),
            &[
                TabItem {
                    key: NodeKey(2),
                    icon: "home",
                    label: "Home",
                    state: TabState::Locked,
                },
                TabItem {
                    key: NodeKey(3),
                    icon: "power",
                    label: "Exit",
                    state: TabState::Active,
                },
            ],
        );
    }
    assert!(!frame.hits.rects.iter().any(|h| h.key == NodeKey(2)));
    assert!(frame.hits.rects.iter().any(|h| h.key == NodeKey(3)));
}

#[test]
fn icon_button_emits_icon_extra() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(100.0, 100.0), 0, &mut shaper);
        ui.icon_button(NodeKey(9), "mic");
    }
    assert!(frame
        .paint
        .extras
        .iter()
        .any(|e| matches!(e, PaintExtra::Icon(PaintIcon { name: "mic" }))));
}

#[test]
fn hover_retints_without_rerunning_view() {
    let mut frame = UiFrame::new(Theme::DEFAULT);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(400.0, 200.0), 0, &mut shaper);
        ui.button(NodeKey(9), "Go");
    }
    let idle = frame.theme.colors.control_idle;
    let hot = frame.theme.colors.control_hot;
    assert_eq!(frame.paint.prims[0].color, idle, "view writes idle only");

    let changed = frame.interaction.apply_pointer(
        &frame.hits,
        PointerInput {
            pos_dp: Some((5.0, 5.0)),
            buttons: PointerButtons::default(),
        },
    );
    assert!(changed);
    let keys = frame.interaction.take_retint_keys();
    frame.resolve_interactive_colors(Some(&keys));
    assert_eq!(frame.paint.prims[0].color, hot);
}

#[test]
fn same_inputs_same_paint() {
    let mut a = UiFrame::new(Theme::DEFAULT);
    let mut b = UiFrame::new(Theme::DEFAULT);
    let mut shaper_a = FixedAdvanceShaper;
    let mut shaper_b = FixedAdvanceShaper;
    let panel = PanelSize::new(320.0, 240.0);
    for (frame, shaper) in [(&mut a, &mut shaper_a), (&mut b, &mut shaper_b)] {
        let mut ui = UiBuilder::begin(frame, panel, 42, shaper);
        ui.card(NodeKey(10), |ui| {
            ui.label(NodeKey(11), "Settings");
            ui.button(NodeKey(12), "Save");
        });
    }
    assert_eq!(a.paint, b.paint);
    assert_eq!(a.hits, b.hits);
}
