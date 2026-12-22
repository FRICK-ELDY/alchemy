//! Integration tests for button visual states (idle / hover / press / focus / disabled)
//! and `on_accent` foreground contrast across `Theme::DEFAULT` and `Theme::GATEWAY` (s-986).

use alchemy_ui_core::{
    ButtonVariant, Color, FixedAdvanceShaper, NodeKey, PaintKind, PanelSize, PointerButtons,
    PointerInput, Theme, UiBuilder, UiFrame,
};

fn build_buttons(frame: &mut UiFrame) -> (NodeKey, NodeKey, NodeKey) {
    let primary = NodeKey::new(10);
    let neutral = NodeKey::new(20);
    let disabled = NodeKey::new(30);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(frame, PanelSize::new(400.0, 240.0), 0, &mut shaper);
        ui.column(NodeKey::new(1)).gap(2).show(|ui| {
            ui.button_ex(primary, "Start", ButtonVariant::Primary);
            ui.button_ex(neutral, "Other Server", ButtonVariant::Neutral);
            ui.button_ex_disabled(disabled, "Unavailable", ButtonVariant::Primary);
        });
    }
    (primary, neutral, disabled)
}

fn find_rect_index(frame: &UiFrame, key: NodeKey) -> usize {
    match frame
        .paint
        .prims
        .iter()
        .position(|p| p.key == key && p.kind == PaintKind::Rect)
    {
        Some(i) => i,
        None => panic!("missing rect prim for {key:?}"),
    }
}

fn find_label_color(frame: &UiFrame, key: NodeKey) -> Color {
    match frame
        .paint
        .prims
        .iter()
        .find(|p| p.key == key && p.kind == PaintKind::GlyphRun)
    {
        Some(p) => p.color,
        None => panic!("missing label prim for {key:?}"),
    }
}

fn center_of(rect: [f32; 4]) -> (f32, f32) {
    (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5)
}

#[test]
fn primary_button_uses_on_accent_and_distinguishes_all_five_states() {
    for theme in [Theme::DEFAULT, Theme::GATEWAY] {
        let mut frame = UiFrame::new(theme.clone());
        let (primary, neutral, disabled) = build_buttons(&mut frame);

        let p_idx = find_rect_index(&frame, primary);
        let n_idx = find_rect_index(&frame, neutral);
        let d_idx = find_rect_index(&frame, disabled);

        // Label colors: Primary uses `on_accent`, Neutral uses `text`, Disabled uses `disabled_text`.
        let p_label = find_label_color(&frame, primary);
        let n_label = find_label_color(&frame, neutral);
        let d_label = find_label_color(&frame, disabled);
        assert_eq!(p_label, theme.colors.on_accent);
        assert_eq!(n_label, theme.colors.text);
        assert_eq!(d_label, theme.colors.disabled_text);
        assert_ne!(p_label, n_label);
        assert_ne!(d_label, p_label);
        assert_ne!(d_label, n_label);

        // Disabled has no hit rect and distinct fill.
        assert!(
            !frame.hits.rects.iter().any(|h| h.key == disabled),
            "disabled button must not be hittable"
        );
        let disabled_fill = frame.paint.prims[d_idx].color;
        assert_eq!(disabled_fill, theme.colors.disabled_fill);

        // 1) Idle state.
        let p_idle = frame.paint.prims[p_idx].color;
        let p_idle_border = frame.paint.border_color(p_idx);
        let p_idle_border_dp = frame.paint.prims[p_idx].border_dp;
        assert_eq!(p_idle, theme.colors.accent);
        assert_eq!(p_idle_border, None);
        assert_ne!(p_idle, disabled_fill);

        // 2) Hover state (pointer over primary without press).
        let p_center = center_of(frame.paint.prims[p_idx].rect);
        assert!(frame.interaction.apply_pointer(
            &frame.hits,
            PointerInput {
                pos_dp: Some(p_center),
                buttons: PointerButtons::default(),
            },
        ));
        let keys = frame.interaction.take_retint_keys();
        frame.resolve_interactive_colors(Some(&keys));
        let p_hover = frame.paint.prims[p_idx].color;
        assert_eq!(p_hover, theme.colors.accent_hot);
        assert_ne!(p_hover, p_idle);
        assert_eq!(frame.paint.border_color(p_idx), None);

        // 3) Press state (also acquires focus).
        assert!(frame.interaction.apply_pointer(
            &frame.hits,
            PointerInput {
                pos_dp: Some(p_center),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        ));
        let keys = frame.interaction.take_retint_keys();
        frame.resolve_interactive_colors(Some(&keys));
        let p_press = frame.paint.prims[p_idx].color;
        assert_eq!(p_press, theme.colors.accent_press);
        assert_ne!(p_press, p_idle);
        assert_ne!(p_press, p_hover);
        assert_eq!(
            frame.paint.border_color(p_idx),
            Some(theme.colors.focus_ring)
        );
        assert!((frame.paint.prims[p_idx].border_dp - theme.border_2_dp).abs() < 1e-5);

        // 4) Focused-idle state (release & move pointer away → fill returns to idle, focus ring stays).
        assert!(frame.interaction.apply_pointer(
            &frame.hits,
            PointerInput {
                pos_dp: None,
                buttons: PointerButtons {
                    primary_down: false,
                    primary_pressed: false,
                    primary_released: true,
                },
            },
        ));
        let keys = frame.interaction.take_retint_keys();
        frame.resolve_interactive_colors(Some(&keys));
        assert_eq!(frame.paint.prims[p_idx].color, p_idle);
        assert_eq!(
            frame.paint.border_color(p_idx),
            Some(theme.colors.focus_ring)
        );

        // Moving focus to neutral clears focus ring on primary and sets it on neutral.
        let n_center = center_of(frame.paint.prims[n_idx].rect);
        assert!(frame.interaction.apply_pointer(
            &frame.hits,
            PointerInput {
                pos_dp: Some(n_center),
                buttons: PointerButtons {
                    primary_down: true,
                    primary_pressed: true,
                    primary_released: false,
                },
            },
        ));
        let keys = frame.interaction.take_retint_keys();
        frame.resolve_interactive_colors(Some(&keys));
        assert_eq!(frame.paint.border_color(p_idx), None);
        assert!((frame.paint.prims[p_idx].border_dp - p_idle_border_dp).abs() < 1e-5);
        assert_eq!(
            frame.paint.border_color(n_idx),
            Some(theme.colors.focus_ring)
        );
        assert_eq!(frame.paint.prims[n_idx].color, theme.colors.control_press);

        // Contrast of on_accent holds across idle / hover / press.
        let q = |c: Color| Color::unpack_rgba8(c.packed());
        for (state_name, bg) in [("idle", p_idle), ("hover", p_hover), ("press", p_press)] {
            let ratio = Color::contrast_ratio(q(p_label), q(bg));
            assert!(
                ratio >= 4.5,
                "primary {state_name} contrast {ratio:.2}:1 < 4.5:1"
            );
        }
    }
}

#[test]
fn ghost_button_retints_hover_press_and_focus() {
    let theme = Theme::GATEWAY;
    let mut frame = UiFrame::new(theme.clone());
    let ghost = NodeKey::new(40);
    let mut shaper = FixedAdvanceShaper;
    {
        let mut ui = UiBuilder::begin(&mut frame, PanelSize::new(300.0, 100.0), 0, &mut shaper);
        ui.button_ex(ghost, "Advanced", ButtonVariant::Ghost);
    }
    let idx = find_rect_index(&frame, ghost);
    let center = center_of(frame.paint.prims[idx].rect);
    assert_eq!(frame.paint.prims[idx].color, Color::new(0.0, 0.0, 0.0, 0.0));

    assert!(frame.interaction.apply_pointer(
        &frame.hits,
        PointerInput {
            pos_dp: Some(center),
            buttons: PointerButtons::default(),
        },
    ));
    let keys = frame.interaction.take_retint_keys();
    frame.resolve_interactive_colors(Some(&keys));
    assert_eq!(
        frame.paint.prims[idx].color,
        theme.colors.control_hot.with_alpha(0.35)
    );

    assert!(frame.interaction.apply_pointer(
        &frame.hits,
        PointerInput {
            pos_dp: Some(center),
            buttons: PointerButtons {
                primary_down: true,
                primary_pressed: true,
                primary_released: false,
            },
        },
    ));
    let keys = frame.interaction.take_retint_keys();
    frame.resolve_interactive_colors(Some(&keys));
    assert_eq!(
        frame.paint.prims[idx].color,
        theme.colors.control_press.with_alpha(0.55)
    );
    assert_eq!(frame.paint.border_color(idx), Some(theme.colors.focus_ring));
}
