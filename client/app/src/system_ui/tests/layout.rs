//! Paint / hit agreement, panel fit, clock-tick rebuild skipping.

use super::*;

#[test]
fn on_pointer_sets_hover_on_open_dash() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Exit;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let hit = ui
        .page_overlay()
        .expect("exit overlay")
        .hits
        .iter()
        .find(|h| h.widget == WidgetId::ExitClientAndHost)
        .cloned()
        .expect("exit hit");
    let id = hit.widget;
    let [x, y, _, _] = hit.rect;
    ui.on_pointer(x + 1.0, y + 1.0, false);
    assert_eq!(ui.state.hover, Some(id));
    ui.on_pointer(x + 1.0, y + 1.0, true);
    assert_eq!(ui.state.pressed, Some(id));
    ui.clear_pointer();
    assert_eq!(ui.state.hover, None);
    assert_eq!(ui.state.pressed, None);
}

#[test]
fn step1_stepper_label_gaps() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let overlay = ui.page_overlay().expect("step1");
    let mut steps = Vec::new();
    for want in ["1 Server", "2 Sign in", "3 Home"] {
        let rect = overlay
            .meta
            .iter()
            .zip(overlay.paint.prims.iter())
            .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == want))
            .map(|(_, p)| p.rect)
            .unwrap_or_else(|| panic!("missing stepper label {want}"));
        steps.push((want, rect));
    }
    // Fixed min_w columns with row gap(3)=12dp (no · separators).
    let min_gap = alchemy_ui_core::Theme::DEFAULT.space.get(3);
    for i in 0..2 {
        let gap = steps[i + 1].1[0] - (steps[i].1[0] + steps[i].1[2]);
        assert!(
            gap + 1e-3 >= min_gap,
            "step {}→{} gap {gap} too small (want >= {min_gap}); steps={steps:?}",
            i + 1,
            i + 2
        );
    }
    for (_, r) in &steps {
        assert!(
            r[2] >= 80.0,
            "step column should use min_w≈84, got width {}",
            r[2]
        );
    }
    assert!(
        !overlay
            .meta
            .iter()
            .any(|m| { m.label.as_ref().is_some_and(|l| l.text.as_str() == "·") }),
        "stepper must not show · separators"
    );
}

#[test]
fn bottom_bar_omits_worlds_tab() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    assert!(!chrome_has_hit(&ui, WidgetId::TabWorlds));
    assert!(chrome_has_hit(&ui, WidgetId::TabHome));
    assert!(chrome_has_hit(&ui, WidgetId::TabInventory));
    assert!(chrome_has_hit(&ui, WidgetId::TabRoom));
    assert!(chrome_has_hit(&ui, WidgetId::TabExit));
    // Settings is top-right gear (not a bottom tab).
    assert!(chrome_has_hit(&ui, WidgetId::TabSettings));
}

#[test]
fn settings_gear_sits_top_right_of_chrome() {
    use super::dash::{CHROME_EDGE, TOP_H};

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.time_label = "14:45".into();
    ui.state.fps_label = "FPS 90".into();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let settings = chrome_hit_rect(&ui, WidgetId::TabSettings).expect("settings gear");
    let exit = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit tab");
    assert!(
        settings.y < CHROME_EDGE + TOP_H,
        "Settings must be on the top bar"
    );
    assert!(
        exit.y > ui.state.canvas_h * 0.5,
        "Exit must remain on the bottom bar"
    );
    assert!(
        (settings.x + settings.w - (ui.state.canvas_w - CHROME_EDGE - 12.0)).abs() < 0.5,
        "Settings hit must sit at the far right of the top bar"
    );
    assert!(
        (settings.w - (super::dash::BOTTOM_H - 8.0)).abs() < 0.5
            && (settings.h - (super::dash::BOTTOM_H - 8.0)).abs() < 0.5,
        "Settings hit should match bottom-tab hit height (glyph stays 28)"
    );
    let chrome = ui.chrome_overlay().expect("chrome");
    let hud = ui.hud_overlay().expect("hud");
    let time = hud
        .meta
        .iter()
        .zip(hud.paint.prims.iter())
        .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == "14:45"))
        .map(|(_, p)| p.rect)
        .expect("time");
    let shield = chrome
        .meta
        .iter()
        .zip(chrome.paint.prims.iter())
        .find(|(m, _)| m.icon == Some("shield"))
        .map(|(_, p)| p.rect)
        .expect("shield");
    assert!(
        time[0] + time[2] <= shield[0] - 11.5,
        "clock must clear the right chrome cluster (shield)"
    );
}

#[test]
fn top_chrome_omits_synced_close_session_and_x() {
    for shell in [
        OnboardingShell::Step1Operator,
        OnboardingShell::Step2Auth,
        OnboardingShell::MainHub,
        OnboardingShell::Dash,
    ] {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.connection.shell = shell;
        ui.state.connection.step1_picker_open = shell == OnboardingShell::Step1Operator;
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        ui.rebuild();
        assert!(
            !chrome_has_hit(&ui, WidgetId::SyncBadge),
            "{shell:?}: SyncBadge hit must be gone"
        );
        assert!(
            !chrome_has_hit(&ui, WidgetId::CloseSession),
            "{shell:?}: CloseSession hit must be gone"
        );
        let chrome = ui.chrome_overlay().expect("chrome");
        assert!(
            !chrome.meta.iter().any(|m| {
                m.label.as_ref().is_some_and(|l| {
                    let t = l.text.as_str();
                    t == "Synced" || t == "Close session"
                })
            }),
            "{shell:?}: Synced / Close session labels must be gone"
        );
        assert!(
            !chrome.meta.iter().any(|m| m.icon == Some("close")),
            "{shell:?}: close (×) icon must not remain on top chrome"
        );
        let hud = ui.hud_overlay().expect("hud");
        assert!(
            !hud.meta.iter().any(|m| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str() == ui.state.fps_label)
            }),
            "{shell:?}: FPS diagnostic readout must stay hidden by default (s-987)"
        );
        ui.state.show_fps_hud = true;
        ui.rebuild();
        let Some(chrome) = ui.chrome_overlay() else {
            panic!("{shell:?}: chrome overlay missing");
        };
        let Some(hud) = ui.hud_overlay() else {
            panic!("{shell:?}: hud overlay missing");
        };
        let Some(fps) = hud
            .meta
            .iter()
            .zip(hud.paint.prims.iter())
            .find(|(m, _)| {
                m.label
                    .as_ref()
                    .is_some_and(|l| l.text.as_str() == ui.state.fps_label)
            })
            .map(|(_, p)| p.rect)
        else {
            panic!("{shell:?}: fps label missing when show_fps_hud enabled");
        };
        let edge = if shell.float_chrome_bars() {
            super::dash::CHROME_EDGE
        } else {
            0.0
        };
        let settings_icon = chrome
            .meta
            .iter()
            .zip(chrome.paint.prims.iter())
            .find(|(m, _)| m.icon == Some("settings"))
            .map(|(_, p)| p.rect)
            .expect("settings gear");
        let bar_right = ui.state.canvas_w - edge - 12.0;
        assert!(
            settings_icon[0] + settings_icon[2] <= bar_right + 0.5
                && settings_icon[0] + settings_icon[2] >= bar_right - 5.0,
            "{shell:?}: Settings gear should hug the chrome bar right edge"
        );
        assert!(
            fps[0] + fps[2] <= settings_icon[0] + 0.5,
            "{shell:?}: FPS should sit left of the Settings gear"
        );
    }
}

#[test]
fn chrome_bars_match_height_clock_centered_tabs_icon_name_row() {
    use super::dash::{BOTTOM_H, CHROME_EDGE, TOP_H};

    assert_eq!(BOTTOM_H, TOP_H);

    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.step1_picker_open = true;
    ui.state.time_label = "14:45".into();
    ui.state.fps_label = "FPS 90".into();
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();

    let chrome = ui.chrome_overlay().expect("chrome");
    let hud = ui.hud_overlay().expect("hud");
    let time = hud
        .meta
        .iter()
        .zip(hud.paint.prims.iter())
        .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == "14:45"))
        .map(|(_, p)| p.rect)
        .expect("time label");
    let time_cx = time[0] + time[2] * 0.5;
    assert!(
        (time_cx - ui.state.canvas_w * 0.5).abs() < 1.0,
        "clock should be canvas-centered on Step1, got cx={time_cx}"
    );

    let exit = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit");
    assert!(
        (exit.h - (BOTTOM_H - 8.0)).abs() < 0.5,
        "tab hit height should fit TOP_H strip, got {}",
        exit.h
    );
    assert!(
        (exit.y - (ui.state.canvas_h - CHROME_EDGE - BOTTOM_H + 4.0)).abs() < 0.5,
        "tab strip should sit on floating BOTTOM_H={BOTTOM_H}"
    );
    assert!(
        exit.x >= CHROME_EDGE - 0.5,
        "Exit tab must clear left chrome edge inset"
    );

    // Icon left of name within the same Exit cell (horizontal row).
    let exit_icon = chrome
        .meta
        .iter()
        .zip(chrome.paint.prims.iter())
        .find(|(m, p)| {
            m.icon == Some("power")
                && p.rect[0] >= exit.x - 0.5
                && p.rect[0] + p.rect[2] <= exit.x + exit.w + 0.5
        })
        .map(|(_, p)| p.rect)
        .expect("exit icon");
    let exit_label = chrome
        .meta
        .iter()
        .zip(chrome.paint.prims.iter())
        .find(|(m, p)| {
            m.label.as_ref().is_some_and(|l| l.text.as_str() == "Exit")
                && p.rect[0] >= exit.x - 0.5
                && p.rect[0] + p.rect[2] <= exit.x + exit.w + 0.5
        })
        .map(|(_, p)| p.rect)
        .expect("exit label");
    assert!(
        exit_icon[0] + exit_icon[2] <= exit_label[0] + 0.5,
        "icon must sit left of name in the tab row"
    );
    assert!(
        (exit_icon[1] - exit_label[1]).abs() < 4.0,
        "icon and name should share one horizontal row"
    );

    // Voice cluster (left) must not cover the clock (clamp · x0141).
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.rebuild();
    let hud = ui.hud_overlay().expect("hud");
    let time = hud
        .meta
        .iter()
        .zip(hud.paint.prims.iter())
        .find(|(m, _)| m.label.as_ref().is_some_and(|l| l.text.as_str() == "14:45"))
        .map(|(_, p)| p.rect)
        .expect("time label");
    let mic = chrome_hit_rect(&ui, WidgetId::MicModeOpen).expect("mic");
    assert!(
        time[0] >= mic.x + mic.w - 0.5,
        "clock must clear voice cluster on the left"
    );
}

#[test]
fn float_chrome_bars_inset_rounded_and_clear_center() {
    use super::dash::{BOTTOM_H, CHROME_EDGE, CHROME_STACK_GAP, TOP_H};

    let shell_payload = crate::spatial_lens::glass::shell_payload(false);
    let shell_border = crate::spatial_lens::glass::SHELL_BORDER.packed();
    let card = crate::spatial_lens::glass::card_payload();
    let bar_w = |w: f32| w - 2.0 * CHROME_EDGE;

    for shell in [
        OnboardingShell::Step1Operator,
        OnboardingShell::Step2Auth,
        OnboardingShell::MainHub,
        OnboardingShell::Dash,
    ] {
        let mut ui = SystemUi::new();
        ui.state.open = true;
        ui.state.connection.shell = shell;
        ui.state.connection.step1_picker_open = shell == OnboardingShell::Step1Operator;
        ui.state.connection.home_logged_in_as = Some("alice".into());
        ui.state.canvas_w = 960.0;
        ui.state.canvas_h = 540.0;
        if shell == OnboardingShell::Dash {
            ui.state.tab = DashTab::Home;
        }
        ui.rebuild();

        assert!(
            shell.float_chrome_bars(),
            "{shell:?} must use floating chrome"
        );
        let chrome = ui.chrome_overlay().expect("chrome");
        let card_n = chrome
            .meta
            .iter()
            .filter(|m| m.rounded_payload == Some(card))
            .count();
        assert!(
            card_n >= 2,
            "{shell:?}: floating top+bottom chrome bars should use card_payload, got {card_n}"
        );

        let bottom_y = ui.state.canvas_h - CHROME_EDGE - BOTTOM_H;
        let exit = chrome_hit_rect(&ui, WidgetId::TabExit).expect("exit");
        assert!(
            exit.x >= CHROME_EDGE - 0.5,
            "{shell:?}: Exit must clear left inset"
        );
        assert!(
            (exit.y - (bottom_y + 4.0)).abs() < 0.5,
            "{shell:?}: floating bottom bar y"
        );

        let overlay = ui.page_overlay().expect("page");
        // Home / MainHub / Step2 may paint a left rail + main board; union must still
        // match the chrome bar width (x0142).
        let boards: Vec<[f32; 4]> = overlay
            .meta
            .iter()
            .zip(overlay.paint.prims.iter())
            .filter(|(m, _)| {
                m.rounded_payload == Some(shell_payload) && m.border_rgba == Some(shell_border)
            })
            .map(|(_, p)| p.rect)
            .collect();
        assert!(!boards.is_empty(), "{shell:?}: center shell board missing");
        let top_bottom = CHROME_EDGE + TOP_H;
        let bot_top = ui.state.canvas_h - CHROME_EDGE - BOTTOM_H;
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        for board in &boards {
            assert!(
                board[1] >= top_bottom + CHROME_STACK_GAP - 0.5,
                "{shell:?}: center must clear top bar + stack gap"
            );
            assert!(
                board[1] + board[3] <= bot_top - CHROME_STACK_GAP + 0.5,
                "{shell:?}: center must clear bottom bar + stack gap"
            );
            left = left.min(board[0]);
            right = right.max(board[0] + board[2]);
        }
        assert!(
            (right - left - bar_w(ui.state.canvas_w)).abs() < 0.5,
            "{shell:?}: shell board union width must match chrome bars"
        );
        assert!((left - CHROME_EDGE).abs() < 0.5);
    }
}

#[test]
fn settings_overlay_hits_match_paint_rects() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let overlay = ui.page_overlay().expect("settings overlay");
    assert!(!overlay.hits.is_empty());
    for hit in &overlay.hits {
        assert!(
            overlay.paint.prims.iter().any(|prim| prim.rect == hit.rect),
            "hit {:?} {:?} has no matching paint prim",
            hit.widget,
            hit.rect
        );
    }
}

#[test]
fn prepare_dash_frame_rebuilds_empty_chrome_when_open() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    // Simulate surface setting open without rebuild (x00ff XR regression).
    assert!(ui.chrome_overlay().is_none());
    ui.prepare_dash_frame();
    assert!(
        ui.chrome_overlay().is_some(),
        "prepare_dash_frame must fill chrome when open with empty paint"
    );
}

#[test]
fn chrome_and_enter_hits_match_paint_rects() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let chrome = ui.chrome_overlay().expect("chrome");
    assert!(!chrome.hits.is_empty());
    for hit in &chrome.hits {
        assert!(
            chrome.paint.prims.iter().any(|prim| prim.rect == hit.rect),
            "chrome hit {:?} {:?}",
            hit.widget,
            hit.rect
        );
    }
    ui.state.begin_session_enter("Entering...");
    ui.state.set_session_enter_progress(0.25);
    ui.rebuild();
    let chrome = ui.chrome_overlay().expect("chrome with enter");
    assert!(chrome_has_hit(&ui, WidgetId::SessionEnterCancel));
    for hit in &chrome.hits {
        assert!(
            chrome.paint.prims.iter().any(|prim| prim.rect == hit.rect),
            "enter chrome hit {:?} {:?}",
            hit.widget,
            hit.rect
        );
    }
}

#[test]
fn home_and_exit_overlay_hits_match_paint_rects() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.state.tab = DashTab::Home;
    ui.rebuild();
    let home = ui.page_overlay().expect("home overlay");
    for hit in &home.hits {
        assert!(
            home.paint.prims.iter().any(|prim| prim.rect == hit.rect),
            "home hit {:?} {:?}",
            hit.widget,
            hit.rect
        );
    }
    ui.state.tab = DashTab::Exit;
    ui.rebuild();
    let exit = ui.page_overlay().expect("exit overlay");
    for hit in &exit.hits {
        assert!(
            exit.paint.prims.iter().any(|prim| prim.rect == hit.rect),
            "exit hit {:?} {:?}",
            hit.widget,
            hit.rect
        );
    }
}

#[test]
fn home_register_fits_panel_and_does_not_cover_bottom_tabs() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let Some(tab) = chrome_hit_rect(&ui, WidgetId::TabHome) else {
        panic!("TabHome");
    };
    let tab_top = tab.y;
    {
        let body = ui.state.settings_panel_rect();
        let panel_bottom = body.y + body.h;
        let Some(overlay) = ui.page_overlay() else {
            panic!("home overlay");
        };
        let Some(submit) = overlay
            .hits
            .iter()
            .find(|hit| hit.widget == WidgetId::HomeSubmit)
        else {
            panic!("Create account must remain hittable on default 960x540");
        };
        let submit_bottom = submit.rect[1] + submit.rect[3];
        assert!(
            submit_bottom <= panel_bottom + 0.5,
            "Submit must fit in panel: bottom={submit_bottom} panel_bottom={panel_bottom}"
        );
        for hit in &overlay.hits {
            let y1 = hit.rect[1] + hit.rect[3];
            assert!(
                y1 <= tab_top + 0.5,
                "page hit {:?} extends into tab strip: y1={y1} tab_top={tab_top}",
                hit.widget
            );
            assert!(
                y1 <= panel_bottom + 0.5,
                "page hit {:?} extends past panel: y1={y1} panel_bottom={panel_bottom}",
                hit.widget
            );
        }
    }
    // Scrolling to the bottom exposes ToS without overlapping Submit or bottom tabs (s-978).
    ui.state.scroll_auth_by(1000.0);
    ui.rebuild();
    assert!(
        page_has_hit(&ui, WidgetId::HomeTosAgreed),
        "TOS must remain reachable via scroll on default 960x540"
    );
    assert!(
        page_has_hit(&ui, WidgetId::HomeSubmit),
        "Submit must stay pinned in footer while scrolled"
    );
    assert_eq!(
        ui.on_click(tab.x + 1.0, tab.y + 1.0),
        UiAction::None,
        "tab click must reach tree, not a Home widget"
    );
    assert_eq!(ui.state.tab, DashTab::Home);
    assert!(ui.settings_overlay().is_none());
}

#[test]
fn register_confirm_field_and_checkbox_row_fit_default_panel() {
    let mut ui = register_ui();
    let body = ui.state.settings_panel_rect();
    let panel_bottom = body.y + body.h;
    // Single-column layout (s-978): Submit is always pinned in the footer without clipping.
    let submit = hit_rect(&ui, WidgetId::HomeSubmit);
    assert!((submit[3] - 42.0).abs() < 0.5, "Submit clipped: {submit:?}");
    assert!(
        submit[1] + submit[3] <= panel_bottom + 0.5,
        "submit past panel: {submit:?} bottom={panel_bottom}"
    );
    // Focus auto-scrolls Confirm password into view directly below Password (single column).
    ui.state.focus_home_field(HomeField::PasswordConfirm);
    ui.rebuild();
    let password = hit_rect(&ui, WidgetId::HomeFieldPassword);
    let confirm = hit_rect(&ui, WidgetId::HomeFieldPasswordConfirm);
    assert!((confirm[0] - password[0]).abs() < 0.5);
    assert!(confirm[1] >= password[1] + password[3]);
    // Scrolling down exposes Remember me and ToS stacked single-column without overlap.
    ui.state.scroll_auth_by(1000.0);
    ui.rebuild();
    let remember = hit_rect(&ui, WidgetId::HomeRememberMe);
    let tos = hit_rect(&ui, WidgetId::HomeTosAgreed);
    assert!((remember[0] - tos[0]).abs() < 0.5);
    assert!(tos[1] >= remember[1] + remember[3]);
    assert!(tos[1] + tos[3] <= submit[1] + 0.5);

    // Login keeps a single password field.
    let mut login = register_ui();
    login.state.connection.home_mode = HomeMode::Login;
    login.rebuild();
    let Some(login_overlay) = login.page_overlay() else {
        panic!("login overlay");
    };
    assert!(!login_overlay
        .hits
        .iter()
        .any(|h| h.widget == WidgetId::HomeFieldPasswordConfirm));
}

#[test]
fn step2_auth_overlay_hits_match_paint_and_not_settings() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step2Auth;
    ui.state.connection.home_mode = HomeMode::Register;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let control = crate::spatial_lens::glass::control_payload();
    // Initial view: Submit is pinned and all visible hits match painted prims.
    {
        let Some(overlay) = ui.page_overlay() else {
            panic!("step2 overlay");
        };
        assert!(!overlay.hits.is_empty());
        assert!(
            overlay
                .hits
                .iter()
                .any(|hit| hit.widget == WidgetId::HomeSubmit),
            "Step2 Register must keep Create & Start hittable"
        );
        for hit in &overlay.hits {
            assert!(
                overlay.paint.prims.iter().any(|prim| prim.rect == hit.rect),
                "step2 hit {:?} {:?}",
                hit.widget,
                hit.rect
            );
        }
    }
    // x0131 / s-978: each single-column field scrolls into view on focus and paints as G0 control.
    for (field, id) in [
        (HomeField::Username, WidgetId::HomeFieldUsername),
        (HomeField::Email, WidgetId::HomeFieldEmail),
        (HomeField::Password, WidgetId::HomeFieldPassword),
        (
            HomeField::PasswordConfirm,
            WidgetId::HomeFieldPasswordConfirm,
        ),
        (HomeField::Birthday, WidgetId::HomeFieldBirthday),
    ] {
        ui.state.focus_home_field(field);
        ui.rebuild();
        let Some(overlay) = ui.page_overlay() else {
            panic!("step2 overlay for {id:?}");
        };
        let Some(hit) = overlay.hits.iter().find(|h| h.widget == id) else {
            panic!("{id:?} hit");
        };
        let Some(meta) = overlay
            .paint
            .prims
            .iter()
            .zip(overlay.meta.iter())
            .find(|(p, _)| p.rect == hit.rect)
            .map(|(_, m)| m)
        else {
            panic!("{id:?} paint");
        };
        assert_eq!(
            meta.rounded_payload,
            Some(control),
            "{id:?} must use G0 control"
        );
    }
    assert!(ui.settings_overlay().is_none());
}

#[test]
fn format_hms_zero_pads_boundaries() {
    assert_eq!(format_hms(0, 0, 0), "00:00:00");
    assert_eq!(format_hms(23, 59, 59), "23:59:59");
    assert_eq!(format_hms(7, 5, 9), "07:05:09");
}

#[test]
fn chrono_lite_now_matches_hh_mm_ss() {
    let label = chrono_lite_now();
    assert_eq!(label.len(), 8, "expected HH:MM:SS, got {label}");
    let bytes = label.as_bytes();
    assert_eq!(bytes[2], b':');
    assert_eq!(bytes[5], b':');
    assert!(bytes[0].is_ascii_digit() && bytes[1].is_ascii_digit());
    assert!(bytes[3].is_ascii_digit() && bytes[4].is_ascii_digit());
    assert!(bytes[6].is_ascii_digit() && bytes[7].is_ascii_digit());
    let h: u32 = label[0..2].parse().unwrap();
    let m: u32 = label[3..5].parse().unwrap();
    let s: u32 = label[6..8].parse().unwrap();
    // POSIX tm_sec may be 60 during a leap second.
    assert!(h <= 23 && m <= 59 && s <= 60, "out of range: {label}");
}

#[test]
fn settings_overlay_skips_rebuild_on_clock_tick() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Settings;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let epoch = ui.page_view_epoch;
    assert!(epoch > 0);
    ui.state.time_label = "not-now".into();
    ui.set_time_now();
    assert_eq!(
        ui.page_view_epoch, epoch,
        "clock must not rebuild Settings overlay"
    );
    assert!(ui.page_overlay().is_some());
}

#[test]
fn home_overlay_skips_rebuild_on_clock_tick() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let epoch = ui.page_view_epoch;
    ui.state.time_label = "not-now".into();
    ui.set_time_now();
    assert_eq!(ui.page_view_epoch, epoch);
    assert!(ui.page_overlay().is_some());
}

#[test]
fn mainhub_room_inventory_step1_overlay_hits_match_paint_rects() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;

    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.rebuild();
    assert_overlay_hits_match_paint(&ui, "main hub");

    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Room;
    ui.state.room.worlds_in_room = true;
    ui.rebuild();
    assert_overlay_hits_match_paint(&ui, "room");

    ui.state.tab = DashTab::Inventory;
    ui.state.room.worlds_waiting_host = false;
    ui.state.room.worlds_key_stale = false;
    ui.state.room.session_enter_active = false;
    ui.rebuild();
    assert_overlay_hits_match_paint(&ui, "inventory");

    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.connection.home_logged_in_as = None;
    ui.state.room.worlds_in_room = false;
    ui.rebuild();
    assert_overlay_hits_match_paint(&ui, "step1");

    ui.state.connection.shell = OnboardingShell::Step1FederationStub;
    ui.rebuild();
    assert_overlay_hits_match_paint(&ui, "federation");
}

#[test]
fn step1_and_mainhub_overlay_skips_rebuild_on_clock_tick() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Step1Operator;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();
    let epoch = ui.page_view_epoch;
    ui.state.time_label = "not-now".into();
    ui.set_time_now();
    assert_eq!(ui.page_view_epoch, epoch);
    assert!(ui.page_overlay().is_some());

    ui.state.connection.shell = OnboardingShell::MainHub;
    ui.state.connection.home_logged_in_as = Some("alice".into());
    ui.rebuild();
    let epoch = ui.page_view_epoch;
    ui.state.time_label = "still-not-now".into();
    ui.set_time_now();
    assert_eq!(ui.page_view_epoch, epoch);
    assert!(ui.page_overlay().is_some());
}

#[test]
fn clock_and_hud_updates_do_not_bump_static_chrome_or_page_epochs() {
    let mut ui = SystemUi::new();
    ui.state.open = true;
    ui.state.connection.shell = OnboardingShell::Dash;
    ui.state.tab = DashTab::Home;
    ui.state.canvas_w = 960.0;
    ui.state.canvas_h = 540.0;
    ui.rebuild();

    let chrome_ep = ui.chrome_view_epoch;
    let page_ep = ui.page_view_epoch;
    let hud_ep = ui.hud_view_epoch;
    assert!(ui.hud_overlay().is_some());

    // Clock tick updates HUD only without invalidating static chrome or page (#574).
    ui.state.time_label = "not-now".into();
    ui.last_clock_unix_sec = 0;
    ui.set_time_now();
    assert_eq!(ui.chrome_view_epoch, chrome_ep);
    assert_eq!(ui.page_view_epoch, page_ep);
    assert!(ui.hud_view_epoch > hud_ep);

    // Session Enter modal must hide HUD so top-bar indicators never draw over the modal.
    ui.state.room.session_enter_active = true;
    ui.rebuild();
    assert!(
        ui.hud_overlay().is_none(),
        "HUD must stay hidden while Session Enter modal is active"
    );
}
